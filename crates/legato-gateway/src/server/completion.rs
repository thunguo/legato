//! In-process, non-streaming requests for callers that own their retry policy.
use std::time::{Duration, Instant};

use http_body_util::{BodyExt, Limited};
use serde_json::Value;

use super::{GatewayRuntime, build_upstream_request};
use crate::codecs::{decode_response, encode_request};
use crate::config::{ProviderView, extract_host};
use crate::ir::{CanonicalRequest, CanonicalResponse};
use crate::resilience::{HealthState, UpstreamErrorKind, classify_http_error};

fn configured(
    url: &str,
    has_key: bool,
    headers: &std::collections::HashMap<String, String>,
) -> bool {
    let Ok(uri) = url.parse::<http::Uri>() else {
        return false;
    };
    let Some(host) = uri.host() else { return false };
    has_key
        || host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
        || headers.iter().any(|(name, value)| {
            !value.trim().is_empty()
                && ["authorization", "x-api-key", "api-key", "x-goog-api-key"]
                    .iter()
                    .any(|key| name.eq_ignore_ascii_case(key))
        })
}

impl ProviderView {
    #[must_use]
    pub fn is_configured(&self) -> bool {
        self.enabled
            && !self.id.trim().is_empty()
            && configured(&self.base_url, self.has_api_key, &self.extra_headers)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CompletionError {
    #[error("target unavailable")]
    Unavailable,
    #[error("upstream provider failed")]
    Provider,
    #[error("upstream model unavailable")]
    Model { retry_after: Option<Duration> },
    #[error("invalid upstream response")]
    InvalidResponse,
    #[error("invalid request")]
    InvalidInput,
}

impl GatewayRuntime {
    /// Make exactly one attempt against a configured provider and model. Never
    /// resolve aliases or fall back to another account if the target disappears.
    pub async fn complete_once(
        &self,
        provider_id: &str,
        request: &CanonicalRequest,
        max_response_bytes: usize,
    ) -> Result<CanonicalResponse, CompletionError> {
        use CompletionError as Error;

        if request.stream || request.model.is_empty() {
            return Err(Error::InvalidInput);
        }
        let (provider, key) = self
            .vault
            .get_provider(provider_id)
            .ok_or(Error::Unavailable)?;
        let host = extract_host(&provider.base_url);
        if !provider.enabled
            || !configured(&provider.base_url, key.is_some(), &provider.extra_headers)
            || !(provider.models.contains(&request.model)
                || provider.default_model.as_ref() == Some(&request.model))
            || self.resilience.snapshot(provider_id, &host).state != HealthState::Healthy
        {
            return Err(Error::Unavailable);
        }

        let payload = encode_request(provider.protocol, request);
        let req =
            build_upstream_request(&provider, key.as_deref(), &request.model, false, &payload)
                .map_err(|_| Error::Provider)?;
        let started = Instant::now();
        let response = self.client.request(req).await.map_err(|_| {
            self.resilience.record_failure(
                provider_id,
                &host,
                &UpstreamErrorKind::TransportFailure,
                "upstream transport failure".to_owned(),
            );
            Error::Provider
        })?;
        let ttfb = started.elapsed();
        let (head, body) = response.into_parts();
        let body = Limited::new(body, max_response_bytes)
            .collect()
            .await
            .map_err(|_| Error::InvalidResponse)?
            .to_bytes();
        if !head.status.is_success() {
            let retry_after = head
                .headers
                .get("retry-after")
                .and_then(|v| v.to_str().ok());
            let kind = classify_http_error(
                head.status.as_u16(),
                retry_after,
                &String::from_utf8_lossy(&body),
            );
            // Only an explicitly model-scoped limit should leave the rest of
            // the account eligible. Never put prompts or provider bodies in telemetry.
            if let UpstreamErrorKind::RateLimited { retry_after } = kind {
                let error = serde_json::from_slice::<Value>(&body).unwrap_or_default();
                if error["error"]["scope"] == "model"
                    || matches!(
                        error["error"]["code"].as_str(),
                        Some("model_rate_limit_exceeded" | "model_quota_exceeded")
                    )
                {
                    return Err(Error::Model { retry_after });
                }
            }
            self.resilience.record_failure(
                provider_id,
                &host,
                &kind,
                format!("HTTP {}", head.status.as_u16()),
            );
            return Err(match kind {
                UpstreamErrorKind::ClientError {
                    allow_next_candidate: true,
                } => Error::Model { retry_after: None },
                UpstreamErrorKind::ClientError { .. }
                    if matches!(head.status.as_u16(), 400 | 422) =>
                {
                    let error = serde_json::from_slice::<Value>(&body).unwrap_or_default();
                    match error["error"]["code"].as_str() {
                        Some("unsupported_model" | "invalid_model" | "context_length_exceeded") => {
                            Error::Model { retry_after: None }
                        }
                        _ => Error::InvalidInput,
                    }
                }
                _ => Error::Provider,
            });
        }
        self.resilience.record_success(provider_id, &host, ttfb);
        let payload = serde_json::from_slice(&body).map_err(|_| Error::InvalidResponse)?;
        decode_response(provider.protocol, &payload).map_err(|_| Error::InvalidResponse)
    }
}
