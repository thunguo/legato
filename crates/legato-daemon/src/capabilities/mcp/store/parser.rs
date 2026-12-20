use std::collections::{BTreeMap, BTreeSet};

use legato_protocol::{ErrorCode, McpInstancePolicy, McpParsedDraft, McpTransportKind, RpcError};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::ParsedMcpServerEntry;

/// Normalize any server display name into a clean MCP tool namespace slug (`[a-z0-9_]+`).
#[must_use]
pub fn sanitize_slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_underscore = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_underscore = false;
        } else if !last_underscore && !out.is_empty() {
            out.push('_');
            last_underscore = true;
        }
    }
    let trimmed = out.trim_matches('_').to_owned();
    if trimmed.is_empty() {
        "mcp_server".to_owned()
    } else if trimmed.starts_with(|c: char| c.is_ascii_digit()) {
        format!("s_{trimmed}")
    } else {
        trimmed
    }
}

/// Heuristic identifying env/header keys that should be encrypted in `ProviderVault`.
#[must_use]
pub fn is_secret_key_name(key: &str) -> bool {
    let upper = key.trim().to_ascii_uppercase();
    const PATTERNS: &[&str] = &[
        "TOKEN",
        "SECRET",
        "API_KEY",
        "APIKEY",
        "PASSWORD",
        "PASSWD",
        "AUTHORIZATION",
        "BEARER",
        "CREDENTIAL",
        "PRIVATE_KEY",
        "COOKIE",
        "ACCESS_KEY",
        "CLIENT_SECRET",
        "X-API-KEY",
        "X_API_KEY",
    ];
    PATTERNS.iter().any(|p| upper.contains(p)) || upper.ends_with("_KEY") || upper == "KEY"
}

/// Suggest a conservative default `McpInstancePolicy`:
/// servers touching workspace files, git, databases, or roots default to `Workspace`;
/// remote SaaS HTTP/SSE servers default to `Global`.
#[must_use]
pub fn suggest_instance_policy(
    name: &str,
    transport: McpTransportKind,
    command: Option<&str>,
    args: &[String],
    cwd: Option<&str>,
) -> McpInstancePolicy {
    if cwd.is_some_and(|c| !c.trim().is_empty()) {
        return McpInstancePolicy::Workspace;
    }
    if transport != McpTransportKind::Stdio {
        return McpInstancePolicy::Global;
    }
    let hay = format!(
        "{} {} {}",
        name.to_ascii_lowercase(),
        command.unwrap_or_default().to_ascii_lowercase(),
        args.join(" ").to_ascii_lowercase()
    );
    const WORKSPACE_HINTS: &[&str] = &[
        "filesystem",
        "file-system",
        "files",
        "git",
        "repo",
        "workspace",
        "root",
        "sqlite",
        "code",
        "lsp",
        "ripgrep",
        "grep",
        "shell",
        "terminal",
        "${workspace",
    ];
    if WORKSPACE_HINTS.iter().any(|h| hay.contains(h))
        || args
            .iter()
            .any(|a| a == "." || a == "./" || a.contains("${workspace"))
    {
        McpInstancePolicy::Workspace
    } else {
        McpInstancePolicy::Global
    }
}

/// Extract a pinned package version from common stdio launch commands (`npx`, `uvx`, `bunx`, `pnpx`).
#[must_use]
pub fn extract_pinned_version(command: Option<&str>, args: &[String]) -> Option<String> {
    let mut tokens = Vec::new();
    if let Some(c) = command {
        tokens.push(c);
    }
    for a in args {
        tokens.push(a.as_str());
    }
    for tok in tokens {
        let t = tok.trim();
        if t.is_empty() || t.starts_with('-') {
            continue;
        }
        // Python uvx/pip pin: `mcp-server-git==0.6.2`
        if let Some((_, ver)) = t.split_once("==")
            && !ver.is_empty()
            && ver.chars().next().is_some_and(|c| c.is_ascii_digit())
        {
            return Some(t.to_owned());
        }
        // npm scoped or unscoped pin: `@scope/pkg@1.2.3` or `pkg@1.2.3`
        let search_from = usize::from(t.starts_with('@'));
        if let Some(rel_at) = t[search_from..].rfind('@') {
            let at_idx = search_from + rel_at;
            let ver = &t[at_idx + 1..];
            if !ver.is_empty()
                && !ver.eq_ignore_ascii_case("latest")
                && ver.chars().next().is_some_and(|c| c.is_ascii_digit())
            {
                return Some(t.to_owned());
            }
        }
    }
    None
}

