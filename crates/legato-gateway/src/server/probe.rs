use std::time::Instant;

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method, Request};
use http_body_util::{BodyExt, Full};
use serde_json::Value;

use super::{GatewayRuntime, ProviderTestResult, UPSTREAM_CONNECT_TIMEOUT};
use crate::ir::WireProtocol;

impl GatewayRuntime {
    /// Test connectivity and discover live models from an upstream provider URL + key.
    pub async fn probe_provider_models(
        &self,
        protocol: WireProtocol,
        base_url: &str,
        api_key: Option<&str>,
        extra_headers: &std::collections::HashMap<String, String>,
    ) -> ProviderTestResult {
        let started = Instant::now();
        let base = base_url.trim().trim_end_matches('/');
        let url = match protocol {
            WireProtocol::Anthropic => {
                if base.ends_with("/v1") {
                    format!("{base}/models")
                } else {
                    format!("{base}/v1/models")
                }
            }
            WireProtocol::OpenAiChat | WireProtocol::OpenAiResponses => {
                if base.ends_with("/v1") || base.ends_with("/v3") || base.ends_with("/v4") {
                    format!("{base}/models")
                } else {
                    format!("{base}/v1/models")
                }
            }
            WireProtocol::Gemini => {
                let mut u = if base.ends_with("/v1beta") {
                    format!("{base}/models")
                } else {
                    format!("{base}/v1beta/models")
                };
                if let Some(k) = api_key.filter(|s| !s.is_empty()) {
                    u.push_str("?key=");
                    u.push_str(k);
                }
                u
            }
        };

        let mut req_builder = Request::builder().method(Method::GET).uri(&url);
        req_builder = req_builder.header("accept", "application/json");
        req_builder = req_builder.header(
            "user-agent",
            format!("legato-gateway/{}", env!("CARGO_PKG_VERSION")),
        );
        if let Some(k) = api_key.filter(|s| !s.is_empty()) {
            match protocol {
                WireProtocol::Anthropic => {
                    req_builder = req_builder
                        .header("x-api-key", k)
                        .header("anthropic-version", "2023-06-01");
                }
                WireProtocol::OpenAiChat | WireProtocol::OpenAiResponses => {
                    req_builder = req_builder.header("authorization", format!("Bearer {k}"));
                }
                WireProtocol::Gemini => {}
            }
        }
        for (hk, hv) in extra_headers {
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(hk.as_bytes()),
                HeaderValue::from_str(hv),
            ) {
                req_builder = req_builder.header(name, val);
            }
        }

        let req = match req_builder.body(Full::new(Bytes::new())) {
            Ok(r) => r,
            Err(err) => {
                return ProviderTestResult {
                    ok: false,
                    latency_ms: started.elapsed().as_millis() as u64,
                    status_code: None,
                    models: Vec::new(),
                    error: Some(format!("invalid provider URL: {err}")),
                };
            }
        };

        let resp =
            match tokio::time::timeout(UPSTREAM_CONNECT_TIMEOUT, self.client.request(req)).await {
                Ok(Ok(r)) => r,
                Ok(Err(err)) => {
                    return ProviderTestResult {
                        ok: false,
                        latency_ms: started.elapsed().as_millis() as u64,
                        status_code: None,
                        models: Vec::new(),
                        error: Some(format!("connection failed: {err}")),
                    };
                }
                Err(_) => {
                    return ProviderTestResult {
                        ok: false,
                        latency_ms: started.elapsed().as_millis() as u64,
                        status_code: None,
                        models: Vec::new(),
                        error: Some("connection timed out".to_owned()),
                    };
                }
            };

        let status = resp.status().as_u16();
        let body_bytes = resp
            .into_body()
            .collect()
            .await
            .map(|c| c.to_bytes())
            .unwrap_or_default();
        let latency_ms = started.elapsed().as_millis() as u64;

        if !(200..300).contains(&status) {
            let snippet = String::from_utf8_lossy(&body_bytes)
                .chars()
                .take(240)
                .collect::<String>();
            return ProviderTestResult {
                ok: false,
                latency_ms,
                status_code: Some(status),
                models: Vec::new(),
                error: Some(format!("HTTP {status}: {snippet}")),
            };
        }

        let models = parse_models_list_response(&body_bytes);
        ProviderTestResult {
            ok: true,
            latency_ms,
            status_code: Some(status),
            models,
            error: None,
        }
    }
}

pub(super) fn parse_models_list_response(body: &[u8]) -> Vec<String> {
    let Ok(val) = serde_json::from_slice::<Value>(body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    // OpenAI / Anthropic `/v1/models`: `{ "data": [{ "id": "..." }] }`
    if let Some(arr) = val["data"].as_array() {
        for item in arr {
            if let Some(id) = item["id"].as_str().filter(|s| !s.is_empty())
                && !out.iter().any(|x| x == id)
            {
                out.push(id.to_owned());
            }
        }
    }
    // Gemini `/v1beta/models`: `{ "models": [{ "name": "models/gemini-2.5-pro" }] }`
    if let Some(arr) = val["models"].as_array() {
        for item in arr {
            if let Some(name) = item["name"].as_str() {
                let id = name.strip_prefix("models/").unwrap_or(name);
                if !id.is_empty() && !out.iter().any(|x| x == id) {
                    out.push(id.to_owned());
                }
            }
        }
    }
    out
}
