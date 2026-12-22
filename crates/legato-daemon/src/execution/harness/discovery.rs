use std::env;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use legato_gateway::GatewayRuntime;
use legato_protocol::{
    AgentAvailability, AgentBinding, AgentInfo, AuthMethodInfo, ModelInfo, SetupAction, SetupEvent,
    SetupStage,
};

use super::adapters::{CliStreamingAdapter, LocalStreamingAdapter};
use crate::execution::catalog::{default_auth_methods_for_agent, probe_cli_live};
use crate::execution::types::AgentAdapter;
use crate::infra::OrchestrationStore;
use crate::infra::harness_permissions::{DiscoveredAcpMode, permission_schema_for_harness};
use crate::infra::harness_specs::{ALL_HARNESSES, HarnessSpec};
use crate::infra::sandbox::home_dir;

/// Stream a Magpie-style install or OAuth login command and emit structured `SetupEvent` frames.
pub fn run_setup_command_streaming(
    agent_id: String,
    action: SetupAction,
    command_str: String,
    emit: impl Fn(SetupEvent) + Send + Sync + 'static,
) {
    let emit = Arc::new(emit);
    emit(SetupEvent {
        agent_id: agent_id.clone(),
        action,
        stage: SetupStage::Running,
        line: format!("$ {command_str}"),
        auth_url: None,
        exit_code: None,
    });

    let child_res = Command::new("sh")
        .arg("-c")
        .arg(&command_str)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();

    let mut child = match child_res {
        Ok(c) => c,
        Err(err) => {
            emit(SetupEvent {
                agent_id,
                action,
                stage: SetupStage::Failed,
                line: err.to_string(),
                auth_url: None,
                exit_code: Some(-1),
            });
            return;
        }
    };

    let stderr_thread = child.stderr.take().map(|stderr| {
        let emit_err = Arc::clone(&emit);
        let aid = agent_id.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let auth_url = extract_https_url(&line);
                emit_err(SetupEvent {
                    agent_id: aid.clone(),
                    action,
                    stage: SetupStage::Running,
                    line,
                    auth_url,
                    exit_code: None,
                });
            }
        })
    });

    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let auth_url = extract_https_url(&line);
            emit(SetupEvent {
                agent_id: agent_id.clone(),
                action,
                stage: SetupStage::Running,
                line,
                auth_url,
                exit_code: None,
            });
        }
    }

    if let Some(t) = stderr_thread {
        let _ = t.join();
    }

    match child.wait() {
        Ok(status) => {
            let code = status.code().unwrap_or(-1);
            emit(SetupEvent {
                agent_id,
                action,
                stage: if status.success() {
                    SetupStage::Succeeded
                } else {
                    SetupStage::Failed
                },
                line: if status.success() {
                    "Completed successfully.".to_owned()
                } else {
                    format!("Command exited with status {code}.")
                },
                auth_url: None,
                exit_code: Some(code),
            });
        }
        Err(err) => {
            emit(SetupEvent {
                agent_id,
                action,
                stage: SetupStage::Failed,
                line: err.to_string(),
                auth_url: None,
                exit_code: Some(-1),
            });
        }
    }
}

/// Extract an OAuth sign-in URL (`https://...`) from CLI output if present.
#[must_use]
pub fn extract_https_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let rest = &line[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '>' | ']'))
        .unwrap_or(rest.len());
    let url = &rest[..end];
    (url.len() > "https://".len()).then(|| url.to_owned())
}

pub(super) fn static_catalog(spec: &HarnessSpec) -> Vec<ModelInfo> {
    spec.models
        .iter()
        .map(|m| ModelInfo {
            id: (*m).to_owned(),
            display_name: (*m).to_owned(),
            is_default: *m == spec.default_model,
            reasoning_efforts: spec
                .reasoning_efforts
                .iter()
                .map(|r| (*r).to_owned())
                .collect(),
            default_effort: spec.reasoning_efforts.first().map(|r| (*r).to_owned()),
            release_date: None,
        })
        .collect()
}