/// Canonical SHA-256 hash over an MCP server's executable/endpoint definition (used for
/// native sync comparison `BothSynced`/`BothDiverged` and runtime deduplication).
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn compute_mcp_content_hash(
    transport: McpTransportKind,
    command: Option<&str>,
    args: &[String],
    cwd: Option<&str>,
    url: Option<&str>,
    env: &BTreeMap<String, String>,
    secret_env_keys: &[String],
    headers: &BTreeMap<String, String>,
    secret_header_keys: &[String],
) -> String {
    let env_keys: BTreeSet<&str> = env
        .keys()
        .map(String::as_str)
        .chain(secret_env_keys.iter().map(String::as_str))
        .collect();
    let header_keys: BTreeSet<&str> = headers
        .keys()
        .map(String::as_str)
        .chain(secret_header_keys.iter().map(String::as_str))
        .collect();

    let canonical = serde_json::json!({
        "transport": transport,
        "command": command.map(str::trim).filter(|s| !s.is_empty()),
        "args": args,
        "cwd": cwd.map(str::trim).filter(|s| !s.is_empty()),
        "url": url.map(|u| u.trim().trim_end_matches('/')).filter(|s| !s.is_empty()),
        "env_non_secret": env,
        "env_keys": env_keys.into_iter().collect::<Vec<_>>(),
        "headers_non_secret": headers,
        "header_keys": header_keys.into_iter().collect::<Vec<_>>(),
    });
    let serialized = serde_json::to_string(&canonical).unwrap_or_default();
    let digest = Sha256::digest(serialized.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Parse pasted README `mcpServers` JSON (supports Claude/Cursor `mcpServers`, VS Code `servers`,
/// OpenCode `mcp`, bare server map, single server object, and markdown fenced code blocks).
pub fn parse_mcp_json_text(
    raw: &str,
) -> Result<(Vec<ParsedMcpServerEntry>, Vec<String>), RpcError> {
    let cleaned = strip_markdown_code_fence(raw.trim());
    let root: Value = serde_json::from_str(cleaned).map_err(|err| {
        RpcError::new(
            ErrorCode::InvalidParams,
            format!("failed to parse MCP JSON configuration: {err}"),
        )
    })?;
    let Some(obj) = root.as_object() else {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "MCP JSON root must be a JSON object (e.g. {\"mcpServers\": {...}})",
        ));
    };

    let mut warnings = Vec::new();
    let mut entries = Vec::new();

    if let Some(map) = obj
        .get("mcpServers")
        .or_else(|| obj.get("mcp_servers"))
        .or_else(|| obj.get("servers"))
        .or_else(|| obj.get("mcp"))
        .and_then(Value::as_object)
    {
        for (name, spec) in map {
            match parse_single_server_spec(name, spec) {
                Ok(parsed) => entries.push(parsed),
                Err(w) => warnings.push(format!("skipped '{name}': {w}")),
            }
        }
    } else if looks_like_single_server(obj) {
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("imported_mcp");
        match parse_single_server_spec(name, &root) {
            Ok(parsed) => entries.push(parsed),
            Err(w) => return Err(RpcError::new(ErrorCode::InvalidParams, w)),
        }
    } else {
        // Bare map `{ "github": { "command": "npx", ... }, ... }`
        for (name, spec) in obj {
            if spec.is_object() {
                match parse_single_server_spec(name, spec) {
                    Ok(parsed) => entries.push(parsed),
                    Err(w) => warnings.push(format!("skipped '{name}': {w}")),
                }
            }
        }
    }

    if entries.is_empty() {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "no valid MCP server entries found in JSON (requires command or url)",
        ));
    }

    Ok((entries, warnings))
}

fn strip_markdown_code_fence(s: &str) -> &str {
    let trimmed = s.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest.find('\n').map(|idx| &rest[idx + 1..]).unwrap_or(rest);
        if let Some(end) = after_lang.rfind("```") {
            return after_lang[..end].trim();
        }
    }
    trimmed
}

