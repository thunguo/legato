//! Local, controllable HTTP fixture shared by inference and title tests.
use legato_gateway::{ProviderRecord, WireProtocol};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

use crate::{DaemonConfig, DaemonHandle, start_server};

pub(crate) type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

pub(crate) fn provider(id: &str, url: &str, models: &[&str]) -> ProviderRecord {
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

pub(crate) async fn daemon(home: &Path) -> TestResult<DaemonHandle> {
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

// Accept each request explicitly. Tests can hold one response open, replace a
// provider mid-request, and check that no further connection was attempted.
pub(crate) struct Upstream(pub(crate) TcpListener);

pub(crate) struct Call {
    pub(crate) stream: TcpStream,
    pub(crate) path: String,
    pub(crate) body: Value,
}

impl Upstream {
    pub(crate) async fn bind() -> TestResult<Self> {
        Ok(Self(TcpListener::bind(("127.0.0.1", 0)).await?))
    }

    pub(crate) fn url(&self) -> TestResult<String> {
        Ok(format!("http://{}", self.0.local_addr()?))
    }

    pub(crate) async fn next(&self) -> TestResult<Call> {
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
    pub(crate) async fn respond(mut self, status: u16, body: Value) -> TestResult {
        let body = body.to_string();
        let raw = format!(
            "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nRetry-After: 10\r\n\r\n{body}",
            body.len()
        );
        self.stream.write_all(raw.as_bytes()).await?;
        Ok(())
    }

    pub(crate) async fn text(self, text: &str) -> TestResult {
        self.respond(200, json!({"choices":[{"message":{"content":text}}]}))
            .await
    }
}
