use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use legato_protocol::{AgentBinding, IsolationMode};
use tokio::sync::mpsc;

use super::injection::{build_scoped_gateway_injection, copy_kimi_non_secret_user_settings};
use super::registry::{binary_in_path, extract_https_url};
use super::subprocess::{
    execute_cli_subprocess_with_home, parse_claude_stream_line, parse_codex_stream_line,
};
use crate::execution::types::{AdapterRunRequest, CliDialect};

#[test]
fn parses_claude_and_codex_jsonl_stream_events() {
    let claude_init = r#"{"type":"system","subtype":"init","session_id":"sess_claude_99"}"#;
    assert_eq!(
        parse_claude_stream_line(claude_init).session_id.as_deref(),
        Some("sess_claude_99")
    );

    let claude_delta =
        r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello "}}"#;
    assert_eq!(
        parse_claude_stream_line(claude_delta).text.as_deref(),
        Some("Hello ")
    );

    let codex_start = r#"{"type":"thread.started","thread_id":"thr_codex_42"}"#;
    assert_eq!(
        parse_codex_stream_line(codex_start).session_id.as_deref(),
        Some("thr_codex_42")
    );

    let codex_msg =
        r#"{"type":"item.completed","item":{"type":"agent_message","text":"Fixed issue #2."}}"#;
    assert_eq!(
        parse_codex_stream_line(codex_msg).text.as_deref(),
        Some("Fixed issue #2.")
    );

    assert_eq!(
        extract_https_url("Open https://auth.example.com/login?code=123 in your browser"),
        Some("https://auth.example.com/login?code=123".to_owned())
    );
}

