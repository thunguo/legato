use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use legato_protocol::{
    CapabilitySyncState, McpDetectedNativeEntry, McpParsedDraft, McpTransportKind,
};
use serde_json::Value;

use crate::mcp_hub::store::{
    McpServerRecord, compute_mcp_content_hash, extract_pinned_version, is_secret_key_name,
    parse_single_server_spec, suggest_instance_policy,
};
use crate::sandbox::home_dir;

/// Read-only native MCP discovery scanner across all 7 Harnesses + project `.mcp.json` / `.pi/mcp.json`.
///
/// Strictly read-only: NEVER writes to or modifies `~/.claude`, `~/.codex`, `~/.kimi-code`,
/// `~/.config/opencode`, `~/.pi`, `~/.dsh`, or `~/.gemini`.
#[must_use]
pub fn scan_native_mcp_servers(
    legato_records: &[McpServerRecord],
    workspace_root: Option<&Path>,
    user_home_override: Option<&Path>,
) -> Vec<McpDetectedNativeEntry> {
    let home = user_home_override
        .map(Path::to_path_buf)
        .or_else(home_dir)
        .unwrap_or_else(|| PathBuf::from("."));

    let mut raw_found: Vec<(String, String, bool, McpParsedDraft)> = Vec::new();

    // 1. Claude Code global configs (`~/.claude.json`, `~/.claude/settings.json`)
    scan_json_mcp_file(&home.join(".claude.json"), "claude", false, &mut raw_found);
    scan_json_mcp_file(
        &home.join(".claude").join("settings.json"),
        "claude",
        false,
        &mut raw_found,
    );

    // 2. Codex CLI (`~/.codex/config.toml` -> `[mcp_servers.*]`)
    scan_codex_toml(
        &home.join(".codex").join("config.toml"),
        "codex",
        false,
        &mut raw_found,
    );

    // 3. Antigravity (`~/.gemini/config/mcp_config.json`, `~/.gemini/antigravity-cli/mcp_config.json`, `~/.gemini/settings.json`)
    scan_json_mcp_file(
        &home.join(".gemini").join("config").join("mcp_config.json"),
        "agy",
        false,
        &mut raw_found,
    );
    scan_json_mcp_file(
        &home
            .join(".gemini")
            .join("antigravity-cli")
            .join("mcp_config.json"),
        "agy",
        false,
        &mut raw_found,
    );
    scan_json_mcp_file(
        &home.join(".gemini").join("settings.json"),
        "agy",
        false,
        &mut raw_found,
    );

    // 4. Kimi Code (`~/.kimi-code/mcp.json`, `~/.kimi-code/config.toml`)
    scan_json_mcp_file(
        &home.join(".kimi-code").join("mcp.json"),
        "kimi",
        false,
        &mut raw_found,
    );
    scan_codex_toml(
        &home.join(".kimi-code").join("config.toml"),
        "kimi",
        false,
        &mut raw_found,
    );

    // 5. OpenCode (`~/.config/opencode/opencode.json`)
    scan_json_mcp_file(
        &home
            .join(".config")
            .join("opencode")
            .join("opencode.json"),
        "opencode",
        false,
        &mut raw_found,
    );

    // 6. Pi (`~/.pi/agent/mcp.json`)
    scan_json_mcp_file(
        &home.join(".pi").join("agent").join("mcp.json"),
        "pi",
        false,
        &mut raw_found,
    );

    // 7. DeepSeek CLI (`~/.dsh/mcp.json`)
    scan_json_mcp_file(
        &home.join(".dsh").join("mcp.json"),
        "dsh",
        false,
        &mut raw_found,
    );

    // 8. Project-level configs (`.mcp.json`, `.pi/mcp.json`, `.vscode/mcp.json`, `opencode.json`)
    if let Some(ws) = workspace_root {
        scan_json_mcp_file(&ws.join(".mcp.json"), "project", true, &mut raw_found);
        scan_json_mcp_file(&ws.join(".pi").join("mcp.json"), "pi", true, &mut raw_found);
        scan_json_mcp_file(
            &ws.join(".vscode").join("mcp.json"),
            "project",
            true,
            &mut raw_found,
        );
        scan_json_mcp_file(
            &ws.join("opencode.json"),
            "opencode",
            true,
            &mut raw_found,
        );
    }

    raw_found
        .into_iter()
        .map(|(harness_id, source_path, is_project_level, draft)| {
            let matched = legato_records.iter().find(|rec| {
                rec.name.eq_ignore_ascii_case(&draft.name)
                    || rec.slug.eq_ignore_ascii_case(&draft.name)
                    || rec.content_hash == draft.content_hash
            });
            let (sync_state, legato_server_id) = match matched {
                Some(rec) if rec.content_hash == draft.content_hash => {
                    (CapabilitySyncState::BothSynced, Some(rec.id.clone()))
                }
                Some(rec) => (CapabilitySyncState::BothDiverged, Some(rec.id.clone())),
                None => (CapabilitySyncState::NativeOnly, None),
            };
            McpDetectedNativeEntry {
                name: draft.name.clone(),
                harness_id,
                source_path,
                is_project_level,
                sync_state,
                legato_server_id,
                draft,
            }
        })
        .collect()
}

