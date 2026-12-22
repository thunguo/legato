use std::convert::Infallible;

use futures_util::stream;
use http::Response;
use http_body_util::{BodyExt, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::time::timeout;

use super::inbound::{Frames, Framing, SseEvent, decode, shared_message};
use super::pending::Pending;
use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn oversized_unterminated_child_frames_fail_only_the_owner_and_resync() -> TestResult {
    for framing in [Framing::Stdio, Framing::Sse] {
        let pending = Pending::default();
        let mut child = pending.register(12, CallMode::Code);
        let mut ordinary = pending.register(13, CallMode::Normal);
        let mut frames = Frames::new(framing, Some(&pending));
        let prefix = if framing == Framing::Sse {
            "data: "
        } else {
            ""
        };
        assert!(
            frames
                .push(format!("{prefix}{{\"id\":12,\"result\":\"").as_bytes())
                .is_none()
        );
        for _ in 0..512 {
            assert!(frames.push(&[b'x'; 8192]).is_none());
        }
        assert_eq!(child.try_recv()?, Err(CallMode::Code.too_large()));
        assert!(pending.mode(12).is_none());
        assert!(pending.mode(13) == Some(CallMode::Normal));
        assert!(frames.push(b"\"}\n").is_none());
        if framing == Framing::Sse {
            assert!(frames.push(b"\n").is_none());
        }
        // A subsequent normal response may exceed the code budget.
        assert!(
            frames
                .push(format!("{prefix}{{\"id\":13,\"result\":").as_bytes())
                .is_none()
        );
        for _ in 0..512 {
            assert!(frames.push(&[b' '; 8192]).is_none());
        }
        let mut raw = frames.push(b"42}\n");
        if framing == Framing::Sse {
            raw = frames.push(b"\n");
        }
        let raw = raw.ok_or("missing ordinary frame")?;
        let len = raw.len();
        let data = if framing == Framing::Sse {
            SseEvent::parse(&raw).data.into_owned()
        } else {
            raw
        };
        assert!(shared_message(&pending, &data, len).is_none());
        assert_eq!(ordinary.try_recv()??, 42);
    }
    Ok(())
}

#[test]
fn sse_preserves_split_utf8_crlf_and_limits_multiline_events() -> TestResult {
    let pending = Pending::default();
    let mut frames = Frames::new(Framing::Sse, Some(&pending));
    for &byte in "event: message\r\ndata: 中\r\ndata: 文\r\n\r".as_bytes() {
        assert!(frames.push(&[byte]).is_none());
    }
    let raw = frames.push(b"\n").ok_or("missing event")?;
    assert_eq!(SseEvent::parse(&raw).data.as_ref(), "中\n文".as_bytes());
    let mut child = pending.register(5, CallMode::Code);
    assert!(frames.push(b"data: {\"id\":5,\"result\":[\n").is_none());
    let line = format!("data: {}\n", " ".repeat(8192));
    for _ in 0..512 {
        assert!(frames.push(line.as_bytes()).is_none());
    }
    assert_eq!(child.try_recv()?, Err(CallMode::Code.too_large()));
    Ok(())
}

#[test]
fn shared_routing_ignores_reverse_and_nested_ids_and_checks_late_ids() -> TestResult {
    let pending = Pending::default();
    let mut child = pending.register(1, CallMode::Code);
    let reverse = br#"{"id":1,"method":"ping","params":{"result":0}}"#;
    assert!(shared_message(&pending, reverse, reverse.len()).is_some());
    let partial = br#"{"result":{"id":1},"id":1"#;
    assert!(shared_message(&pending, partial, partial.len()).is_none());
    let late = br#"{"result":{"id":2},"id":1}"#;
    assert!(shared_message(&pending, late, CallMode::Code.limit() + 1).is_none());
    assert_eq!(child.try_recv()?, Err(CallMode::Code.too_large()));
    Ok(())
}

#[test]
fn code_checks_depth_outside_strings_and_exact_byte_boundary() -> TestResult {
    let nested = format!("{}0{}", "[".repeat(33), "]".repeat(33));
    assert!(decode(nested.as_bytes(), CallMode::Code).is_err());
    assert!(decode(nested.as_bytes(), CallMode::Normal).is_ok());
    let dense = format!("[{}0]", "0,".repeat(131_072));
    assert!(decode(dense.as_bytes(), CallMode::Code).is_err());
    let text = "\"[\\{".repeat(64);
    let mut bytes = serde_json::to_vec(&text)?;
    bytes.resize(4 * 1024 * 1024, b' ');
    assert_eq!(decode(&bytes, CallMode::Code)?, text);
    bytes.push(b' ');
    assert_eq!(
        decode(&bytes, CallMode::Code),
        Err(CallMode::Code.too_large())
    );
    Ok(())
}

// In-process fixture. Chunked bodies intentionally have no Content-Length.
async fn fixture()
-> Result<(McpUpstreamClient, mpsc::UnboundedReceiver<Value>), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let url = format!("http://{}/mcp", listener.local_addr()?);
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let tx = tx.clone();
            let service = service_fn(move |req: Request<Incoming>| {
                let tx = tx.clone();
                async move {
                    let session = req
                        .headers()
                        .get("mcp-session-id")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                    let bytes = req
                        .into_body()
                        .collect()
                        .await
                        .map_err(std::io::Error::other)?
                        .to_bytes();
                    let msg: Value = serde_json::from_slice(&bytes)?;
                    let name = msg["params"]["name"].as_str();
                    if msg["method"] != "initialize" && msg["method"] != "notifications/initialized"
                    {
                        let mut captured = msg.clone();
                        captured["session"] = json!(session);
                        tx.send(captured).map_err(std::io::Error::other)?;
                    }
                    if name == Some("hold") {
                        std::future::pending::<()>().await;
                    }
                    let reply = json!({"id":msg["id"],"result":{"ok":true}}).to_string();
                    let mut builder = Response::builder();
                    if msg["method"] == "initialize" {
                        builder = builder.header("mcp-session-id", "first");
                    } else if name == Some("other") {
                        builder = builder.header("mcp-session-id", "second");
                    }
                    let mut chunks = Vec::new();
                    match name {
                        Some("large" | "error") => {
                            if name == Some("error") {
                                builder = builder.status(500);
                            }
                            chunks.resize(64, Bytes::from(vec![b' '; 65536]));
                            chunks.push(Bytes::from(reply));
                        }
                        Some("events") => {
                            builder = builder.header("content-type", "text/event-stream");
                            chunks.resize(64, Bytes::from(format!(":{}\n\n", "x".repeat(65533))));
                            chunks.push(Bytes::from(format!("data: {reply}\n\n")));
                        }
                        _ => chunks.push(Bytes::from(reply)),
                    }
                    let frames = stream::iter(
                        chunks
                            .into_iter()
                            .map(|chunk| Ok::<_, Infallible>(Frame::data(chunk))),
                    );
                    builder
                        .body(StreamBody::new(frames))
                        .map_err(std::io::Error::other)
                }
            });
            tokio::spawn(async move {
                let _ = http1::Builder::new()
                    .serve_connection(TokioIo::new(socket), service)
                    .await;
            });
        }
    });
    let client = McpUpstreamClient::connect_streamable_http(
        &url,
        &BTreeMap::new(),
        None,
        None,
        Duration::from_secs(10),
        McpClientCallbacks::default(),
    )
    .await?;
    Ok((client, rx))
}

