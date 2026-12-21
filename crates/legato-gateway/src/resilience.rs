use std::collections::HashMap;
use std::sync::RwLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Error classification driving Magpie-grade retry, cooldown, and failover decisions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpstreamErrorKind {
    /// HTTP 401 / 403 — invalid key or revoked token; cool down long and fail over.
    AuthFailed,
    /// HTTP 429 / 529 — rate limited or overloaded; respect Retry-After + backoff ladder.
    RateLimited { retry_after: Option<Duration> },
    /// HTTP 500/502/503/504 — transient server error; fail over immediately.
    ServerError,
    /// Connection refused, DNS failure, TLS error, reset, or timeout; feeds host circuit breaker.
    TransportFailure,
    /// HTTP 400/404/422 — client/payload issue; do not blindly burn backups unless failover allowed.
    ClientError { allow_next_candidate: bool },
}

impl UpstreamErrorKind {
    #[must_use]
    pub const fn should_failover(&self) -> bool {
        match self {
            Self::AuthFailed
            | Self::RateLimited { .. }
            | Self::ServerError
            | Self::TransportFailure => true,
            Self::ClientError {
                allow_next_candidate,
            } => *allow_next_candidate,
        }
    }
}

/// Classify an upstream HTTP status + optional `Retry-After` header + body snippet.
#[must_use]
pub fn classify_http_error(
    status: u16,
    retry_after_header: Option<&str>,
    body_snippet: &str,
) -> UpstreamErrorKind {
    let lower = body_snippet.to_ascii_lowercase();
    if status == 401 || status == 403 {
        return UpstreamErrorKind::AuthFailed;
    }
    if status == 429 || status == 529 {
        let retry_after = retry_after_header
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(|secs| Duration::from_secs(secs.clamp(5, 180)));
        return UpstreamErrorKind::RateLimited { retry_after };
    }
    if status >= 500 {
        return UpstreamErrorKind::ServerError;
    }
    if status == 404
        || lower.contains("model_not_found")
        || lower.contains("not found")
        || lower.contains("insufficient_quota")
        || lower.contains("quota")
        || lower.contains("overloaded")
    {
        if lower.contains("insufficient_quota") || lower.contains("quota") {
            return UpstreamErrorKind::RateLimited {
                retry_after: Some(Duration::from_secs(120)),
            };
        }
        return UpstreamErrorKind::ClientError {
            allow_next_candidate: true,
        };
    }
    UpstreamErrorKind::ClientError {
        allow_next_candidate: false,
    }
}

/// Routing policy across multiple members of a routing group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutingStrategy {
    /// Try members strictly in configured order; fail over on error/cooldown.
    #[default]
    PriorityOrder,
    /// Rotate across healthy members evenly.
    RoundRobin,
    /// Prefer the healthy member with lowest EWMA TTFB.
    LeastLatency,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthState {
    Healthy,
    CoolingDown,
    CircuitOpen,
    AuthFailed,
}

/// Public snapshot of a single provider's live gateway telemetry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderHealthSnapshot {
    pub provider_id: String,
    pub state: HealthState,
    pub cooldown_remaining_secs: u64,
    pub ewma_ttfb_ms: Option<u64>,
    pub requests_ok: u64,
    pub requests_err: u64,
    pub consecutive_failures: u32,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone)]
struct CandidateRecord {
    state: HealthState,
    cooldown_until: Option<Instant>,
    consecutive_failures: u32,
    ewma_ttfb_ms: Option<f64>,
    requests_ok: u64,
    requests_err: u64,
    last_error: Option<String>,
}

