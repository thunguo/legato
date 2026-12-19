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

/// Structured failure classification for CLI harnesses and official subscriptions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionFailureKind {
    /// Subscription usage window / 5-hour quota / credit balance exhausted.
    QuotaExhausted,
    /// Temporary 429 / 529 / capacity overload.
    RateLimited,
    /// Missing / expired login or invalid API credentials.
    AuthRequired,
    /// CLI missing, unreachable endpoint, or 5xx transient outage.
    Unavailable,
    /// Task, prompt, tool, or code error — do NOT blindly failover.
    Other,
}

impl ExecutionFailureKind {
    #[must_use]
    pub const fn is_failover_eligible(self) -> bool {
        matches!(
            self,
            Self::QuotaExhausted | Self::RateLimited | Self::AuthRequired | Self::Unavailable
        )
    }
}

/// Classify a CLI stderr / error detail string into a structured `ExecutionFailureKind`.
#[must_use]
pub fn classify_cli_failure(detail: &str) -> ExecutionFailureKind {
    let lower = detail.to_ascii_lowercase();
    if lower.contains("usage limit")
        || lower.contains("quota exceeded")
        || lower.contains("insufficient_quota")
        || lower.contains("credit balance")
        || lower.contains("out of credits")
        || lower.contains("billing")
        || lower.contains("limit reached")
        || lower.contains("5-hour")
        || lower.contains("weekly limit")
        || detail.contains("额度")
        || detail.contains("余额不足")
    {
        return ExecutionFailureKind::QuotaExhausted;
    }
    if lower.contains("429")
        || lower.contains("529")
        || lower.contains("rate_limit")
        || lower.contains("rate limit")
        || lower.contains("too many requests")
        || lower.contains("overloaded")
        || lower.contains("capacity")
        || detail.contains("限流")
    {
        return ExecutionFailureKind::RateLimited;
    }
    if lower.contains("401")
        || lower.contains("403")
        || lower.contains("unauthorized")
        || lower.contains("invalid_api_key")
        || lower.contains("invalid api key")
        || lower.contains("not logged in")
        || lower.contains("login required")
        || lower.contains("please login")
        || lower.contains("authentication")
        || lower.contains("token expired")
        || lower.contains("not authenticated")
        || detail.contains("未登录")
    {
        return ExecutionFailureKind::AuthRequired;
    }
    if lower.contains("connection refused")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("502")
        || lower.contains("503")
        || lower.contains("504")
        || lower.contains("service unavailable")
        || lower.contains("not found in path")
        || lower.contains("not installed")
        || lower.contains("network error")
    {
        return ExecutionFailureKind::Unavailable;
    }
    ExecutionFailureKind::Other
}

/// Public snapshot of one execution slot's live cooldown state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotCooldownSnapshot {
    pub slot_key: String,
    pub state: HealthState,
    pub failure_kind: Option<ExecutionFailureKind>,
    pub cooldown_remaining_secs: u64,
    pub consecutive_failures: u32,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone)]
struct SlotCooldownRecord {
    state: HealthState,
    failure_kind: Option<ExecutionFailureKind>,
    cooldown_until: Option<Instant>,
    consecutive_failures: u32,
    last_error: Option<String>,
}

/// Thread-safe cooldown tracker for unified `ExecutionSlot`s (both official CLI subscriptions
/// and gateway-backed slots) driving smart auto-routing and cross-subscription failover.
#[derive(Debug, Default)]
pub struct SlotCooldownTracker {
    slots: RwLock<HashMap<String, SlotCooldownRecord>>,
}