#[tokio::test]
async fn chunked_json_error_and_sse_are_limited_across_frames() -> TestResult {
    let (client, _rx) = fixture().await?;
    for name in ["large", "error", "events"] {
        assert_eq!(
            client.call_code_tool(name, json!({}), None, None).await,
            Err(CallMode::Code.too_large())
        );
    }
    for name in ["large", "events"] {
        assert_eq!(
            client.call_tool(name, json!({}), None, None).await?["ok"],
            true
        );
    }
    Ok(())
}

#[tokio::test]
async fn dropped_child_cancels_its_upstream_id_only() -> TestResult {
    let (client, mut rx) = fixture().await?;
    let mut child =
        Box::pin(client.call_code_tool("hold", json!({}), Some(json!(777)), Some("key")));
    let request = tokio::select! {
        request = rx.recv() => request.ok_or("missing child request")?,
        result = &mut child => return Err(format!("child ended early: {result:?}").into()),
    };
    assert_eq!(request["params"]["_meta"]["progressToken"], 777);
    assert_eq!(
        request["params"]["_meta"]["legato.dev/idempotencyKey"],
        "key"
    );
    assert_eq!(
        client.call_tool("other", json!({}), None, None).await?["ok"],
        true
    );
    let other = rx.try_recv()?;
    assert_ne!(request["id"], other["id"]);
    drop(child);
    let cancel = timeout(Duration::from_secs(3), rx.recv())
        .await?
        .ok_or("missing cancellation")?;
    assert_eq!(cancel["method"], "notifications/cancelled");
    assert_eq!(request["session"], "first");
    assert_eq!(cancel["session"], request["session"]);
    assert_eq!(cancel["params"]["requestId"], request["id"]);
    assert_ne!(cancel["params"]["requestId"], 777);
    assert!(rx.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn dropping_guard_unlinks_pending_immediately_and_ignores_late_replies() -> TestResult {
    let (client, mut rx) = fixture().await?;
    let pending = Pending::default();
    let mut guard = InFlight::new(&client.inner, 41, CallMode::Code);
    let mut child = guard.register(&pending);
    let mut other = pending.register(42, CallMode::Normal);
    drop(guard);
    assert!(pending.mode(41).is_none());
    pending.respond(41, Ok(json!({"result":"late"})));
    assert_eq!(
        child.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    );
    pending.respond(42, Ok(json!({"result":"ordinary"})));
    assert_eq!(other.try_recv()??, "ordinary");
    let cancel = timeout(Duration::from_secs(3), rx.recv())
        .await?
        .ok_or("missing cancellation")?;
    assert_eq!(cancel["params"]["requestId"], 41);
    Ok(())
}