impl Default for CandidateRecord {
    fn default() -> Self {
        Self {
            state: HealthState::Healthy,
            cooldown_until: None,
            consecutive_failures: 0,
            ewma_ttfb_ms: None,
            requests_ok: 0,
            requests_err: 0,
            last_error: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct HostCircuitRecord {
    recent_transport_failures: Vec<Instant>,
    open_until: Option<Instant>,
}

/// Thread-safe health tracker implementing per-candidate backoff ladders,
/// host-scoped circuit breaking, and EWMA latency estimation.
#[derive(Debug, Default)]
pub struct ResilienceTracker {
    candidates: RwLock<HashMap<String, CandidateRecord>>,
    hosts: RwLock<HashMap<String, HostCircuitRecord>>,
    rr_cursor: AtomicUsize,
}

impl ResilienceTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a successful upstream response (clears cooldown & updates EWMA TTFB).
    pub fn record_success(&self, provider_id: &str, host: &str, ttfb: Duration) {
        let ms = ttfb.as_secs_f64() * 1000.0;
        if let Ok(mut guard) = self.candidates.write() {
            let entry = guard.entry(provider_id.to_owned()).or_default();
            entry.state = HealthState::Healthy;
            entry.cooldown_until = None;
            entry.consecutive_failures = 0;
            entry.requests_ok = entry.requests_ok.saturating_add(1);
            entry.last_error = None;
            entry.ewma_ttfb_ms = Some(match entry.ewma_ttfb_ms {
                Some(prev) => prev * 0.7 + ms * 0.3,
                None => ms,
            });
        }
        if let Ok(mut guard) = self.hosts.write()
            && let Some(h) = guard.get_mut(host)
        {
            h.recent_transport_failures.clear();
            h.open_until = None;
        }
    }

    /// Record an upstream failure, applying Magpie-aligned cooldown ladders
    /// and host-scoped circuit breaking on unreachable hosts.
    pub fn record_failure(
        &self,
        provider_id: &str,
        host: &str,
        kind: &UpstreamErrorKind,
        detail: String,
    ) {
        let now = Instant::now();
        if let Ok(mut guard) = self.candidates.write() {
            let entry = guard.entry(provider_id.to_owned()).or_default();
            entry.requests_err = entry.requests_err.saturating_add(1);
            entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
            entry.last_error = Some(detail);

            match kind {
                UpstreamErrorKind::AuthFailed => {
                    entry.state = HealthState::AuthFailed;
                    entry.cooldown_until = Some(now + Duration::from_secs(300));
                }
                UpstreamErrorKind::RateLimited { retry_after } => {
                    entry.state = HealthState::CoolingDown;
                    let ladder_secs = match entry.consecutive_failures {
                        1 => 15,
                        2 => 30,
                        3 => 60,
                        _ => 120,
                    };
                    let dur = retry_after.unwrap_or_else(|| Duration::from_secs(ladder_secs));
                    entry.cooldown_until = Some(now + dur);
                }
                UpstreamErrorKind::ServerError => {
                    entry.state = HealthState::CoolingDown;
                    let ladder_secs = match entry.consecutive_failures {
                        1 => 8,
                        2 => 20,
                        _ => 45,
                    };
                    entry.cooldown_until = Some(now + Duration::from_secs(ladder_secs));
                }
                UpstreamErrorKind::TransportFailure => {
                    entry.state = HealthState::CoolingDown;
                    entry.cooldown_until = Some(now + Duration::from_secs(15));
                }
                UpstreamErrorKind::ClientError { .. } => {
                    // Do not put healthy provider into cooldown on bad client prompt.
                    if entry.cooldown_until.is_none() {
                        entry.state = HealthState::Healthy;
                    }
                }
            }
        }

        if matches!(kind, UpstreamErrorKind::TransportFailure)
            && !host.is_empty()
            && let Ok(mut guard) = self.hosts.write()
        {
            let h = guard.entry(host.to_owned()).or_default();
            let window_start = now.checked_sub(Duration::from_secs(30)).unwrap_or(now);
            h.recent_transport_failures.retain(|t| *t >= window_start);
            h.recent_transport_failures.push(now);
            if h.recent_transport_failures.len() >= 3 {
                h.open_until = Some(now + Duration::from_secs(30));
            }
        }
    }

    /// Returns true if the host-scoped circuit breaker is currently open.
    #[must_use]
    pub fn is_host_circuit_open(&self, host: &str) -> bool {
        let now = Instant::now();
        self.hosts
            .read()
            .ok()
            .and_then(|g| g.get(host).and_then(|h| h.open_until))
            .is_some_and(|until| until > now)
    }

    /// Manually clear cooldown/circuit state (e.g. after user fixes an API key or clicks re-test).
    pub fn reset_provider(&self, provider_id: &str, host: Option<&str>) {
        if let Ok(mut guard) = self.candidates.write() {
            guard.remove(provider_id);
        }
        if let Some(h) = host
            && let Ok(mut guard) = self.hosts.write()
        {
            guard.remove(h);
        }
    }

    /// Produce an ordered attempt list of candidate indices according to `strategy`,
    /// prioritizing healthy candidates (with closed host circuits) before cooling ones.
    #[must_use]
    pub fn order_candidates(
        &self,
        candidates: &[(String, String)],
        strategy: RoutingStrategy,
    ) -> Vec<usize> {
        let now = Instant::now();
        let mut healthy = Vec::new();
        let mut cooling = Vec::new();

        let cand_guard = self.candidates.read().ok();
        let host_guard = self.hosts.read().ok();

        for (idx, (pid, host)) in candidates.iter().enumerate() {
            let host_open = host_guard
                .as_ref()
                .and_then(|g| g.get(host))
                .and_then(|h| h.open_until)
                .is_some_and(|u| u > now);
            let rec = cand_guard.as_ref().and_then(|g| g.get(pid));
            let cool_until = rec.and_then(|r| r.cooldown_until).filter(|u| *u > now);

            if host_open || cool_until.is_some() {
                let earliest = match (
                    host_guard
                        .as_ref()
                        .and_then(|g| g.get(host))
                        .and_then(|h| h.open_until),
                    cool_until,
                ) {
                    (Some(a), Some(b)) => a.max(b),
                    (Some(a), None) => a,
                    (None, Some(b)) => b,
                    (None, None) => now,
                };
                cooling.push((idx, earliest));
            } else {
                let ttfb = rec.and_then(|r| r.ewma_ttfb_ms).unwrap_or(500.0);
                healthy.push((idx, ttfb));
            }
        }

        match strategy {
            RoutingStrategy::PriorityOrder => {}
            RoutingStrategy::RoundRobin => {
                if !healthy.is_empty() {
                    let shift = self.rr_cursor.fetch_add(1, Ordering::Relaxed) % healthy.len();
                    healthy.rotate_left(shift);
                }
            }
            RoutingStrategy::LeastLatency => {
                healthy.sort_by(|a, b| a.1.total_cmp(&b.1));
            }
        }

        cooling.sort_by_key(|(_, until)| *until);
        healthy
            .into_iter()
            .map(|(i, _)| i)
            .chain(cooling.into_iter().map(|(i, _)| i))
            .collect()
    }

    /// Strict fail-fast candidate ordering for live request dispatch:
    /// excludes candidates with an actively open host circuit (`CircuitOpen`) or an active
    /// `AuthFailed` cooldown so dead hosts and revoked API keys fail immediately instead of
    /// hanging for up to `UPSTREAM_FIRST_BYTE_TIMEOUT`.
    #[must_use]
    pub fn order_eligible_candidates(
        &self,
        candidates: &[(String, String)],
        strategy: RoutingStrategy,
    ) -> Vec<usize> {
        let now = Instant::now();
        let mut healthy = Vec::new();
        let mut soft_cooling = Vec::new();

        let cand_guard = self.candidates.read().ok();
        let host_guard = self.hosts.read().ok();

        for (idx, (pid, host)) in candidates.iter().enumerate() {
            let host_open = host_guard
                .as_ref()
                .and_then(|g| g.get(host))
                .and_then(|h| h.open_until)
                .is_some_and(|u| u > now);
            if host_open {
                continue;
            }
            let rec = cand_guard.as_ref().and_then(|g| g.get(pid));
            let cool_until = rec.and_then(|r| r.cooldown_until).filter(|u| *u > now);
            if let Some(until) = cool_until {
                if rec.is_some_and(|r| r.state == HealthState::AuthFailed) {
                    continue;
                }
                soft_cooling.push((idx, until));
            } else {
                let ttfb = rec.and_then(|r| r.ewma_ttfb_ms).unwrap_or(500.0);
                healthy.push((idx, ttfb));
            }
        }

        match strategy {
            RoutingStrategy::PriorityOrder => {}
            RoutingStrategy::RoundRobin => {
                if !healthy.is_empty() {
                    let shift = self.rr_cursor.fetch_add(1, Ordering::Relaxed) % healthy.len();
                    healthy.rotate_left(shift);
                }
            }
            RoutingStrategy::LeastLatency => {
                healthy.sort_by(|a, b| a.1.total_cmp(&b.1));
            }
        }

        soft_cooling.sort_by_key(|(_, until)| *until);
        healthy
            .into_iter()
            .map(|(i, _)| i)
            .chain(soft_cooling.into_iter().map(|(i, _)| i))
            .collect()
    }

    #[must_use]
    pub fn snapshot(&self, provider_id: &str, host: &str) -> ProviderHealthSnapshot {
        let now = Instant::now();
        let host_open_until = self
            .hosts
            .read()
            .ok()
            .and_then(|g| g.get(host).and_then(|h| h.open_until))
            .filter(|u| *u > now);

        let rec = self
            .candidates
            .read()
            .ok()
            .and_then(|g| g.get(provider_id).cloned())
            .unwrap_or_default();

        let cand_cool_until = rec.cooldown_until.filter(|u| *u > now);
        let (state, remaining) = if let Some(u) = host_open_until {
            (
                HealthState::CircuitOpen,
                u.saturating_duration_since(now).as_secs(),
            )
        } else if let Some(u) = cand_cool_until {
            (rec.state, u.saturating_duration_since(now).as_secs())
        } else {
            (HealthState::Healthy, 0)
        };

        ProviderHealthSnapshot {
            provider_id: provider_id.to_owned(),
            state,
            cooldown_remaining_secs: remaining,
            ewma_ttfb_ms: rec.ewma_ttfb_ms.map(|v| v.round() as u64),
            requests_ok: rec.requests_ok,
            requests_err: rec.requests_err,
            consecutive_failures: rec.consecutive_failures,
            last_error: rec.last_error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_circuit_breaker_opens_after_three_transport_failures_and_demotes_all_keys_on_host() {
        let tracker = ResilienceTracker::new();
        for _ in 0..3 {
            tracker.record_failure(
                "key-a",
                "dead.example.com",
                &UpstreamErrorKind::TransportFailure,
                "connection refused".to_owned(),
            );
        }
        assert!(tracker.is_host_circuit_open("dead.example.com"));
        let order = tracker.order_candidates(
            &[
                ("key-b".to_owned(), "dead.example.com".to_owned()),
                ("backup".to_owned(), "healthy.example.com".to_owned()),
            ],
            RoutingStrategy::PriorityOrder,
        );
        // key-b shares the dead host so healthy backup is selected first!
        assert_eq!(order, vec![1, 0]);
    }

    #[test]
    fn rate_limit_cools_primary_and_promotes_backup_until_reset() {
        let tracker = ResilienceTracker::new();
        let kind = classify_http_error(429, Some("30"), "rate limit exceeded");
        assert!(matches!(kind, UpstreamErrorKind::RateLimited { .. }));
        tracker.record_failure("p1", "a.test", &kind, "429".to_owned());

        let order = tracker.order_candidates(
            &[
                ("p1".to_owned(), "a.test".to_owned()),
                ("p2".to_owned(), "b.test".to_owned()),
            ],
            RoutingStrategy::PriorityOrder,
        );
        assert_eq!(order, vec![1, 0]);
        assert_eq!(
            tracker.snapshot("p1", "a.test").state,
            HealthState::CoolingDown
        );

        tracker.reset_provider("p1", Some("a.test"));
        assert_eq!(tracker.snapshot("p1", "a.test").state, HealthState::Healthy);
    }

    #[test]
    fn eligible_candidates_fail_fast_on_auth_failed_and_open_circuit() {
        let tracker = ResilienceTracker::new();
        tracker.record_failure(
            "bad-key",
            "api.example.com",
            &UpstreamErrorKind::AuthFailed,
            "401".to_owned(),
        );
        for _ in 0..3 {
            tracker.record_failure(
                "dead-p",
                "dead.example.com",
                &UpstreamErrorKind::TransportFailure,
                "refused".to_owned(),
            );
        }
        let cands = vec![
            ("bad-key".to_owned(), "api.example.com".to_owned()),
            ("dead-p2".to_owned(), "dead.example.com".to_owned()),
            ("good-p".to_owned(), "good.example.com".to_owned()),
        ];
        assert_eq!(
            tracker.order_eligible_candidates(&cands, RoutingStrategy::PriorityOrder),
            vec![2]
        );
        assert!(
            tracker
                .order_eligible_candidates(&cands[..2], RoutingStrategy::PriorityOrder)
                .is_empty()
        );
    }
}