pub(super) fn resolve_gateway_target_models(
    gw: &GatewayRuntime,
    target_id: &str,
    binding_default: Option<&str>,
) -> (String, Vec<String>, Option<String>) {
    if let Some(gid) = target_id.strip_prefix("route:") {
        let groups = gw.vault.list_routing_groups();
        if let Some(grp) = groups.into_iter().find(|g| g.id == gid) {
            let mut models = Vec::new();
            for m in &grp.members {
                if let Some(mm) = &m.model
                    && !mm.is_empty()
                    && !models.iter().any(|x| x == mm)
                {
                    models.push(mm.clone());
                } else if let Some((prov, _)) = gw.vault.get_provider(&m.provider_id) {
                    for pm in prov.models {
                        if !models.iter().any(|x| x == &pm) {
                            models.push(pm);
                        }
                    }
                }
            }
            let def = binding_default
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .or_else(|| models.first().cloned());
            return (grp.name, models, def);
        }
    }

    if let Some((prov, _)) = gw.vault.get_provider(target_id) {
        let mut models = prov.models.clone();
        if let Some(dm) = &prov.default_model
            && !dm.is_empty()
            && !models.iter().any(|x| x == dm)
        {
            models.insert(0, dm.clone());
        }
        let def = binding_default
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or(prov.default_model)
            .or_else(|| models.first().cloned());
        return (prov.name, models, def);
    }

    (
        target_id.to_owned(),
        Vec::new(),
        binding_default.map(ToOwned::to_owned),
    )
}

fn build_one_discovered_adapter(
    spec: &HarnessSpec,
    live_cli_execution: bool,
    chunk_delay: Duration,
    probe_live_catalogs: bool,
    gateway: Option<Arc<GatewayRuntime>>,
    orchestration: Option<Arc<OrchestrationStore>>,
) -> Arc<dyn AgentAdapter> {
    // Even `--version` can initialize CLI profiles. Mock discovery must use only
    // the built-in catalog, independent of the developer's PATH and credentials.
    let binary_path = live_cli_execution
        .then(|| binary_in_path(spec.binary_name))
        .flatten();
    let (
        availability,
        auth_source,
        version,
        diagnostics,
        model_catalog,
        auth_methods,
        acp_modes,
        acp_current_mode_id,
    ) = match &binary_path {
        Some(path) => {
            if probe_live_catalogs && live_cli_execution {
                if let Some(outcome) = probe_cli_live(spec.id, path) {
                    let ver = outcome.version.or_else(|| probe_binary_version(path));
                    let methods: Vec<AuthMethodInfo> = if outcome.auth_methods.is_empty() {
                        default_auth_methods_for_agent(spec.id)
                    } else {
                        outcome.auth_methods
                    };
                    (
                        outcome.availability,
                        outcome.auth_source,
                        ver,
                        outcome.diagnostics,
                        outcome.models,
                        methods,
                        outcome.acp_modes,
                        outcome.acp_current_mode_id,
                    )
                } else {
                    let ver = probe_binary_version(path);
                    let auth = detect_local_auth(spec.id);
                    let avail = if auth.is_some() {
                        AgentAvailability::Ready
                    } else {
                        AgentAvailability::NeedsAuth
                    };
                    (
                        avail,
                        auth,
                        ver,
                        None,
                        Vec::new(),
                        default_auth_methods_for_agent(spec.id),
                        Vec::<DiscoveredAcpMode>::new(),
                        None::<String>,
                    )
                }
            } else {
                let ver = probe_binary_version(path);
                let auth = detect_local_auth(spec.id);
                let avail = if auth.is_some() {
                    AgentAvailability::Ready
                } else {
                    AgentAvailability::NeedsAuth
                };
                (
                    avail,
                    auth,
                    ver,
                    None,
                    Vec::new(),
                    default_auth_methods_for_agent(spec.id),
                    Vec::<DiscoveredAcpMode>::new(),
                    None::<String>,
                )
            }
        }
        None if !live_cli_execution => (
            AgentAvailability::Ready,
            None,
            None,
            None,
            static_catalog(spec),
            default_auth_methods_for_agent(spec.id),
            Vec::new(),
            None,
        ),
        None => (
            AgentAvailability::MissingCli,
            None,
            None,
            Some(format!("`{}` not found in PATH", spec.binary_name)),
            Vec::new(),
            default_auth_methods_for_agent(spec.id),
            Vec::<DiscoveredAcpMode>::new(),
            None::<String>,
        ),
    };

    let (default_model, models, reasoning_efforts) = if !model_catalog.is_empty() {
        let def = model_catalog
            .iter()
            .find(|m| m.is_default)
            .or_else(|| model_catalog.first())
            .map(|m| m.id.clone());
        let ids = model_catalog
            .iter()
            .map(|m| m.id.clone())
            .collect::<Vec<_>>();
        let mut efforts = Vec::new();
        for m in &model_catalog {
            for e in &m.reasoning_efforts {
                if !efforts.iter().any(|x| x == e) {
                    efforts.push(e.clone());
                }
            }
        }
        (def, ids, efforts)
    } else if !live_cli_execution {
        (
            Some(spec.default_model.to_owned()),
            spec.models.iter().map(|m| (*m).to_owned()).collect(),
            spec.reasoning_efforts
                .iter()
                .map(|r| (*r).to_owned())
                .collect(),
        )
    } else {
        (None, Vec::new(), Vec::new())
    };

    let live_modes_opt = (!acp_modes.is_empty()).then_some(acp_modes.as_slice());
    let permission_schema =
        permission_schema_for_harness(spec.id, live_modes_opt, acp_current_mode_id.as_deref());

    let info = AgentInfo {
        id: spec.id.to_owned(),
        display_name: spec.display_name.to_owned(),
        binary_name: spec.binary_name.to_owned(),
        availability,
        version,
        auth_source,
        default_model,
        models,
        model_catalog,
        reasoning_efforts,
        auth_methods,
        active_binding: Some(AgentBinding::NativeOfficial),
        capabilities: spec.agent_capabilities(),
        permission_schema,
        install_hint: Some(spec.install_hint.to_owned()),
        login_hint: Some(spec.login_hint.to_owned()),
        diagnostics,
    };

    if live_cli_execution && let Some(path) = binary_path {
        Arc::new(CliStreamingAdapter::new(
            info,
            spec.dialect,
            path,
            gateway,
            orchestration,
        ))
    } else {
        Arc::new(LocalStreamingAdapter::from_info(info, chunk_delay))
    }
}