#[test]
fn scoped_gateway_injection_covers_all_seven_harnesses_without_global_mutation()
-> Result<(), &'static str> {
    let claude = build_scoped_gateway_injection(
        CliDialect::ClaudeCode,
        "claude",
        "http://127.0.0.1:41234/t/openrouter",
        "lgw_secret",
        Some("claude-sonnet-4-6"),
    );
    assert!(
        claude
            .env
            .iter()
            .any(|(k, v)| k == "ANTHROPIC_BASE_URL" && v == "http://127.0.0.1:41234/t/openrouter")
    );
    assert!(
        claude
            .env
            .iter()
            .any(|(k, v)| k == "ANTHROPIC_AUTH_TOKEN" && v == "lgw_secret")
    );
    assert!(claude.prefix_args.is_empty());

    let codex = build_scoped_gateway_injection(
        CliDialect::Codex,
        "codex",
        "http://127.0.0.1:41234/t/route%3Apool",
        "lgw_secret",
        Some("gpt-5.4"),
    );
    assert!(
        codex
            .env
            .iter()
            .any(|(k, v)| k == "LEGATO_GATEWAY_TOKEN" && v == "lgw_secret")
    );
    assert!(codex.prefix_args.iter().any(|a| {
        a.contains("model_providers.legato.base_url=\"http://127.0.0.1:41234/t/route%3Apool/v1\"")
    }));

    let agy = build_scoped_gateway_injection(
        CliDialect::GenericAcp,
        "agy",
        "http://127.0.0.1:41234/t/gemini-key",
        "lgw_secret",
        Some("gemini-2.5-pro"),
    );
    assert!(
        agy.env
            .iter()
            .any(|(k, v)| k == "GOOGLE_GEMINI_BASE_URL"
                && v == "http://127.0.0.1:41234/t/gemini-key")
    );
    assert!(
        agy.env
            .iter()
            .any(|(k, v)| k == "GEMINI_API_KEY" && v == "lgw_secret")
    );
    assert!(agy.prefix_args.iter().any(|a| a == "--no-server"));
    assert!(agy.prefix_args.iter().any(|a| a.contains("modelProvider")));

    let kimi = build_scoped_gateway_injection(
        CliDialect::GenericAcp,
        "kimi",
        "http://127.0.0.1:41234/t/kimi-coding",
        "lgw_secret",
        Some("kimi-for-coding"),
    );
    let (env_key, filename, cfg) = kimi
        .scoped_config_env
        .as_ref()
        .ok_or("kimi scoped KIMI_CODE_HOME missing")?;
    assert_eq!(env_key, "KIMI_CODE_HOME");
    assert_eq!(filename, "config.toml");
    assert!(cfg.contains("base_url = \"http://127.0.0.1:41234/t/kimi-coding/v1\""));
    assert!(cfg.contains("model = \"kimi-for-coding\""));
    assert!(cfg.contains("protocol = \"openai\""));
    assert!(
        kimi.env
            .iter()
            .any(|(k, v)| k == "LEGATO_GATEWAY_TOKEN" && v == "lgw_secret")
    );
    assert!(!kimi.env.iter().any(|(k, _)| k == "KIMI_BASE_URL"));

    let opencode = build_scoped_gateway_injection(
        CliDialect::GenericAcp,
        "opencode",
        "http://127.0.0.1:41234/t/glm-coding",
        "lgw_secret",
        Some("glm-5.4"),
    );
    let oc_cfg = opencode
        .env
        .iter()
        .find(|(k, _)| k == "OPENCODE_CONFIG_CONTENT")
        .map(|(_, v)| v.as_str())
        .ok_or("OPENCODE_CONFIG_CONTENT missing")?;
    assert!(oc_cfg.contains("http://127.0.0.1:41234/t/glm-coding/v1"));
    assert!(oc_cfg.contains("legato/glm-5.4"));

    let pi = build_scoped_gateway_injection(
        CliDialect::GenericAcp,
        "pi",
        "http://127.0.0.1:41234/t/ollama",
        "lgw_secret",
        Some("qwen3-coder"),
    );
    let (pi_key, pi_file, pi_cfg) = pi
        .scoped_config_env
        .as_ref()
        .ok_or("pi scoped PI_CODING_AGENT_DIR missing")?;
    assert_eq!(pi_key, "PI_CODING_AGENT_DIR");
    assert_eq!(pi_file, "models.json");
    assert!(pi_cfg.contains("http://127.0.0.1:41234/t/ollama/v1"));
    assert!(pi_cfg.contains("qwen3-coder"));

    let dsh = build_scoped_gateway_injection(
        CliDialect::GenericAcp,
        "dsh",
        "http://127.0.0.1:41234/t/deepseek",
        "lgw_secret",
        Some("deepseek-reasoner"),
    );
    let (dsh_key, dsh_file, dsh_cfg) = dsh
        .scoped_config_env
        .as_ref()
        .ok_or("dsh scoped DSH_HOME missing")?;
    assert_eq!(dsh_key, "DSH_HOME");
    assert_eq!(dsh_file, "legato-gateway.yml");
    assert_eq!(dsh.scoped_file_flag.as_deref(), Some("--patch"));
    assert!(dsh_cfg.contains("baseURL: \"http://127.0.0.1:41234/t/deepseek/v1\""));
    assert!(dsh_cfg.contains("model: \"deepseek-reasoner\""));
    assert!(
        dsh.env
            .iter()
            .any(|(k, v)| k == "DEEPSEEK_BASE_URL" && v == "http://127.0.0.1:41234/t/deepseek/v1")
    );
    Ok(())
}

#[test]
fn kimi_non_secret_settings_copy_preserves_preferences_and_excludes_secrets()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src_kimi");
    let dst = tmp.path().join("dst_kimi");
    std::fs::create_dir_all(src.join("prompts"))?;
    std::fs::create_dir_all(src.join("logs"))?;
    std::fs::create_dir_all(&dst)?;

    std::fs::write(src.join("tui.toml"), "theme = \"dark\"\n")?;
    std::fs::write(src.join("keybindings.json"), "{\"submit\":\"enter\"}")?;
    std::fs::write(src.join("prompts/review.md"), "# Review prompt\n")?;
    std::fs::write(
        src.join("config.toml"),
        "secret_provider = \"do-not-copy\"\n",
    )?;
    std::fs::write(src.join("credentials.json"), "{\"token\":\"sk-secret\"}")?;
    std::fs::write(src.join("auth_state.json"), "{\"oauth\":\"sk-secret\"}")?;
    std::fs::write(src.join(".env"), "MOONSHOT_API_KEY=sk-secret\n")?;
    std::fs::write(src.join("logs/kimi.log"), "verbose log\n")?;

    copy_kimi_non_secret_user_settings(&src, &dst);

    assert_eq!(
        std::fs::read_to_string(dst.join("tui.toml"))?,
        "theme = \"dark\"\n"
    );
    assert_eq!(
        std::fs::read_to_string(dst.join("keybindings.json"))?,
        "{\"submit\":\"enter\"}"
    );
    assert_eq!(
        std::fs::read_to_string(dst.join("prompts/review.md"))?,
        "# Review prompt\n"
    );
    assert!(!dst.join("config.toml").exists());
    assert!(!dst.join("credentials.json").exists());
    assert!(!dst.join("auth_state.json").exists());
    assert!(!dst.join(".env").exists());
    assert!(!dst.join("logs").exists());
    Ok(())
}

