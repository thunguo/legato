use std::fs;
use std::path::{Path, PathBuf};

fn workspace_root() -> Result<PathBuf, String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| "unable to resolve workspace root".to_owned())
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("dir entry {}: {e}", dir.display()))?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == "target" || name_str == ".git" || name_str == "node_modules" {
            continue;
        }
        if path.is_dir() {
            walk_files(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

/// Strip line comments (`//`), block comments (`/* ... */`), and string literals (`"..."`)
/// so layer scans inspect real Rust code tokens only.
fn strip_comments_and_strings(src: &str) -> String {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    let mut block_depth = 0usize;

    while i < len {
        if block_depth > 0 {
            if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                block_depth += 1;
                i += 2;
            } else if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                block_depth -= 1;
                i += 2;
            } else {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            continue;
        }

        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            block_depth = 1;
            i += 2;
            continue;
        }
        // Raw string literal: r#"..."# or r"..."
        if bytes[i] == b'r' {
            let mut j = i + 1;
            let mut hashes = 0usize;
            while j < len && bytes[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < len && bytes[j] == b'"' {
                j += 1;
                out.push(' ');
                while j < len {
                    if bytes[j] == b'"' {
                        let mut k = j + 1;
                        let mut matched = 0usize;
                        while k < len && matched < hashes && bytes[k] == b'#' {
                            matched += 1;
                            k += 1;
                        }
                        if matched == hashes {
                            j = k;
                            break;
                        }
                    }
                    if bytes[j] == b'\n' {
                        out.push('\n');
                    }
                    j += 1;
                }
                i = j;
                continue;
            }
        }
        if bytes[i] == b'"' {
            out.push(' ');
            i += 1;
            while i < len {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            continue;
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// Drop `#[cfg(test)]` inline module tails when auditing production layer boundaries.
fn production_code_only(src: &str) -> &str {
    if let Some(pos) = src.find("#[cfg(test)]") {
        &src[..pos]
    } else {
        src
    }
}

fn layer_rank(layer: &str) -> Option<u8> {
    match layer {
        "infra" => Some(0),
        "execution" => Some(1),
        "services" => Some(2),
        "capabilities" => Some(3),
        "app" => Some(4),
        "rpc" => Some(5),
        _ => None,
    }
}

fn extract_crate_layer_refs(code: &str) -> Vec<(usize, String, String)> {
    let mut hits = Vec::new();
    for (idx, line) in code.lines().enumerate() {
        let mut cursor = line;
        while let Some(pos) = cursor.find("crate::") {
            let after = &cursor[pos + "crate::".len()..];
            let seg: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !seg.is_empty() {
                let tail: String = after
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == ':')
                    .collect();
                hits.push((idx + 1, seg, tail));
            }
            cursor = &cursor[pos + "crate::".len()..];
        }
    }
    hits
}

#[test]
fn no_mod_rs_files_in_workspace() -> Result<(), String> {
    let root = workspace_root()?;
    let mut files = Vec::new();
    for sub in ["crates", "ext"] {
        let dir = root.join(sub);
        if dir.is_dir() {
            walk_files(&dir, &mut files)?;
        }
    }
    let offenders: Vec<String> = files
        .into_iter()
        .filter(|p| p.file_name().is_some_and(|n| n == "mod.rs"))
        .map(|p| p.display().to_string())
        .collect();
    if !offenders.is_empty() {
        return Err(format!(
            "found forbidden mod.rs file(s): {}",
            offenders.join(", ")
        ));
    }
    Ok(())
}

#[test]
fn daemon_six_layer_acyclic_dag() -> Result<(), String> {
    let root = workspace_root()?;
    let src_root = root.join("crates/legato-daemon/src");
    let mut files = Vec::new();
    walk_files(&src_root, &mut files)?;

    let mut violations = Vec::new();

    for path in files {
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let rel = path
            .strip_prefix(&src_root)
            .map_err(|e| format!("strip_prefix: {e}"))?;
        let first_comp = rel
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
            .unwrap_or("");
        let layer_name = first_comp.strip_suffix(".rs").unwrap_or(first_comp);
        let Some(src_rank) = layer_rank(layer_name) else {
            continue;
        };
        if rel
            .file_name()
            .is_some_and(|n| n == "tests.rs")
        {
            continue;
        }

        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        let prod = production_code_only(&raw);
        let cleaned = strip_comments_and_strings(prod);

        for (line_no, target_layer, full_path) in extract_crate_layer_refs(&cleaned) {
            if let Some(target_rank) = layer_rank(&target_layer) {
                if target_rank > src_rank {
                    violations.push(format!(
                        "{}:{} (L{src_rank} {layer_name}) illegally references upward layer crate::{full_path} (L{target_rank})",
                        rel.display(),
                        line_no
                    ));
                }
                // Extra guard: L3 capabilities must NEVER depend on RunEngine/RunService (prevents construction cycles).
                if layer_name == "capabilities"
                    && (full_path.starts_with("execution::engine")
                        || full_path.starts_with("services::run")
                        || full_path.contains("RunEngine")
                        || full_path.contains("RunService"))
                {
                    violations.push(format!(
                        "{}:{} (L3 capabilities) must not reference RunEngine/RunService (crate::{full_path})",
                        rel.display(),
                        line_no
                    ));
                }
            }
        }

        // L5 rpc must remain ultra-thin: no direct rusqlite or std::fs calls.
        if layer_name == "rpc" {
            for forbidden in ["rusqlite::", "std::fs::", "tokio::fs::"] {
                if cleaned.contains(forbidden) {
                    violations.push(format!(
                        "{} (L5 rpc) must not invoke `{forbidden}` directly",
                        rel.display()
                    ));
                }
            }
        }
    }

    if !violations.is_empty() {
        return Err(format!(
            "architecture layer violations detected:\n{}",
            violations.join("\n")
        ));
    }
    Ok(())
}

#[test]
fn legato_cli_has_no_daemon_db_gateway_deps() -> Result<(), String> {
    let root = workspace_root()?;
    let cargo_toml = fs::read_to_string(root.join("crates/legato-cli/Cargo.toml"))
        .map_err(|e| format!("read legato-cli Cargo.toml: {e}"))?;
    let deps_section = cargo_toml
        .split("[dependencies]")
        .nth(1)
        .unwrap_or("")
        .split("\n[")
        .next()
        .unwrap_or("");
    for forbidden in ["legato-daemon", "legato-db", "legato-gateway"] {
        if deps_section.contains(forbidden) {
            return Err(format!(
                "legato-cli must not depend on `{forbidden}`"
            ));
        }
    }
    Ok(())
}

#[test]
fn legato_gateway_has_no_db_or_daemon_deps() -> Result<(), String> {
    let root = workspace_root()?;
    let cargo_toml = fs::read_to_string(root.join("crates/legato-gateway/Cargo.toml"))
        .map_err(|e| format!("read legato-gateway Cargo.toml: {e}"))?;
    let deps_section = cargo_toml
        .split("[dependencies]")
        .nth(1)
        .unwrap_or("")
        .split("\n[")
        .next()
        .unwrap_or("");
    for forbidden in ["legato-daemon", "legato-db"] {
        if deps_section.contains(forbidden) {
            return Err(format!(
                "legato-gateway must not depend on `{forbidden}`"
            ));
        }
    }
    Ok(())
}

#[test]
fn no_raw_remove_dir_all_in_daemon() -> Result<(), String> {
    let root = workspace_root()?;
    let src_root = root.join("crates/legato-daemon/src");
    let mut files = Vec::new();
    walk_files(&src_root, &mut files)?;

    let mut violations = Vec::new();
    for path in files {
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let rel = path
            .strip_prefix(&src_root)
            .map_err(|e| format!("strip_prefix: {e}"))?;
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if rel_str == "infra/sandbox.rs" || rel.file_name().is_some_and(|n| n == "tests.rs") {
            continue;
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        let prod = production_code_only(&raw);
        let cleaned = strip_comments_and_strings(prod);
        for (idx, line) in cleaned.lines().enumerate() {
            if line.contains("remove_dir_all(") {
                violations.push(format!(
                    "{}:{} calls raw `remove_dir_all` directly; route through `crate::infra::sandbox::safe_remove_*`",
                    rel_str,
                    idx + 1
                ));
            }
        }
    }

    if !violations.is_empty() {
        return Err(format!(
            "unguarded remove_dir_all calls detected:\n{}",
            violations.join("\n")
        ));
    }
    Ok(())
}

#[test]
fn workspace_strict_lints_preserved() -> Result<(), String> {
    let root = workspace_root()?;
    let cargo_toml = fs::read_to_string(root.join("Cargo.toml"))
        .map_err(|e| format!("read root Cargo.toml: {e}"))?;
    for required in [
        "unsafe_code = \"forbid\"",
        "unwrap_used = \"deny\"",
        "dbg_macro = \"deny\"",
        "unimplemented = \"deny\"",
    ] {
        if !cargo_toml.contains(required) {
            return Err(format!(
                "root Cargo.toml missing strict lint `{required}`"
            ));
        }
    }
    Ok(())
}

#[test]
fn mcp_builtin_tools_match_context_spine_prompts() -> Result<(), String> {
    let root = workspace_root()?;
    let builtins = fs::read_to_string(
        root.join("crates/legato-daemon/src/capabilities/mcp/builtins.rs"),
    )
    .map_err(|e| format!("read builtins.rs: {e}"))?;
    let spine = fs::read_to_string(
        root.join("crates/legato-daemon/src/execution/context_spine.rs"),
    )
    .map_err(|e| format!("read context_spine.rs: {e}"))?;

    // Extract every `"name": "legato_..."` registered in `builtin_legato_context_tools()`.
    let mut registered = std::collections::BTreeSet::new();
    for line in builtins.lines() {
        if let Some(idx) = line.find("\"name\": \"legato_") {
            let rest = &line[idx + "\"name\": \"".len()..];
            if let Some(end) = rest.find('"') {
                registered.insert(rest[..end].to_owned());
            }
        }
    }
    if registered.is_empty() {
        return Err("no built-in legato_* MCP tools found in builtins.rs".into());
    }

    // Verify every registered tool has a matching dispatch arm in `try_dispatch_builtin_tool`.
    for tool in &registered {
        let arm = format!("\"{tool}\" =>");
        if !builtins.contains(&arm) {
            return Err(format!(
                "MCP tool `{tool}` is advertised in builtin_legato_context_tools() but missing dispatch arm `{arm}`"
            ));
        }
    }

    // Verify every backticked `legato_*` tool name documented in context_spine.rs exists in builtins.rs.
    let mut missing_in_builtins = Vec::new();
    let mut cursor = spine.as_str();
    while let Some(pos) = cursor.find("`legato_") {
        let after = &cursor[pos + 1..];
        if let Some(end) = after.find('`') {
            let token = &after[..end];
            if token != "legato_context"
                && token
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                && !registered.contains(token)
            {
                missing_in_builtins.push(token.to_owned());
            }
            cursor = &after[end + 1..];
        } else {
            break;
        }
    }
    if !missing_in_builtins.is_empty() {
        return Err(format!(
            "context_spine.rs references unregistered MCP tool(s): {}",
            missing_in_builtins.join(", ")
        ));
    }

    // Also verify progressive discovery meta-tools (`mcp_*`) advertised in bridge.rs have dispatch arms.
    let bridge = fs::read_to_string(
        root.join("crates/legato-daemon/src/capabilities/mcp/bridge.rs"),
    )
    .map_err(|e| format!("read bridge.rs: {e}"))?;
    for meta in ["mcp_search_tools", "mcp_call_tool"] {
        let advertised = format!("\"name\": \"{meta}\"");
        let dispatch_if = format!("namespaced == \"{meta}\"");
        let dispatch_arm = format!("\"{meta}\" =>");
        if !spine.contains(&format!("`{meta}`")) {
            return Err(format!("progressive tool `{meta}` missing from context_spine.rs"));
        }
        if !bridge.contains(&advertised)
            || (!bridge.contains(&dispatch_if) && !bridge.contains(&dispatch_arm))
        {
            return Err(format!(
                "progressive discovery meta-tool `{meta}` missing advertisement or dispatch arm in bridge.rs"
            ));
        }
    }
    Ok(())
}