/// Return native `(name, content_hash)` pairs currently active in `harness_id` (plus project `.mcp.json`)
/// so runtime injection can deduplicate identical servers cleanly when strict mode is off.
#[must_use]
pub fn native_fingerprints_for_harness(
    harness_id: &str,
    workspace_root: Option<&Path>,
    user_home_override: Option<&Path>,
) -> Vec<(String, String)> {
    let entries = scan_native_mcp_servers(&[], workspace_root, user_home_override);
    entries
        .into_iter()
        .filter(|e| {
            e.harness_id == harness_id
                || (e.is_project_level && matches!(harness_id, "claude" | "opencode" | "pi"))
        })
        .map(|e| (e.name.to_ascii_lowercase(), e.draft.content_hash))
        .collect()
}

fn scan_json_mcp_file(
    path: &Path,
    harness_id: &str,
    is_project_level: bool,
    out: &mut Vec<(String, String, bool, McpParsedDraft)>,
) {
    let Ok(raw) = fs::read_to_string(path) else {
        return;
    };
    let Ok(root) = serde_json::from_str::<Value>(&raw) else {
        return;
    };
    let Some(obj) = root.as_object() else {
        return;
    };

    let map = obj
        .get("mcpServers")
        .or_else(|| obj.get("mcp_servers"))
        .or_else(|| obj.get("servers"))
        .or_else(|| obj.get("mcp"))
        .and_then(Value::as_object);

    let Some(servers_obj) = map else {
        return;
    };

    let path_str = path.display().to_string();
    for (name, spec) in servers_obj {
        // Never treat Legato's own injected hub server name as a user-native server.
        if name.eq_ignore_ascii_case("legato_hub") || name.eq_ignore_ascii_case("legato_context") {
            continue;
        }
        if let Ok(parsed) = parse_single_server_spec(name, spec) {
            out.push((
                harness_id.to_owned(),
                path_str.clone(),
                is_project_level,
                parsed.draft,
            ));
        }
    }
}