async fn spawn_mock_openai_upstream(
    expected_reply: &'static str,
) -> Result<
    (
        String,
        Arc<std::sync::Mutex<Vec<(String, String)>>>,
        tokio::task::JoinHandle<()>,
    ),
    Box<dyn std::error::Error>,
> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let hits: Arc<std::sync::Mutex<Vec<(String, String)>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let hits_clone = Arc::clone(&hits);

    let task = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let hits_inner = Arc::clone(&hits_clone);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let Ok(n) = sock.read(&mut tmp).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none()
                        && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        let hdr = String::from_utf8_lossy(&buf[..pos]);
                        for line in hdr.lines() {
                            if let Some((k, v)) = line.split_once(':')
                                && k.eq_ignore_ascii_case("content-length")
                            {
                                content_len = v.trim().parse::<usize>().unwrap_or(0);
                            }
                        }
                    }
                    if let Some(end) = header_end
                        && buf.len() >= end + content_len
                    {
                        break;
                    }
                }
                let Some(end) = header_end else {
                    return;
                };
                let header_str = String::from_utf8_lossy(&buf[..end]).into_owned();
                let path = header_str
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("")
                    .to_owned();
                let body_str = String::from_utf8_lossy(&buf[end..]).into_owned();
                let req_json: serde_json::Value =
                    serde_json::from_str(&body_str).unwrap_or_else(|_| serde_json::json!({}));
                let model = req_json["model"]
                    .as_str()
                    .unwrap_or("mock-model")
                    .to_owned();
                let is_stream = req_json["stream"].as_bool().unwrap_or(false);
                if let Ok(mut guard) = hits_inner.lock() {
                    guard.push((path, model.clone()));
                }

                if is_stream {
                    let c1 = serde_json::json!({
                        "id": "chatcmpl_mock",
                        "object": "chat.completion.chunk",
                        "created": 1_700_000_000,
                        "model": model,
                        "choices": [{"index": 0, "delta": {"role": "assistant", "content": expected_reply}, "finish_reason": serde_json::Value::Null}]
                    });
                    let c2 = serde_json::json!({
                        "id": "chatcmpl_mock",
                        "object": "chat.completion.chunk",
                        "created": 1_700_000_000,
                        "model": model,
                        "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 8, "completion_tokens": 4, "total_tokens": 12}
                    });
                    let sse = format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n");
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse.len(),
                        sse
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                } else {
                    let body = serde_json::json!({
                            "id": "chatcmpl_mock",
                            "object": "chat.completion",
                            "created": 1_700_000_000,
                            "model": model,
                            "choices": [{"index": 0, "message": {"role": "assistant", "content": expected_reply}, "finish_reason": "stop"}],
                            "usage": {"prompt_tokens": 8, "completion_tokens": 4, "total_tokens": 12}
                        })
                        .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                }
                let _ = sock.flush().await;
            });
        }
    });
    Ok((format!("http://127.0.0.1:{port}"), hits, task))
}

