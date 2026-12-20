use std::time::{Duration, Instant};

use bytes::Bytes;
use http::{Method, Request};
use http_body_util::{BodyExt, Full};

use super::probe::parse_models_list_response;
use super::{GatewayRuntime, LocalEngineSnapshot};
use crate::ir::WireProtocol;

impl GatewayRuntime {
    /// Concurrently probe well-known local inference engines (`Ollama` on 11434 and `LM Studio`
    /// on 1234) with a short loopback timeout so users can attach local models in 1 click.
    pub async fn detect_local_engines(&self) -> Vec<LocalEngineSnapshot> {
        let targets = [
            ("ollama", "Ollama", "http://127.0.0.1:11434/v1"),
            ("lmstudio", "LM Studio", "http://127.0.0.1:1234/v1"),
        ];
        let futs = targets
            .into_iter()
            .map(|(preset_id, name, base_url)| async move {
                let started = Instant::now();
                let models_url = format!("{base_url}/models");
                let req = Request::builder()
                    .method(Method::GET)
                    .uri(&models_url)
                    .header("accept", "application/json")
                    .body(Full::new(Bytes::new()));
                let Ok(req) = req else {
                    return LocalEngineSnapshot {
                        preset_id: preset_id.to_owned(),
                        name: name.to_owned(),
                        base_url: base_url.to_owned(),
                        protocol: WireProtocol::OpenAiChat,
                        running: false,
                        latency_ms: started.elapsed().as_millis() as u64,
                        models: Vec::new(),
                    };
                };
                match tokio::time::timeout(Duration::from_millis(650), self.client.request(req))
                    .await
                {
                    Ok(Ok(resp)) if resp.status().is_success() => {
                        let bytes = resp
                            .into_body()
                            .collect()
                            .await
                            .map(|c| c.to_bytes())
                            .unwrap_or_default();
                        let models = parse_models_list_response(&bytes);
                        LocalEngineSnapshot {
                            preset_id: preset_id.to_owned(),
                            name: name.to_owned(),
                            base_url: base_url.to_owned(),
                            protocol: WireProtocol::OpenAiChat,
                            running: true,
                            latency_ms: started.elapsed().as_millis() as u64,
                            models,
                        }
                    }
                    _ => LocalEngineSnapshot {
                        preset_id: preset_id.to_owned(),
                        name: name.to_owned(),
                        base_url: base_url.to_owned(),
                        protocol: WireProtocol::OpenAiChat,
                        running: false,
                        latency_ms: started.elapsed().as_millis() as u64,
                        models: Vec::new(),
                    },
                }
            });
        futures_util::future::join_all(futs).await
    }
}