fn looks_like_single_server(obj: &serde_json::Map<String, Value>) -> bool {
    obj.contains_key("command")
        || obj.contains_key("url")
        || obj.contains_key("serverUrl")
        || obj.contains_key("httpUrl")
}

pub fn parse_single_server_spec(name: &str, spec: &Value) -> Result<ParsedMcpServerEntry, String> {
    let Some(obj) = spec.as_object() else {
        return Err("server entry must be a JSON object".to_owned());
    };

    let url = obj
        .get("url")
        .or_else(|| obj.get("serverUrl"))
        .or_else(|| obj.get("httpUrl"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    // Support both standard `{ command: "npx", args: [...] }` and OpenCode `{ command: ["npx", ...] }`.
    let (command, args) = match obj.get("command") {
        Some(Value::String(cmd)) => {
            let cmd_trimmed = cmd.trim().to_owned();
            let args_vec = obj
                .get("args")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            ((!cmd_trimmed.is_empty()).then_some(cmd_trimmed), args_vec)
        }
        Some(Value::Array(arr)) => {
            let parts: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            if parts.is_empty() {
                (None, Vec::new())
            } else {
                (Some(parts[0].clone()), parts[1..].to_vec())
            }
        }
        _ => (None, Vec::new()),
    };

    let raw_type = obj
        .get("type")
        .or_else(|| obj.get("transport"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());

    let transport = match raw_type.as_deref() {
        Some("sse") => McpTransportKind::Sse,
        Some("http" | "streamable-http" | "streamable_http" | "streamablehttp" | "remote") => {
            McpTransportKind::StreamableHttp
        }
        Some("stdio" | "local") => McpTransportKind::Stdio,
        _ => {
            if let Some(u) = url.as_deref() {
                if u.to_ascii_lowercase().ends_with("/sse")
                    || u.to_ascii_lowercase().contains("/sse?")
                {
                    McpTransportKind::Sse
                } else {
                    McpTransportKind::StreamableHttp
                }
            } else if command.is_some() {
                McpTransportKind::Stdio
            } else {
                return Err("missing command or url".to_owned());
            }
        }
    };

    if transport == McpTransportKind::Stdio && command.is_none() {
        return Err("stdio transport requires command".to_owned());
    }
    if transport != McpTransportKind::Stdio && url.is_none() {
        return Err("remote transport requires url".to_owned());
    }

    let cwd = obj
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut env = BTreeMap::new();
    let mut secret_env = BTreeMap::new();
    if let Some(env_obj) = obj
        .get("env")
        .or_else(|| obj.get("environment"))
        .and_then(Value::as_object)
    {
        for (k, v) in env_obj {
            let val_str = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => continue,
            };
            if is_secret_key_name(k) {
                secret_env.insert(k.clone(), val_str);
            } else {
                env.insert(k.clone(), val_str);
            }
        }
    }

    let mut headers = BTreeMap::new();
    let mut secret_headers = BTreeMap::new();
    if let Some(hdr_obj) = obj.get("headers").and_then(Value::as_object) {
        for (k, v) in hdr_obj {
            if let Some(val_str) = v.as_str() {
                if is_secret_key_name(k) {
                    secret_headers.insert(k.clone(), val_str.to_owned());
                } else {
                    headers.insert(k.clone(), val_str.to_owned());
                }
            }
        }
    }

    let secret_env_keys: Vec<String> = secret_env.keys().cloned().collect();
    let secret_header_keys: Vec<String> = secret_headers.keys().cloned().collect();
    let suggested_instance_policy =
        suggest_instance_policy(name, transport, command.as_deref(), &args, cwd.as_deref());
    let pinned_version = extract_pinned_version(command.as_deref(), &args);
    let content_hash = compute_mcp_content_hash(
        transport,
        command.as_deref(),
        &args,
        cwd.as_deref(),
        url.as_deref(),
        &env,
        &secret_env_keys,
        &headers,
        &secret_header_keys,
    );

    Ok(ParsedMcpServerEntry {
        draft: McpParsedDraft {
            name: name.trim().to_owned(),
            transport,
            command,
            args,
            cwd,
            env,
            secret_env_keys,
            url,
            headers,
            secret_header_keys,
            suggested_instance_policy,
            pinned_version,
            requires_stdio_confirmation: transport == McpTransportKind::Stdio,
            content_hash,
        },
        secret_env,
        secret_headers,
    })
}