fn seed_global_sentinel_configs(home: &Path) -> Result<Vec<(PathBuf, String)>, std::io::Error> {
    let sentinels = vec![
        (
            home.join(".claude/settings.json"),
            "{\"sentinel\":\"claude\"}\n".to_owned(),
        ),
        (
            home.join(".codex/config.toml"),
            "model = \"sentinel-codex\"\n".to_owned(),
        ),
        (
            home.join(".gemini/antigravity-cli/settings.json"),
            "{\"sentinel\":\"agy\"}\n".to_owned(),
        ),
        (
            home.join(".kimi-code/config.toml"),
            "default_model = \"sentinel-kimi\"\n".to_owned(),
        ),
        (
            home.join(".kimi-code/tui.toml"),
            "theme = \"kimi-user-pref\"\n".to_owned(),
        ),
        (
            home.join(".kimi-code/credentials.json"),
            "{\"token\":\"sentinel-secret\"}\n".to_owned(),
        ),
        (
            home.join(".config/opencode/opencode.json"),
            "{\"sentinel\":\"opencode\"}\n".to_owned(),
        ),
        (
            home.join(".pi/agent/models.json"),
            "{\"sentinel\":\"pi\"}\n".to_owned(),
        ),
        (home.join(".dsh/config.yml"), "sentinel: dsh\n".to_owned()),
    ];
    for (path, content) in &sentinels {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, content)?;
    }
    Ok(sentinels)
}

