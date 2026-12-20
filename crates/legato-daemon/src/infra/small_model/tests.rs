use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use legato_gateway::{ProviderRecord, ProviderVault, WireProtocol};
use legato_protocol::AgentBinding;
use serde::Deserialize;
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

use super::{Catalog, SmallModel, SmallModelError as Error, config, selector};
use crate::{DaemonConfig, DaemonHandle, start_server};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn provider(id: &str, url: &str, models: &[&str]) -> ProviderRecord {
    ProviderRecord {
        id: id.into(),
        name: id.into(),
        preset_id: None,
        protocol: WireProtocol::OpenAiChat,
        base_url: url.into(),
        enabled: true,
        models: models.iter().map(|m| m.to_string()).collect(),
        default_model: None,
        extra_headers: Default::default(),
        created_at: 0,
        updated_at: 0,
    }
}

async fn daemon(home: &Path) -> TestResult<DaemonHandle> {
    Ok(start_server(DaemonConfig {
        home_dir: home.to_owned(),
        socket_path: home.join("test.sock"),
        db_path: home.join("test.db"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::ZERO,
    })
    .await?)
}

fn models(catalog: &Catalog) -> Vec<(&str, &str, u8)> {
    catalog
        .candidates
        .iter()
        .map(|c| (c.provider_id.as_str(), c.model.as_str(), c.tier))
        .collect()
}

async fn wait_for_cache(home: &Path, expected: &Catalog) -> TestResult {
    timeout(Duration::from_secs(3), async {
        while Catalog::load(home).as_ref() != Some(expected) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    Ok(())
}

#[test]
fn ranks_configured_text_models_and_preserves_ties() -> TestResult {
    let tmp = tempdir()?;
    let vault = ProviderVault::open(tmp.path())?;
    let local = "http://127.0.0.1:11434";
    let mut a = provider(
        "a",
        local,
        &[
            "pro/acme",
            "team/demo-Pro",
            "gemini-2.5-flash-lite",
            "haiku",
            "team/haiku",
            "haiku",
            "text-embedding-3-small",
            "image-1",
            "whisper-1",
            "route:my-group",
            "bad id",
            "",
            "o3",
            "gpt-4o",
        ],
    );
    a.default_model = Some("haiku".into());
    vault.upsert_provider(a.clone(), None)?;
    let mut b = provider("b", "https://example.invalid", &[]);
    b.default_model = Some("haiku".into());
    vault.upsert_provider(b.clone(), None)?;
    let mut c = provider("c", local, &["nano"]);
    c.enabled = false;
    vault.upsert_provider(c, None)?;
    let first = selector::rank(vault.list_providers(), &Catalog::default());
    assert_eq!(
        models(&first),
        [
            ("a", "gemini-2.5-flash-lite", 0),
            ("a", "haiku", 1),
            ("a", "team/haiku", 1),
            ("a", "gpt-4o", 2),
            ("a", "team/demo-Pro", 3),
            ("a", "o3", 3),
            ("a", "pro/acme", 4),
        ]
    );
    a.models = vec!["fast-MINI".into(), "team/haiku".into(), "nano".into()];
    vault.upsert_provider(a, None)?;
    vault.upsert_provider(b, Some("fake-key".into()))?;
    let next = selector::rank(vault.list_providers(), &first);
    assert_eq!(
        models(&next),
        [
            ("a", "nano", 0),
            ("a", "haiku", 1),
            ("a", "team/haiku", 1),
            ("a", "fast-MINI", 1),
            ("b", "haiku", 1),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn cache_rebuilt_on_startup_and_provider_notifications_only() -> TestResult {
    let dir = tempdir()?;
    let home = dir.path();
    let path = home.join(config::FILE);
    std::fs::write(&path, b"broken")?;
    let handle = daemon(home).await?;
    let vault = &handle.state.gateway.vault;
    let service = &handle.state.small_model;
    assert_eq!(Catalog::load(home), Some(Catalog::default()));
    assert_eq!(
        service.generate("task", "text").await,
        Err(Error::Unavailable)
    );
    let mut changes = vault.subscribe_config_changes();
    let mut p = provider("one", "http://localhost:1234", &["haiku", "mini"]);
    vault.upsert_provider(p.clone(), Some("private-test-token".into()))?;
    assert!(changes.has_changed()?);
    changes.borrow_and_update();
    // No generate() call is needed for background persistence.
    let first = selector::rank(vault.list_providers(), &Catalog::default());
    wait_for_cache(home, &first).await?;
    let raw = std::fs::read_to_string(&path)?;
    assert!(!raw.contains("private-test-token") && !raw.contains("localhost"));
    let modified = path.metadata()?.modified()?;
    handle
        .state
        .orchestration
        .set_agent_binding("codex", AgentBinding::NativeOfficial)?;
    assert!(!changes.has_changed()?);
    assert!(!vault.delete_provider("missing")?);
    assert!(!changes.has_changed()?);
    p.models.reverse();
    vault.upsert_provider(p.clone(), Some("replacement-token".into()))?;
    assert!(changes.has_changed()?);
    assert_eq!(service.snapshot()?.as_ref(), &first);
    handle.shutdown().await;
    let handle = daemon(home).await?;
    assert_eq!(handle.state.small_model.snapshot()?.as_ref(), &first);
    assert_eq!(path.metadata()?.modified()?, modified);
    let vault = &handle.state.gateway.vault;
    p.enabled = false;
    vault.upsert_provider(p.clone(), None)?;
    wait_for_cache(home, &Catalog::default()).await?;
    p.enabled = true;
    vault.upsert_provider(p.clone(), None)?;
    p.models = vec!["nano".into()];
    vault.upsert_provider(p, None)?;
    let now = handle.state.small_model.snapshot()?;
    assert_eq!(models(&now), [("one", "nano", 0)]);
    wait_for_cache(home, &now).await?;
    assert!(vault.delete_provider("one")?);
    wait_for_cache(home, &Catalog::default()).await?;
    handle.shutdown().await;
    Ok(())
}

// Accept each request explicitly. Tests can hold one response open, replace a
// provider mid-request, and check that no further connection was attempted.
struct Upstream(TcpListener);

struct Call {
    stream: TcpStream,
    path: String,
    body: Value,
}

impl Upstream {
    async fn bind() -> TestResult<Self> {
        Ok(Self(TcpListener::bind(("127.0.0.1", 0)).await?))
    }

    fn url(&self) -> TestResult<String> {
        Ok(format!("http://{}", self.0.local_addr()?))
    }

    async fn next(&self) -> TestResult<Call> {
        timeout(Duration::from_secs(2), async {
            let (stream, _) = self.0.accept().await?;
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await?;
            let path = line
                .split_whitespace()
                .nth(1)
                .ok_or("missing path")?
                .to_owned();
            let mut length = None;
            loop {
                line.clear();
                if reader.read_line(&mut line).await? == 0 || line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = Some(value.trim().parse::<usize>()?);
                }
            }
            let mut bytes = vec![0; length.ok_or("missing content length")?];
            reader.read_exact(&mut bytes).await?;
            Ok(Call {
                stream: reader.into_inner(),
                path,
                body: serde_json::from_slice(&bytes)?,
            })
        })
        .await?
    }
}

impl Call {
    async fn respond(mut self, status: u16, body: Value) -> TestResult {
        let body = body.to_string();
        let raw = format!(
            "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nRetry-After: 10\r\n\r\n{body}",
            body.len()
        );
        self.stream.write_all(raw.as_bytes()).await?;
        Ok(())
    }

    async fn text(self, text: &str) -> TestResult {
        self.respond(200, json!({"choices":[{"message":{"content":text}}]}))
            .await
    }
}

fn generate(service: &Arc<SmallModel>) -> tokio::task::JoinHandle<Result<String, Error>> {
    let service = Arc::clone(service);
    tokio::spawn(async move { service.generate("summarize", "only this text").await })
}

#[tokio::test]
async fn visits_every_tier_once_and_decodes_all_gateway_protocols() -> TestResult {
    let dir = tempdir()?;
    let handle = daemon(dir.path()).await?;
    let mock = Upstream::bind().await?;
    let vault = &handle.state.gateway.vault;
    for (id, protocol, list) in [
        ("a", WireProtocol::OpenAiChat, vec!["opus", "nano", "nano"]),
        ("b", WireProtocol::Anthropic, vec!["mini"]),
        ("c", WireProtocol::OpenAiResponses, vec!["sonnet"]),
        ("d", WireProtocol::Gemini, vec!["custom-model"]),
    ] {
        let mut record = provider(id, &mock.url()?, &list);
        record.protocol = protocol;
        vault.upsert_provider(record, None)?;
    }
    let task = generate(&handle.state.small_model);
    let first = mock.next().await?;
    assert_eq!(first.path, "/v1/chat/completions");
    assert_eq!(first.body["model"], "nano");
    assert_eq!(
        first.body["messages"],
        json!([
        {"role":"system","content":"summarize"},
        {"role":"user","content":"only this text"}])
    );
    assert!(first.body.get("tools").is_none());
    first
        .respond(404, json!({"error":{"code":"model_not_found"}}))
        .await?;
    let second = mock.next().await?;
    assert_eq!(second.path, "/v1/messages");
    assert_eq!(second.body["model"], "mini");
    second
        .respond(200, json!({"content":[{"type":"text","text":"   "}]}))
        .await?;
    let third = mock.next().await?;
    assert_eq!(third.path, "/v1/responses");
    assert_eq!(third.body["model"], "sonnet");
    third
        .respond(
            200,
            json!({"status":"incomplete","output":[{"type":"message","content":"partial"}]}),
        )
        .await?;
    let fourth = mock.next().await?;
    assert_eq!(fourth.body["model"], "opus");
    fourth.respond(503, json!({})).await?;
    let last = mock.next().await?;
    assert_eq!(last.path, "/v1beta/models/custom-model:generateContent");
    last.respond(
        200,
        json!({"candidates":[{"content":{"parts":[
        {"text":"hidden","thought":true},{"text":"answer"}]}}]}),
    )
    .await?;
    assert_eq!(task.await??, "answer");
    handle.shutdown().await;
    Ok(())
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Intent {
    category: String,
}

#[tokio::test]
async fn typed_json_falls_back_on_syntax_and_type_errors() -> TestResult {
    let dir = tempdir()?;
    let handle = daemon(dir.path()).await?;
    let mock = Upstream::bind().await?;
    handle
        .state
        .gateway
        .vault
        .upsert_provider(provider("a", &mock.url()?, &["mini", "haiku", "pro"]), None)?;
    let service = Arc::clone(&handle.state.small_model);
    let task = tokio::spawn(async move {
        service
            .generate_json::<Intent>("category: string", "text")
            .await
    });
    for text in [
        "bad json",
        r#"{"category":42}"#,
        "```json\n{\"category\":\"chat\"}\n```",
    ] {
        let call = mock.next().await?;
        assert!(
            call.body["messages"][0]["content"]
                .as_str()
                .is_some_and(|v| v.contains("JSON"))
        );
        call.text(text).await?;
    }
    assert_eq!(task.await??.category, "chat");
    handle.shutdown().await;
    Ok(())
}

// Advance only the daemon's Tokio deadlines, with real socket I/O unpaused.
async fn advance(seconds: u64) {
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(seconds)).await;
    tokio::time::resume();
}

#[tokio::test]
async fn five_second_deadline_covers_the_body_and_recovers_after_cooldown() -> TestResult {
    let dir = tempdir()?;
    let handle = daemon(dir.path()).await?;
    let mock = Upstream::bind().await?;
    let service = &handle.state.small_model;
    handle
        .state
        .gateway
        .vault
        .upsert_provider(provider("one", &mock.url()?, &["nano", "opus"]), None)?;
    let task = generate(service);
    let mut first = mock.next().await?;
    assert_eq!(first.body["model"], "nano");
    first
        .stream
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{")
        .await?;
    advance(4).await;
    assert!(
        timeout(Duration::from_millis(30), mock.0.accept())
            .await
            .is_err()
    );
    advance(1).await;
    let second = mock.next().await?;
    assert_eq!(second.body["model"], "opus");
    second.text("backup").await?;
    assert_eq!(task.await??, "backup");
    let task = generate(service);
    let skipped = mock.next().await?;
    assert_eq!(skipped.body["model"], "opus");
    skipped.text("still cooling").await?;
    task.await??;
    advance(config::MODEL_COOLDOWN.as_secs() + 1).await;
    let task = generate(service);
    let recovered = mock.next().await?;
    assert_eq!(recovered.body["model"], "nano");
    recovered.text("primary").await?;
    assert_eq!(task.await??, "primary");
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn model_limit_respects_retry_after_without_blocking_siblings() -> TestResult {
    let dir = tempdir()?;
    let handle = daemon(dir.path()).await?;
    let mock = Upstream::bind().await?;
    handle
        .state
        .gateway
        .vault
        .upsert_provider(provider("one", &mock.url()?, &["nano", "mini"]), None)?;
    let service = &handle.state.small_model;
    let task = generate(service);
    mock.next()
        .await?
        .respond(429, json!({"error":{"scope":"model"}}))
        .await?;
    let second = mock.next().await?;
    assert_eq!(second.body["model"], "mini");
    second.text("backup").await?;
    task.await??;
    advance(9).await;
    let task = generate(service);
    let second = mock.next().await?;
    assert_eq!(second.body["model"], "mini");
    second.text("backup").await?;
    task.await??;
    advance(2).await;
    let task = generate(service);
    let first = mock.next().await?;
    assert_eq!(first.body["model"], "nano");
    first.text("restored").await?;
    task.await??;
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn provider_failures_skip_siblings_and_exhaust_the_chain() -> TestResult {
    let dir = tempdir()?;
    let handle = daemon(dir.path()).await?;
    let first = Upstream::bind().await?;
    let backup = Upstream::bind().await?;
    let gateway = &handle.state.gateway;
    gateway
        .vault
        .upsert_provider(provider("a", &first.url()?, &["nano", "mini"]), None)?;
    gateway
        .vault
        .upsert_provider(provider("b", &backup.url()?, &["mini", "opus"]), None)?;
    let service = &handle.state.small_model;
    let task = generate(service);
    first
        .next()
        .await?
        .respond(401, json!({"error":"rejected"}))
        .await?;
    let next = backup.next().await?;
    assert_eq!(next.body["model"], "mini");
    next.respond(429, json!({})).await?;
    assert_eq!(task.await?, Err(Error::InferenceFailed));
    assert_eq!(
        service.generate("task", "input").await,
        Err(Error::Unavailable)
    );
    assert_eq!(
        gateway.resilience.snapshot("a", "").state,
        legato_gateway::HealthState::AuthFailed
    );
    assert_eq!(
        gateway.resilience.snapshot("b", "").state,
        legato_gateway::HealthState::CoolingDown
    );
    gateway.resilience.reset_provider("b", None);
    let task = generate(service);
    backup.next().await?.text("ok").await?;
    assert_eq!(task.await??, "ok");
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn stale_candidates_never_route_to_an_unselected_provider() -> TestResult {
    let dir = tempdir()?;
    let handle = daemon(dir.path()).await?;
    let mock = Upstream::bind().await?;
    let vault = &handle.state.gateway.vault;
    for id in ["a", "b"] {
        vault.upsert_provider(provider(id, &mock.url()?, &["nano"]), None)?;
    }
    let task = generate(&handle.state.small_model);
    let first = mock.next().await?;
    vault.delete_provider("b")?;
    vault.upsert_provider(provider("c", &mock.url()?, &["nano"]), None)?;
    first.respond(404, json!({})).await?;
    assert_eq!(
        timeout(Duration::from_secs(1), task).await??,
        Err(Error::InferenceFailed)
    );
    assert!(
        timeout(Duration::from_millis(30), mock.0.accept())
            .await
            .is_err()
    );
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn invalid_input_stops_and_invalid_output_exhausts_distinct_candidates() -> TestResult {
    let dir = tempdir()?;
    let handle = daemon(dir.path()).await?;
    let mock = Upstream::bind().await?;
    let service = &handle.state.small_model;
    handle.state.gateway.vault.upsert_provider(
        provider("one", &mock.url()?, &["mini", "mini", "opus"]),
        None,
    )?;
    assert_eq!(
        service.generate("  ", "text").await,
        Err(Error::InvalidInput)
    );
    assert_eq!(
        service.generate_json::<Intent>("task", "").await,
        Err(Error::InvalidInput)
    );
    let task = generate(service);
    mock.next()
        .await?
        .respond(400, json!({"error":{"code":"invalid_request_error"}}))
        .await?;
    assert_eq!(task.await?, Err(Error::InvalidInput));
    let task = generate(service);
    let first = mock.next().await?;
    assert_eq!(first.body["model"], "mini");
    first.text("  ").await?;
    let last = mock.next().await?;
    assert_eq!(last.body["model"], "opus");
    last.respond(
        200,
        json!({"choices":[{"message":{"reasoning_content":"private"}}]}),
    )
    .await?;
    assert_eq!(task.await?, Err(Error::InvalidResponse));
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn three_shared_permits_and_cancellation_stops_fallback() -> TestResult {
    let dir = tempdir()?;
    let handle = daemon(dir.path()).await?;
    let mock = Upstream::bind().await?;
    let service = &handle.state.small_model;
    handle
        .state
        .gateway
        .vault
        .upsert_provider(provider("one", &mock.url()?, &["nano", "opus"]), None)?;
    let mut pending = Vec::new();
    for _ in 0..3 {
        let task = generate(service);
        let call = mock.next().await?;
        assert_eq!(call.body["model"], "nano");
        pending.push((task, call));
    }
    let other = Arc::clone(service);
    let waiting =
        tokio::spawn(async move { other.generate_json::<u32>("give a number", "text").await });
    assert!(
        timeout(Duration::from_millis(50), mock.0.accept())
            .await
            .is_err()
    );
    let (cancelled, _call) = pending.pop().ok_or("no pending task")?;
    cancelled.abort();
    assert!(cancelled.await.is_err_and(|e| e.is_cancelled()));
    let fourth = mock.next().await?;
    assert_eq!(fourth.body["model"], "nano");
    fourth.text("42").await?;
    assert_eq!(waiting.await??, 42);
    for (task, call) in pending {
        call.text("text").await?;
        task.await??;
    }
    assert_eq!(service.permits.available_permits(), 3);
    assert!(
        timeout(Duration::from_millis(30), mock.0.accept())
            .await
            .is_err()
    );
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn rejects_failed_updates_and_flushes_a_final_change_before_shutdown() -> TestResult {
    let dir = tempdir()?;
    let handle = daemon(dir.path()).await?;
    let vault = &handle.state.gateway.vault;
    let pending = vault.subscribe_config_changes();
    assert!(
        vault
            .upsert_provider(provider("bad", "invalid", &["bad"]), None)
            .is_err()
    );
    assert!(!pending.has_changed()?);
    vault.upsert_provider(provider("ok", "http://[::1]:1234", &["valid"]), None)?;
    handle.shutdown().await;
    let saved = Catalog::load(dir.path()).ok_or("missing cached ordering")?;
    assert_eq!(models(&saved), [("ok", "valid", config::UNKNOWN_TIER)]);
    Ok(())
}

#[tokio::test]
async fn identical_model_on_another_provider_is_a_distinct_candidate() -> TestResult {
    let dir = tempdir()?;
    let handle = daemon(dir.path()).await?;
    let first = Upstream::bind().await?;
    let backup = Upstream::bind().await?;
    let vault = &handle.state.gateway.vault;
    vault.upsert_provider(provider("a", &first.url()?, &["nano", "mini"]), None)?;
    vault.upsert_provider(provider("b", &backup.url()?, &["nano"]), None)?;
    let task = generate(&handle.state.small_model);
    let request = first.next().await?;
    assert_eq!(request.body["model"], "nano");
    request
        .respond(400, json!({"error":{"code":"unsupported_model"}}))
        .await?;
    let fallback = backup.next().await?;
    assert_eq!(fallback.body["model"], "nano");
    fallback.text("ok").await?;
    assert_eq!(task.await??, "ok");
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn provider_rpc_refreshes_catalog_and_preserves_client_broadcast() -> TestResult {
    let dir = tempdir()?;
    let handle = daemon(dir.path()).await?;
    let mock = Upstream::bind().await?;
    let service = &handle.state.small_model;
    let client = legato_client::DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();
    client
        .raw_call(
            "provider.upsert",
            json!({
                "id":"local", "name":"Local", "protocol":"openai_chat",
                "base_url":mock.url()?, "models":["opus","nano"]
            }),
        )
        .await?;
    let status = timeout(Duration::from_secs(2), async {
        loop {
            if let legato_protocol::PushEvent::GatewayUpdated(status) = events.recv().await?.1 {
                return Ok::<_, tokio::sync::broadcast::error::RecvError>(status);
            }
        }
    })
    .await??;
    assert_eq!(status.enabled_provider_count, 1);
    let task = generate(service);
    let call = mock.next().await?;
    assert_eq!(call.body["model"], "nano");
    call.text("result").await?;
    assert_eq!(task.await??, "result");
    let expected = service.snapshot()?;
    wait_for_cache(dir.path(), &expected).await?;
    client
        .raw_call("provider.delete", json!({"id":"local"}))
        .await?;
    assert_eq!(
        service.generate("task", "text").await,
        Err(Error::Unavailable)
    );
    wait_for_cache(dir.path(), &Catalog::default()).await?;
    handle.shutdown().await;
    Ok(())
}
