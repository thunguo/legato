use super::*;
use http::Response;
use http_body_util::BodyExt;
use hyper::{body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;

#[tokio::test]
async fn both_http_transports_send_the_ledger_key_only_on_the_matching_write()
-> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let url = format!("http://{}/mcp", listener.local_addr()?);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let fixture = tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let tx = tx.clone();
            let service = service_fn(move |req: Request<Incoming>| {
                let tx = tx.clone();
                async move {
                    let headers = req.headers().clone();
                    let bytes = req
                        .into_body()
                        .collect()
                        .await
                        .map_err(std::io::Error::other)?
                        .to_bytes();
                    let body: Value = serde_json::from_slice(&bytes)?;
                    let reply = json!({"jsonrpc":"2.0","id":body["id"],"result":{"content":[]}});
                    tx.send((headers, body)).map_err(std::io::Error::other)?;
                    Response::builder()
                        .header("content-type", "application/json")
                        .body(Full::new(Bytes::from(reply.to_string())))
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
    let db = legato_db::Store::open_in_memory()?;
    let key = db.begin_external_side_effect(
        legato_db::EffectScope::Standalone,
        legato_db::ExternalOperation::McpWrite("chat__send"),
        None,
    )?;
    let client = McpUpstreamClient::connect_streamable_http(
        &url,
        &BTreeMap::new(),
        None,
        None,
        Duration::from_secs(5),
        McpClientCallbacks::default(),
    )
    .await?;
    let args = json!({"_meta":{"legato.dev/idempotencyKey":"forged"}});
    client
        .call_tool("send", args.clone(), Some(json!(17)), Some(&key))
        .await?;
    client.call_tool("list", args, None, None).await?;
    for method in ["initialize", "notifications/initialized"] {
        let (headers, body) = rx.try_recv()?;
        assert_eq!(body["method"], method);
        assert!(!headers.contains_key("idempotency-key"));
    }
    let (headers, write) = rx.try_recv()?;
    assert_eq!(headers["idempotency-key"], key);
    assert_eq!(write["params"]["_meta"]["progressToken"], 17);
    assert_eq!(write["params"]["_meta"]["legato.dev/idempotencyKey"], key);
    let (headers, read) = rx.try_recv()?;
    assert_eq!(read["params"]["name"], "list");
    assert!(!headers.contains_key("idempotency-key"));
    let configured = BTreeMap::from([("Idempotency-Key".to_owned(), "static".to_owned())]);
    post_json_raw(&build_http_client()?, &url, &configured, None, &write).await?;
    let (headers, _) = rx.try_recv()?;
    assert_eq!(headers.get_all("idempotency-key").iter().count(), 1);
    assert_eq!(headers["idempotency-key"], key);
    fixture.abort();
    Ok(())
}