#[cfg(unix)]
#[tokio::test]
async fn all_seven_harnesses_route_subprocess_requests_through_real_gateway_without_global_mutation()
-> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;

    let (upstream_url, hits, mock_task) =
        spawn_mock_openai_upstream("LEGATO_GATEWAY_E2E_OK").await?;

    let tmp = tempfile::tempdir()?;
    let vault_dir = tmp.path().join("vault");
    let fake_home = tmp.path().join("fake_home");
    let work_dir = tmp.path().join("work");
    let bin_dir = tmp.path().join("bin");
    std::fs::create_dir_all(&vault_dir)?;
    std::fs::create_dir_all(&fake_home)?;
    std::fs::create_dir_all(&work_dir)?;
    std::fs::create_dir_all(&bin_dir)?;

    let sentinels = seed_global_sentinel_configs(&fake_home)?;

    let vault = Arc::new(legato_gateway::ProviderVault::open(&vault_dir)?);
    vault.upsert_provider(
        legato_gateway::ProviderRecord {
            id: "mock-openai".to_owned(),
            name: "Mock Upstream".to_owned(),
            preset_id: Some("openai-compat".to_owned()),
            protocol: legato_gateway::WireProtocol::OpenAiChat,
            base_url: format!("{upstream_url}/v1"),
            enabled: true,
            models: vec!["mock-model-7".to_owned()],
            default_model: Some("mock-model-7".to_owned()),
            extra_headers: std::collections::HashMap::new(),
            created_at: 0,
            updated_at: 0,
        },
        Some("sk-mock-upstream-key".to_owned()),
    )?;
    let gw_handle = legato_gateway::start_gateway(Arc::clone(&vault)).await?;

    // Build one portable python3 harness-stub binary that implements each CLI's exact config
    // reader + wire protocol and hits the REAL Legato Gateway loopback endpoint!
    let stub_script = bin_dir.join("harness_stub.py");
    std::fs::write(
        &stub_script,
        r#"#!/usr/bin/env python3
import json, os, re, sys, urllib.request

harness = os.environ["STUB_HARNESS"]
args = sys.argv[1:]

def post(url, headers, payload):
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json", **headers},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=10) as resp:
        return resp.read().decode("utf-8")

if harness == "claude":
    base = os.environ["ANTHROPIC_BASE_URL"]
    tok = os.environ["ANTHROPIC_AUTH_TOKEN"]
    assert os.environ.get("ANTHROPIC_API_KEY", "x") == "", "ANTHROPIC_API_KEY must be empty"
    raw = post(f"{base}/v1/messages", {"Authorization": f"Bearer {tok}"}, {
        "model": "mock-model-7",
        "max_tokens": 64,
        "messages": [{"role": "user", "content": "hi"}],
    })
    data = json.loads(raw)
    txt = data["content"][0]["text"]
    print(json.dumps({"type": "content_block_delta", "delta": {"type": "text_delta", "text": txt}}))

elif harness == "codex":
    base = None
    env_key = None
    for a in args:
        m = re.match(r'^model_providers\.legato\.base_url="(.+)"$', a)
        if m: base = m.group(1)
        m2 = re.match(r'^model_providers\.legato\.env_key="(.+)"$', a)
        if m2: env_key = m2.group(1)
    assert base and env_key, f"missing codex -c overrides: {args}"
    tok = os.environ[env_key]
    raw = post(f"{base}/responses", {"Authorization": f"Bearer {tok}"}, {
        "model": "mock-model-7",
        "input": "hi",
    })
    data = json.loads(raw)
    txt = data["output"][0]["content"][0]["text"]
    print(json.dumps({"type": "item.completed", "item": {"type": "agent_message", "text": txt}}))

elif harness == "agy":
    assert "--no-server" in args and "--settings" in args and "-p" in args, f"bad agy args: {args}"
    base = os.environ["GOOGLE_GEMINI_BASE_URL"]
    key = os.environ["GEMINI_API_KEY"]
    raw = post(
        f"{base}/v1beta/models/gemini-3.1-pro-preview:generateContent",
        {"x-goog-api-key": key},
        {"contents": [{"role": "user", "parts": [{"text": "hi"}]}]},
    )
    data = json.loads(raw)
    print(data["candidates"][0]["content"]["parts"][0]["text"])

elif harness == "kimi":
    khome = os.environ["KIMI_CODE_HOME"]
    assert os.path.isfile(os.path.join(khome, "tui.toml")), "non-secret tui.toml not copied"
    assert not os.path.exists(os.path.join(khome, "credentials.json")), "secret credentials leaked"
    cfg = open(os.path.join(khome, "config.toml")).read()
    assert 'protocol = "openai"' in cfg, "missing protocol = openai"
    base = re.search(r'^base_url\s*=\s*"([^"]+)"', cfg, re.M).group(1)
    key_env = re.search(r'^api_key_env\s*=\s*"([^"]+)"', cfg, re.M).group(1)
    model = re.search(r'^model\s*=\s*"([^"]+)"', cfg, re.M).group(1)
    raw = post(f"{base}/chat/completions", {"Authorization": f"Bearer {os.environ[key_env]}"}, {
        "model": model,
        "messages": [{"role": "user", "content": "hi"}],
    })
    print(json.loads(raw)["choices"][0]["message"]["content"])

elif harness == "opencode":
    cfg = json.loads(os.environ["OPENCODE_CONFIG_CONTENT"])
    prov = cfg["provider"]["legato"]["options"]
    model = cfg["model"].split("/", 1)[1]
    raw = post(f"{prov['baseURL']}/chat/completions", {"Authorization": f"Bearer {prov['apiKey']}"}, {
        "model": model,
        "messages": [{"role": "user", "content": "hi"}],
    })
    print(json.loads(raw)["choices"][0]["message"]["content"])

elif harness == "pi":
    pdir = os.environ["PI_CODING_AGENT_DIR"]
    cfg = json.loads(open(os.path.join(pdir, "models.json")).read())
    prov = cfg["providers"]["legato"]
    key_ref = prov["apiKey"]
    tok = os.environ[key_ref[1:]] if key_ref.startswith("$") else key_ref
    model = prov["models"][0]["id"]
    raw = post(f"{prov['baseUrl']}/chat/completions", {"Authorization": f"Bearer {tok}"}, {
        "model": model,
        "messages": [{"role": "user", "content": "hi"}],
    })
    print(json.loads(raw)["choices"][0]["message"]["content"])

elif harness == "dsh":
    assert "--profile" in args and "headless" in args and "--patch" in args, f"bad dsh args: {args}"
    patch_file = args[args.index("--patch") + 1]
    patch_txt = open(patch_file).read()
    base = re.search(r'baseURL:\s*"([^"]+)"', patch_txt).group(1)
    model = re.search(r'model:\s*"([^"]+)"', patch_txt).group(1)
    tok = os.environ["LEGATO_GATEWAY_TOKEN"]
    raw = post(f"{base}/chat/completions", {"Authorization": f"Bearer {tok}"}, {
        "model": model,
        "messages": [{"role": "user", "content": "hi"}],
    })
    print(json.loads(raw)["choices"][0]["message"]["content"])
else:
    sys.exit(2)
"#,
    )?;
    let mut perms = std::fs::metadata(&stub_script)?.permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&stub_script, perms)?;

    let harnesses = [
        ("claude", CliDialect::ClaudeCode),
        ("codex", CliDialect::Codex),
        ("agy", CliDialect::GenericAcp),
        ("kimi", CliDialect::GenericAcp),
        ("opencode", CliDialect::GenericAcp),
        ("pi", CliDialect::GenericAcp),
        ("dsh", CliDialect::GenericAcp),
    ];

    for (agent_id, dialect) in harnesses {
        // Create a tiny per-harness executable wrapper that sets STUB_HARNESS without mutating parent env.
        let wrapper = bin_dir.join(format!("run_{agent_id}.sh"));
        std::fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nexport STUB_HARNESS=\"{agent_id}\"\nexec \"{}\" \"$@\"\n",
                stub_script.display()
            ),
        )?;
        let mut wperms = std::fs::metadata(&wrapper)?.permissions();
        wperms.set_mode(0o755);
        std::fs::set_permissions(&wrapper, wperms)?;

        let req = AdapterRunRequest {
            agent_id: agent_id.to_owned(),
            model: Some("mock-model-7".to_owned()),
            reasoning_effort: None,
            prompt: "Verify gateway routing".to_owned(),
            system_context: None,
            resume_session_id: None,
            isolation_mode: IsolationMode::ReadOnly,
            cwd: work_dir.clone(),
            role_label: "E2E".to_owned(),
            binding_override: Some(AgentBinding::LegatoGateway {
                target_id: "mock-openai".to_owned(),
                default_model: Some("mock-model-7".to_owned()),
            }),
            attention_ctx: None,
            mcp_injection: None,
            native_permission: None,
            disable_claude_auto_memory: false,
        };

        let (tx, _rx) = mpsc::unbounded_channel();
        let gw_rt = Arc::clone(&gw_handle.runtime);
        let fh = fake_home.clone();
        let out = tokio::task::spawn_blocking(move || {
            execute_cli_subprocess_with_home(&wrapper, dialect, Some(&gw_rt), &req, &tx, Some(&fh))
        })
        .await??;

        assert!(
            out.full_text.contains("LEGATO_GATEWAY_E2E_OK"),
            "harness `{agent_id}` did not receive translated gateway response: {:?}",
            out.full_text
        );
    }

    // Verify ALL 7 harnesses hit the mock upstream with the exact resolved model `mock-model-7`!
    let recorded = hits.lock().map_err(|_| "lock poisoned")?.clone();
    assert_eq!(
        recorded.len(),
        7,
        "expected all 7 harnesses to hit mock upstream through Legato Gateway, got: {recorded:?}"
    );
    for (path, model) in &recorded {
        assert_eq!(path, "/v1/chat/completions");
        assert_eq!(model, "mock-model-7");
    }

    // Verify ZERO global config mutation in fake $HOME!
    for (path, expected_content) in &sentinels {
        let actual = std::fs::read_to_string(path)?;
        assert_eq!(
            &actual,
            expected_content,
            "global config file {} was mutated!",
            path.display()
        );
    }

    gw_handle.shutdown().await;
    mock_task.abort();
    Ok(())
}