pub(super) fn build_discovered_adapters(
    live_cli_execution: bool,
    chunk_delay: Duration,
    probe_live_catalogs: bool,
    gateway: Option<Arc<GatewayRuntime>>,
    orchestration: Option<Arc<OrchestrationStore>>,
) -> Vec<Arc<dyn AgentAdapter>> {
    // Always probe all 7 harnesses in parallel so cold startup never blocks serially on slow binaries.
    let mut adapters: Vec<Arc<dyn AgentAdapter>> = std::thread::scope(|s| {
        let handles: Vec<_> = ALL_HARNESSES
            .iter()
            .map(|spec| {
                let gw = gateway.clone();
                let orch = orchestration.clone();
                s.spawn(move || {
                    build_one_discovered_adapter(
                        spec,
                        live_cli_execution,
                        chunk_delay,
                        probe_live_catalogs,
                        gw,
                        orch,
                    )
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });

    adapters.push(Arc::new(LocalStreamingAdapter::studio_demo(chunk_delay)));
    adapters
}

fn detect_local_auth(agent_id: &str) -> Option<String> {
    let home = home_dir();
    match agent_id {
        "claude" => {
            if env::var_os("ANTHROPIC_API_KEY").is_some() {
                return Some("env:ANTHROPIC_API_KEY".to_owned());
            }
            if let Some(h) = &home
                && (h.join(".claude/.credentials.json").is_file()
                    || h.join(".claude.json").is_file()
                    || h.join(".claude/settings.json").is_file())
            {
                return Some("oauth_local".to_owned());
            }
            None
        }
        "codex" => {
            if env::var_os("OPENAI_API_KEY").is_some() {
                return Some("env:OPENAI_API_KEY".to_owned());
            }
            if let Some(h) = &home
                && (h.join(".codex/auth.json").is_file() || h.join(".codex/config.toml").is_file())
            {
                return Some("oauth_local".to_owned());
            }
            None
        }
        "agy" => {
            if env::var_os("GEMINI_API_KEY").is_some() {
                return Some("env:GEMINI_API_KEY".to_owned());
            }
            if let Some(h) = &home
                && (h.join(".gemini").is_dir() || h.join(".config/antigravity").is_dir())
            {
                return Some("oauth_local".to_owned());
            }
            None
        }
        "dsh" => {
            if env::var_os("DEEPSEEK_API_KEY").is_some() {
                return Some("env:DEEPSEEK_API_KEY".to_owned());
            }
            home.filter(|h| h.join(".dsh").is_dir())
                .map(|_| "local_config".to_owned())
        }
        "kimi" => {
            if env::var_os("MOONSHOT_API_KEY").is_some() {
                return Some("env:MOONSHOT_API_KEY".to_owned());
            }
            home.filter(|h| {
                h.join(".kimi-code/credentials.json").is_file()
                    || h.join(".kimi-code/config.toml").is_file()
                    || h.join(".kimi").is_dir()
            })
            .map(|_| "oauth_local".to_owned())
        }
        "pi" => {
            if env::var_os("ANTHROPIC_API_KEY").is_some() || env::var_os("OPENAI_API_KEY").is_some()
            {
                return Some("env:api_key".to_owned());
            }
            home.filter(|h| h.join(".pi/agent/auth.json").is_file())
                .map(|_| "oauth_local".to_owned())
        }
        "opencode" => {
            if let Some(h) = &home
                && (h.join(".local/share/opencode/auth.json").is_file()
                    || h.join(".config/opencode/opencode.json").is_file())
            {
                return Some("oauth_local".to_owned());
            }
            None
        }
        _ => Some("local_cli".to_owned()),
    }
}

fn probe_binary_version(path: &Path) -> Option<String> {
    let mut cmd = Command::new(path);
    cmd.arg("--version").stdin(Stdio::null());
    let out =
        super::process_group::run_std_command_with_timeout(cmd, Duration::from_secs(3)).ok()?;
    if !out.success {
        return None;
    }
    let first_line = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .trim()
        .to_owned();
    (!first_line.is_empty()).then_some(first_line)
}

pub(super) fn binary_in_path(binary: &str) -> Option<PathBuf> {
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join(binary);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    // Check well-known user/version-manager/Homebrew locations when Legato launches outside
    // an interactive login shell (GUI `.app` launches often miss nvm/volta/mise/bun/cargo shims).
    if let Some(home) = home_dir() {
        for rel in [
            ".kimi-code/bin",
            ".local/bin",
            ".cargo/bin",
            ".bun/bin",
            ".volta/bin",
            ".local/share/mise/shims",
            ".asdf/shims",
            ".npm-global/bin",
        ] {
            let candidate = home.join(rel).join(binary);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        // Scan `~/.nvm/versions/node/*/bin` (newest first by lexicographical version sort).
        let nvm_dir = home.join(".nvm/versions/node");
        if let Ok(entries) = std::fs::read_dir(&nvm_dir) {
            let mut versions: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            versions.sort();
            for ver_dir in versions.into_iter().rev() {
                let candidate = ver_dir.join("bin").join(binary);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    for sys_dir in ["/opt/homebrew/bin", "/usr/local/bin"] {
        let candidate = Path::new(sys_dir).join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[test]
fn offline_discovery_and_refresh_use_the_static_catalog_without_cli_metadata() {
    for refresh in [false, true] {
        for spec in ALL_HARNESSES {
            let info =
                build_one_discovered_adapter(spec, false, Duration::ZERO, refresh, None, None)
                    .info();
            assert_eq!(info.availability, AgentAvailability::Ready);
            assert!(info.auth_source.is_none() && info.version.is_none());
            assert_eq!(info.model_catalog, static_catalog(spec));
        }
    }
}