impl SlotCooldownTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_success(&self, slot_key: &str) {
        if let Ok(mut guard) = self.slots.write() {
            guard.remove(slot_key);
        }
    }

    pub fn record_failure(
        &self,
        slot_key: &str,
        kind: ExecutionFailureKind,
        detail: impl Into<String>,
    ) {
        if !kind.is_failover_eligible() {
            return;
        }
        let now = Instant::now();
        if let Ok(mut guard) = self.slots.write() {
            let entry = guard
                .entry(slot_key.to_owned())
                .or_insert_with(|| SlotCooldownRecord {
                    state: HealthState::Healthy,
                    failure_kind: None,
                    cooldown_until: None,
                    consecutive_failures: 0,
                    last_error: None,
                });
            entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
            entry.failure_kind = Some(kind);
            entry.last_error = Some(detail.into());
            let secs = match kind {
                ExecutionFailureKind::QuotaExhausted => match entry.consecutive_failures {
                    1 => 60,
                    2 => 300,
                    _ => 900,
                },
                ExecutionFailureKind::RateLimited => match entry.consecutive_failures {
                    1 => 30,
                    2 => 120,
                    _ => 300,
                },
                ExecutionFailureKind::AuthRequired => 600,
                ExecutionFailureKind::Unavailable => match entry.consecutive_failures {
                    1 => 30,
                    _ => 120,
                },
                ExecutionFailureKind::Other => 0,
            };
            entry.state = match kind {
                ExecutionFailureKind::AuthRequired => HealthState::AuthFailed,
                _ => HealthState::CoolingDown,
            };
            if secs > 0 {
                entry.cooldown_until = Some(now + Duration::from_secs(secs));
            }
        }
    }

    /// Returns remaining cooldown seconds if this slot is currently cooling down.
    #[must_use]
    pub fn cooldown_remaining_secs(&self, slot_key: &str) -> Option<u64> {
        let now = Instant::now();
        let guard = self.slots.read().ok()?;
        let rec = guard.get(slot_key)?;
        let until = rec.cooldown_until?;
        if until > now {
            Some(until.saturating_duration_since(now).as_secs().max(1))
        } else {
            None
        }
    }

    #[must_use]
    pub fn is_cooling_down(&self, slot_key: &str) -> bool {
        self.cooldown_remaining_secs(slot_key).is_some()
    }

    #[must_use]
    pub fn snapshot_all(&self) -> Vec<SlotCooldownSnapshot> {
        let now = Instant::now();
        let Ok(guard) = self.slots.read() else {
            return Vec::new();
        };
        let mut out: Vec<SlotCooldownSnapshot> = guard
            .iter()
            .filter_map(|(key, rec)| {
                let rem = rec
                    .cooldown_until
                    .filter(|u| *u > now)
                    .map(|u| u.saturating_duration_since(now).as_secs().max(1))
                    .unwrap_or(0);
                if rem == 0 {
                    return None;
                }
                Some(SlotCooldownSnapshot {
                    slot_key: key.clone(),
                    state: rec.state,
                    failure_kind: rec.failure_kind,
                    cooldown_remaining_secs: rem,
                    consecutive_failures: rec.consecutive_failures,
                    last_error: rec.last_error.clone(),
                })
            })
            .collect();
        out.sort_by(|a, b| a.slot_key.cmp(&b.slot_key));
        out
    }

    pub fn reset(&self, slot_key: Option<&str>) {
        if let Ok(mut guard) = self.slots.write() {
            match slot_key {
                Some(k) if !k.trim().is_empty() => {
                    guard.remove(k);
                }
                _ => guard.clear(),
            }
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
    fn cli_failure_classifier_and_slot_cooldown_ladder_work() {
        assert_eq!(
            classify_cli_failure("Claude 5-hour usage limit reached, try again later"),
            ExecutionFailureKind::QuotaExhausted
        );
        assert_eq!(
            classify_cli_failure("HTTP 429 Too Many Requests: rate limit exceeded"),
            ExecutionFailureKind::RateLimited
        );
        assert_eq!(
            classify_cli_failure("Error: not logged in, please login with codex login"),
            ExecutionFailureKind::AuthRequired
        );
        assert_eq!(
            classify_cli_failure("cargo test failed: assertion left == right"),
            ExecutionFailureKind::Other
        );

        let slots = SlotCooldownTracker::new();
        slots.record_failure(
            "claude::native_official",
            ExecutionFailureKind::QuotaExhausted,
            "5-hour usage limit",
        );
        assert!(slots.is_cooling_down("claude::native_official"));
        let snaps = slots.snapshot_all();
        assert_eq!(snaps.len(), 1);
        assert_eq!(snaps[0].failure_kind, Some(ExecutionFailureKind::QuotaExhausted));

        slots.reset(Some("claude::native_official"));
        assert!(!slots.is_cooling_down("claude::native_official"));
    }
}