/// Real-binary live E2E verification against ALL 7 installed CLIs on a developer Mac
/// (`claude`, `codex`, `agy`, `kimi`, `opencode`, `pi`, `dsh`) routed through a REAL
/// Legato Gateway instance to a mock OpenAI Chat upstream with an isolated fake `$HOME`.
/// Run manually via:
/// `cargo test -p legato-daemon live_all_seven_real_clis -- --ignored --nocapture`
#[ignore]
#[tokio::test]
async fn live_all_seven_real_clis_route_through_legato_gateway_without_global_mutation()
-> Result<(), Box<dyn std::error::Error>> {
    let (upstream_url, hits, mock_task) =
        spawn_mock_openai_upstream("LIVE_REAL_CLI_GATEWAY_OK").await?;

    let tmp = tempfile::tempdir()?;
    let vault_dir = tmp.path().join("vault");
    let fake_home = tmp.path().join("fake_home");
    let work_dir = tmp.path().join("work");
    std::fs::create_dir_all(&vault_dir)?;
    std::fs::create_dir_all(&fake_home)?;
    std::fs::create_dir_all(&work_dir)?;

    let sentinels = seed_global_sentinel_configs(&fake_home)?;

    let vault = Arc::new(legato_gateway::ProviderVault::open(&vault_dir)?);
    vault.upsert_provider(
        legato_gateway::ProviderRecord {
            id: "mock-live".to_owned(),
            name: "Mock Live Upstream".to_owned(),
            preset_id: Some("openai-compat".to_owned()),
            protocol: legato_gateway::WireProtocol::OpenAiChat,
            base_url: format!("{upstream_url}/v1"),
            enabled: true,
            models: vec!["mock-live-model".to_owned()],
            default_model: Some("mock-live-model".to_owned()),
            extra_headers: std::collections::HashMap::new(),
            created_at: 0,
            updated_at: 0,
        },
        Some("sk-mock-live-key".to_owned()),
    )?;
    let gw_handle = legato_gateway::start_gateway(Arc::clone(&vault)).await?;

    let harnesses = [
        ("claude", "claude", CliDialect::ClaudeCode),
        ("codex", "codex", CliDialect::Codex),
        ("agy", "agy", CliDialect::GenericAcp),
        ("kimi", "kimi", CliDialect::GenericAcp),
        ("opencode", "opencode", CliDialect::GenericAcp),
        ("pi", "pi", CliDialect::GenericAcp),
        ("dsh", "dsh", CliDialect::GenericAcp),
    ];

    for (agent_id, bin_name, dialect) in harnesses {
        let bin = binary_in_path(bin_name)
            .ok_or_else(|| format!("CLI `{bin_name}` not installed in PATH"))?;
        let before_hits = hits.lock().map_err(|_| "lock")?.len();

        let req = AdapterRunRequest {
            agent_id: agent_id.to_owned(),
            model: Some("mock-live-model".to_owned()),
            reasoning_effort: None,
            prompt: "Reply with LIVE_REAL_CLI_GATEWAY_OK only.".to_owned(),
            system_context: None,
            resume_session_id: None,
            isolation_mode: IsolationMode::ReadOnly,
            cwd: work_dir.clone(),
            role_label: "LiveE2E".to_owned(),
            binding_override: Some(AgentBinding::LegatoGateway {
                target_id: "mock-live".to_owned(),
                default_model: Some("mock-live-model".to_owned()),
            }),
            attention_ctx: None,
            mcp_injection: None,
            native_permission: None,
            disable_claude_auto_memory: false,
        };

        let (tx, _rx) = mpsc::unbounded_channel();
        let gw_rt = Arc::clone(&gw_handle.runtime);
        let fh = fake_home.clone();
        let out = tokio::time::timeout(
            Duration::from_secs(30),
            tokio::task::spawn_blocking(move || {
                execute_cli_subprocess_with_home(&bin, dialect, Some(&gw_rt), &req, &tx, Some(&fh))
            }),
        )
        .await???;

        let after_hits = hits.lock().map_err(|_| "lock")?.len();
        assert!(
            after_hits > before_hits,
            "real CLI `{agent_id}` did not hit Legato Gateway upstream (stdout={:?}, stderr={:?})",
            out.full_text,
            out.stderr_diagnostics
        );
        assert!(
            out.full_text.contains("LIVE_REAL_CLI_GATEWAY_OK"),
            "real CLI `{agent_id}` output missing expected text: stdout={:?} stderr={:?}",
            out.full_text,
            out.stderr_diagnostics
        );
    }

    // Verify sentinel global config files were NEVER mutated by any of the 7 real CLIs!
    for (path, expected_content) in &sentinels {
        let actual = std::fs::read_to_string(path)?;
        assert_eq!(
            &actual,
            expected_content,
            "real CLI mutated global sentinel file {}!",
            path.display()
        );
    }

    gw_handle.shutdown().await;
    mock_task.abort();
    Ok(())
}