fn scan_codex_toml(
    path: &Path,
    harness_id: &str,
    is_project_level: bool,
    out: &mut Vec<(String, String, bool, McpParsedDraft)>,
) {
    let Ok(raw) = fs::read_to_string(path) else {
        return;
    };
    let Ok(doc) = raw.parse::<toml_edit::DocumentMut>() else {
        return;
    };
    let Some(table) = doc.get("mcp_servers").and_then(|v| v.as_table_like()) else {
        return;
    };
    let path_str = path.display().to_string();

    for (name, item) in table.iter() {
        if name.eq_ignore_ascii_case("legato_hub") || name.eq_ignore_ascii_case("legato_context") {
            continue;
        }
        let Some(sub) = item.as_table_like() else {
            continue;
        };
        let command = sub
            .get("command")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let args = sub
            .get("args")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|i| i.as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let url = sub
            .get("url")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let cwd = sub
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let transport = if let Some(u) = url.as_deref() {
            if u.to_ascii_lowercase().ends_with("/sse") {
                McpTransportKind::Sse
            } else {
                McpTransportKind::StreamableHttp
            }
        } else if command.is_some() {
            McpTransportKind::Stdio
        } else {
            continue;
        };

        let mut env = BTreeMap::new();
        let mut secret_env_keys = Vec::new();
        if let Some(env_tbl) = sub.get("env").and_then(|v| v.as_table_like()) {
            for (k, v) in env_tbl.iter() {
                if let Some(val) = v.as_str() {
                    if is_secret_key_name(k) {
                        secret_env_keys.push(k.to_owned());
                    } else {
                        env.insert(k.to_owned(), val.to_owned());
                    }
                }
            }
        }

        let mut headers = BTreeMap::new();
        let mut secret_header_keys = Vec::new();
        if let Some(hdr_tbl) = sub
            .get("http_headers")
            .or_else(|| sub.get("headers"))
            .and_then(|v| v.as_table_like())
        {
            for (k, v) in hdr_tbl.iter() {
                if let Some(val) = v.as_str() {
                    if is_secret_key_name(k) {
                        secret_header_keys.push(k.to_owned());
                    } else {
                        headers.insert(k.to_owned(), val.to_owned());
                    }
                }
            }
        }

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

        out.push((
            harness_id.to_owned(),
            path_str.clone(),
            is_project_level,
            McpParsedDraft {
                name: name.to_owned(),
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
        ));
    }
}

/// Native MCP server spec plus extracted secret env & header maps for copy-into-Legato import.
pub type NativeMcpImportSpec = (
    McpParsedDraft,
    BTreeMap<String, String>,
    BTreeMap<String, String>,
);

/// Read one native MCP entry (including its secret env & header values) directly from a native
/// JSON or Codex/Kimi TOML config file for safe copy-into-Legato import (secrets go into vault).
pub fn read_native_mcp_spec_for_import(
    source_path: &Path,
    server_name: &str,
) -> Option<NativeMcpImportSpec> {
    let raw = fs::read_to_string(source_path).ok()?;
    let ext = source_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if ext == "toml" {
        let doc = raw.parse::<toml_edit::DocumentMut>().ok()?;
        let table = doc.get("mcp_servers")?.as_table_like()?;
        for (name, item) in table.iter() {
            if !name.eq_ignore_ascii_case(server_name) {
                continue;
            }
            let sub = item.as_table_like()?;
            let command = sub.get("command").and_then(|v| v.as_str()).map(str::to_owned);
            let url = sub.get("url").and_then(|v| v.as_str()).map(str::to_owned);
            let transport = if let Some(t) = sub.get("type").and_then(|v| v.as_str()) {
                match t.to_ascii_lowercase().as_str() {
                    "sse" => McpTransportKind::Sse,
                    "http" | "streamable-http" | "streamable_http" | "remote" => {
                        McpTransportKind::StreamableHttp
                    }
                    _ => McpTransportKind::Stdio,
                }
            } else if url.is_some() && command.is_none() {
                McpTransportKind::StreamableHttp
            } else {
                McpTransportKind::Stdio
            };
            let args: Vec<String> = sub
                .get("args")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|i| i.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let cwd = sub.get("cwd").and_then(|v| v.as_str()).map(str::to_owned);

            let mut env = BTreeMap::new();
            let mut secret_env = BTreeMap::new();
            if let Some(env_tbl) = sub.get("env").and_then(|v| v.as_table_like()) {
                for (k, v) in env_tbl.iter() {
                    if let Some(val) = v.as_str() {
                        if is_secret_key_name(k) {
                            secret_env.insert(k.to_owned(), val.to_owned());
                        } else {
                            env.insert(k.to_owned(), val.to_owned());
                        }
                    }
                }
            }

            let mut headers = BTreeMap::new();
            let mut secret_headers = BTreeMap::new();
            if let Some(hdr_tbl) = sub
                .get("http_headers")
                .or_else(|| sub.get("headers"))
                .and_then(|v| v.as_table_like())
            {
                for (k, v) in hdr_tbl.iter() {
                    if let Some(val) = v.as_str() {
                        if is_secret_key_name(k) {
                            secret_headers.insert(k.to_owned(), val.to_owned());
                        } else {
                            headers.insert(k.to_owned(), val.to_owned());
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
            let draft = McpParsedDraft {
                name: name.to_owned(),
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
            };
            return Some((draft, secret_env, secret_headers));
        }
        return None;
    }

    let root: Value = serde_json::from_str(&raw).ok()?;
    let obj = root.as_object()?;
    let servers_obj = obj
        .get("mcpServers")
        .or_else(|| obj.get("mcp_servers"))
        .or_else(|| obj.get("servers"))
        .or_else(|| obj.get("mcp"))
        .and_then(Value::as_object)?;
    for (name, spec) in servers_obj {
        if !name.eq_ignore_ascii_case(server_name) {
            continue;
        }
        if let Ok(parsed) = parse_single_server_spec(name, spec) {
            return Some((parsed.draft, parsed.secret_env, parsed.secret_headers));
        }
    }
    None
}
