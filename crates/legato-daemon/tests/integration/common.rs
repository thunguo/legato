use std::time::Duration;

use legato_daemon::DaemonConfig;
use legato_protocol::{PushEvent, RunStatus};

pub fn test_config(dir: &std::path::Path, ws_port: Option<u16>) -> DaemonConfig {
    DaemonConfig {
        home_dir: dir.to_path_buf(),
        socket_path: dir.join("legatod.sock"),
        db_path: dir.join("legato.sqlite3"),
        ws_port,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::from_millis(2),
    }
}

pub async fn wait_run_succeeded(
    events: &mut tokio::sync::broadcast::Receiver<(u64, PushEvent)>,
    run_id: &str,
) -> Vec<PushEvent> {
    let mut seen = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok((_seq, ev))) =
            tokio::time::timeout(Duration::from_secs(2), events.recv()).await
        {
            let done = matches!(
                &ev,
                PushEvent::RunUpdated(r) if r.id == run_id && r.status == RunStatus::Succeeded
            );
            seen.push(ev);
            if done {
                return seen;
            }
        }
    }
    seen
}

pub fn make_test_agent_info(id: &str) -> legato_protocol::AgentInfo {
    legato_protocol::AgentInfo {
        id: id.to_owned(),
        display_name: id.to_owned(),
        binary_name: id.to_owned(),
        availability: legato_protocol::AgentAvailability::Ready,
        version: Some("1.0".to_owned()),
        auth_source: Some("official_oauth".to_owned()),
        default_model: Some("test-model".to_owned()),
        models: vec!["test-model".to_owned()],
        model_catalog: Vec::new(),
        reasoning_efforts: vec!["medium".to_owned()],
        auth_methods: Vec::new(),
        active_binding: Some(legato_protocol::AgentBinding::NativeOfficial),
        capabilities: legato_protocol::AgentCapabilities {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: true,
            vision: false,
            cost_reporting: false,
            ..Default::default()
        },
        permission_schema: Default::default(),
        install_hint: None,
        login_hint: None,
        diagnostics: None,
    }
}
