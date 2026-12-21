use std::path::Path;

use legato_protocol::{CustomAcpHarnessSpec, NativePermissionSelection, PermissionMode};

/// Pure, declarative launch plan compiled for any built-in or user-registered ACP CLI harness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledLaunch {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Append loopback bypass hosts (`127.0.0.1`, `localhost`, `::1`) as the **FINAL** step of
/// environment assembly so corporate proxies / VPNs never break loopback Legato Gateway traffic.
pub fn with_loopback_no_proxy(env: &mut Vec<(String, String)>) {
    let existing = env
        .iter()
        .rev()
        .find(|(k, _)| k.eq_ignore_ascii_case("NO_PROXY"))
        .map(|(_, v)| v.clone())
        .or_else(|| {
            std::env::var("NO_PROXY")
                .or_else(|_| std::env::var("no_proxy"))
                .ok()
        })
        .unwrap_or_default();

    let mut parts: Vec<String> = existing
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    for host in ["127.0.0.1", "localhost", "::1"] {
        if !parts.iter().any(|p| p.eq_ignore_ascii_case(host)) {
            parts.push(host.to_owned());
        }
    }
    let merged = parts.join(",");
    env.retain(|(k, _)| k != "NO_PROXY" && k != "no_proxy");
    env.push(("NO_PROXY".to_owned(), merged.clone()));
    env.push(("no_proxy".to_owned(), merged));
}

/// Pure function compiling CLI arguments for built-in ACP harnesses (`agy`, `kimi`, `opencode`, `dsh`)
/// as well as any custom user-registered ACP CLI harness (`acp-*`).
#[must_use]
pub fn compile_acp_launch(
    agent_id: &str,
    cwd: &Path,
    perm_mode: PermissionMode,
    native_permission: Option<&NativePermissionSelection>,
    mcp_cli_args: &[String],
    scoped_file_arg: Option<&(String, std::path::PathBuf)>,
    custom_spec: Option<&CustomAcpHarnessSpec>,
) -> Option<CompiledLaunch> {
    if let Some(spec) = custom_spec {
        let args = if spec.args.is_empty() {
            vec!["acp".to_owned()]
        } else {
            spec.args.clone()
        };
        let mut env: Vec<(String, String)> = spec
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        with_loopback_no_proxy(&mut env);
        return Some(CompiledLaunch { args, env });
    }

    let mut args = Vec::new();
    match agent_id {
        "agy" => {
            args.push("acp".to_owned());
            args.push("--disable-telemetry".to_owned());
            let agy_bypass = match native_permission {
                Some(NativePermissionSelection::Mode { mode_id }) => {
                    mode_id.eq_ignore_ascii_case("bypass")
                }
                Some(NativePermissionSelection::FollowCliDefault) => false,
                None => perm_mode == PermissionMode::Auto,
                _ => false,
            };
            if agy_bypass && perm_mode != PermissionMode::ReadOnly {
                args.push("--dangerously-skip-permissions".to_owned());
            }
            args.extend(mcp_cli_args.iter().cloned());
        }
        "kimi" => {
            args.push("acp".to_owned());
        }
        "opencode" => {
            args.push("acp".to_owned());
            args.push("--cwd".to_owned());
            args.push(cwd.display().to_string());
        }
        "dsh" => {
            args.push("--profile".to_owned());
            args.push("acp".to_owned());
            if let Some((flag, path)) = scoped_file_arg {
                args.push(flag.clone());
                args.push(path.display().to_string());
            }
        }
        _ => return None,
    }
    Some(CompiledLaunch {
        args,
        env: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn with_loopback_no_proxy_is_idempotent_and_placed_last() {
        let mut env = vec![
            ("NO_PROXY".to_owned(), "corp.internal,localhost".to_owned()),
            ("FOO".to_owned(), "1".to_owned()),
        ];
        with_loopback_no_proxy(&mut env);
        assert_eq!(env.len(), 3);
        assert_eq!(env[1].0, "NO_PROXY");
        assert_eq!(env[2].0, "no_proxy");
        assert!(env[1].1.contains("corp.internal"));
        assert!(env[1].1.contains("127.0.0.1"));
        assert!(env[1].1.contains("localhost"));
        assert!(env[1].1.contains("::1"));
    }

    #[test]
    fn compile_custom_acp_launch_preserves_custom_args_and_no_proxy() {
        let mut env_map = BTreeMap::new();
        env_map.insert("MY_ACP_FLAG".to_owned(), "1".to_owned());
        let spec = CustomAcpHarnessSpec {
            id: "acp-goose".to_owned(),
            display_name: "Goose".to_owned(),
            binary: "goose".to_owned(),
            args: vec!["--stdio".to_owned(), "acp".to_owned()],
            env: env_map,
            default_model: Some("default".to_owned()),
            models: vec!["default".to_owned()],
            reads_agents_md_natively: true,
            enabled: true,
            created_at: 0,
            updated_at: 0,
        };
        let compiled = compile_acp_launch(
            &spec.id,
            Path::new("/tmp"),
            PermissionMode::Ask,
            None,
            &[],
            None,
            Some(&spec),
        );
        assert!(compiled.is_some());
        if let Some(c) = compiled {
            assert_eq!(c.args, vec!["--stdio", "acp"]);
            assert!(c.env.iter().any(|(k, v)| k == "MY_ACP_FLAG" && v == "1"));
            assert!(c.env.iter().any(|(k, v)| k == "NO_PROXY" && v.contains("127.0.0.1")));
        }
    }
}
