use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::Duration;

use tokio::time::Instant;

use legato_protocol::{
    AgentBinding, AutoRoutingConfig, ConcurrencyLimits, ErrorCode, ExecutionFailureKind, ExecutionSlot,
    ProviderHealthState, RpcError, SlotCooldownInfo,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum OrchestrationError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid orchestration config: {0}")]
    Invalid(String),
}

impl From<OrchestrationError> for RpcError {
    fn from(value: OrchestrationError) -> Self {
        match value {
            OrchestrationError::NotFound(msg) => RpcError::new(ErrorCode::NotFound, msg),
            OrchestrationError::Invalid(msg) => RpcError::new(ErrorCode::InvalidParams, msg),
            OrchestrationError::Io(err) => RpcError::new(ErrorCode::IoError, err.to_string()),
            OrchestrationError::Json(err) => {
                RpcError::new(ErrorCode::InternalError, err.to_string())
            }
        }
    }
}

/// Build the canonical runtime cooldown key distinguishing `(agent_id, binding_target)`.
#[must_use]
pub fn slot_cooldown_key(agent_id: &str, binding: &AgentBinding) -> String {
    match binding {
        AgentBinding::NativeOfficial => format!("{agent_id}::native_official"),
        AgentBinding::LegatoGateway { target_id, .. } => {
            format!("{agent_id}::gateway::{target_id}")
        }
    }
}

/// Canonical runtime cooldown key for an `ExecutionSlot`.
#[must_use]
pub fn execution_slot_key(slot: &ExecutionSlot) -> String {
    slot_cooldown_key(&slot.agent_id, &slot.binding)
}

#[must_use]
pub const fn is_failover_eligible(kind: ExecutionFailureKind) -> bool {
    matches!(
        kind,
        ExecutionFailureKind::QuotaExhausted
            | ExecutionFailureKind::RateLimited
            | ExecutionFailureKind::AuthRequired
            | ExecutionFailureKind::Unavailable
    )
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

#[derive(Debug, Clone)]
struct SlotCooldownRecord {
    state: ProviderHealthState,
    failure_kind: Option<ExecutionFailureKind>,
    cooldown_until: Option<Instant>,
    reset_at_ms: i64,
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
        if !is_failover_eligible(kind) {
            return;
        }
        let now = Instant::now();
        if let Ok(mut guard) = self.slots.write() {
            let entry = guard
                .entry(slot_key.to_owned())
                .or_insert_with(|| SlotCooldownRecord {
                    state: ProviderHealthState::Healthy,
                    failure_kind: None,
                    cooldown_until: None,
                    reset_at_ms: 0,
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
                ExecutionFailureKind::AuthRequired => ProviderHealthState::AuthInvalid,
                _ => ProviderHealthState::CoolingDown,
            };
            if secs > 0 {
                entry.cooldown_until = Some(now + Duration::from_secs(secs));
                entry.reset_at_ms = chrono::Utc::now().timestamp_millis() + (secs as i64) * 1000;
            }
        }
    }

    #[must_use]
    pub fn cooldown_reset_at_ms(&self, slot_key: &str) -> Option<i64> {
        let slots = self.slots.read().ok()?;
        let rec = slots.get(slot_key)?;
        (rec.cooldown_until? > Instant::now()).then_some(rec.reset_at_ms)
    }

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
    pub fn snapshot_all(&self) -> Vec<SlotCooldownInfo> {
        let now = Instant::now();
        let Ok(guard) = self.slots.read() else {
            return Vec::new();
        };
        let mut out: Vec<SlotCooldownInfo> = guard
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
                Some(SlotCooldownInfo {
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedOrchestration {
    #[serde(default)]
    agent_bindings: HashMap<String, AgentBinding>,
    #[serde(default)]
    auto_routing: AutoRoutingConfig,
    #[serde(default)]
    concurrency_limits: Option<ConcurrencyLimits>,
}

/// Daemon-owned orchestration state rooted at `<home_dir>/orchestration.json`:
/// per-agent bindings, auto-routing rules/failover chain, slot cooldowns, and manual CLI config sync.
#[derive(Debug)]
pub struct OrchestrationStore {
    home_dir: PathBuf,
    config_path: PathBuf,
    data: RwLock<PersistedOrchestration>,
    pub slot_cooldowns: SlotCooldownTracker,
}

impl OrchestrationStore {
    pub fn open(home_dir: impl Into<PathBuf>) -> Result<Self, OrchestrationError> {
        let home_dir = home_dir.into();
        fs::create_dir_all(&home_dir)?;
        let config_path = home_dir.join("orchestration.json");
        let data = if config_path.is_file() {
            let raw = fs::read_to_string(&config_path)?;
            serde_json::from_str(&raw)?
        } else {
            PersistedOrchestration::default()
        };
        Ok(Self {
            home_dir,
            config_path,
            data: RwLock::new(data),
            slot_cooldowns: SlotCooldownTracker::new(),
        })
    }

    #[must_use]
    pub fn agent_bindings(&self) -> HashMap<String, AgentBinding> {
        self.data
            .read()
            .map(|d| d.agent_bindings.clone())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn binding_for_agent(&self, agent_id: &str) -> AgentBinding {
        self.data
            .read()
            .ok()
            .and_then(|d| d.agent_bindings.get(agent_id).cloned())
            .unwrap_or(AgentBinding::NativeOfficial)
    }

    pub fn set_agent_binding(
        &self,
        agent_id: &str,
        binding: AgentBinding,
    ) -> Result<(), OrchestrationError> {
        let mut guard = self
            .data
            .write()
            .map_err(|_| OrchestrationError::Invalid("orchestration lock poisoned".to_owned()))?;
        match &binding {
            AgentBinding::NativeOfficial => {
                guard.agent_bindings.remove(agent_id);
            }
            AgentBinding::LegatoGateway { .. } => {
                guard.agent_bindings.insert(agent_id.to_owned(), binding);
            }
        }
        save_atomic(&self.config_path, &guard)
    }

    #[must_use]
    pub fn get_auto_routing(&self) -> AutoRoutingConfig {
        self.data
            .read()
            .map(|d| d.auto_routing.clone())
            .unwrap_or_default()
    }

    pub fn concurrency_limits(&self) -> Option<ConcurrencyLimits> {
        self.data.read().ok()?.concurrency_limits
    }

    pub fn set_concurrency_limits(&self, limits: ConcurrencyLimits) -> Result<(), OrchestrationError> {
        if limits.workspace_limit == 0 || limits.workspace_limit > limits.global_limit {
            return Err(OrchestrationError::Invalid(
                "expected 1 <= workspace_limit <= global_limit".to_owned(),
            ));
        }
        let mut guard = self
            .data
            .write()
            .map_err(|_| OrchestrationError::Invalid("orchestration lock poisoned".to_owned()))?;
        let mut updated = guard.clone();
        updated.concurrency_limits = Some(limits);
        save_atomic(&self.config_path, &updated)?;
        *guard = updated;
        Ok(())
    }

    pub fn set_auto_routing(
        &self,
        mut config: AutoRoutingConfig,
    ) -> Result<AutoRoutingConfig, OrchestrationError> {
        for (idx, rule) in config.rules.iter_mut().enumerate() {
            if rule.id.trim().is_empty() {
                rule.id = format!("rule_{}_{}", chrono::Utc::now().timestamp_millis(), idx);
            }
            if rule.target.id.trim().is_empty() {
                rule.target.id = format!("slot_rule_{idx}");
            }
        }
        for (idx, slot) in config.failover_chain.iter_mut().enumerate() {
            if slot.id.trim().is_empty() {
                slot.id = format!("slot_{}_{}", chrono::Utc::now().timestamp_millis(), idx);
            }
        }
        if let Some(def) = config.default_slot.as_mut()
            && def.id.trim().is_empty()
        {
            def.id = "slot_default".to_owned();
        }
        let mut guard = self
            .data
            .write()
            .map_err(|_| OrchestrationError::Invalid("orchestration lock poisoned".to_owned()))?;
        guard.auto_routing = config.clone();
        save_atomic(&self.config_path, &guard)?;
        Ok(config)
    }

    /// Prune dangling bindings, routing rules, and failover slots referencing a deleted provider or routing group.
    pub fn prune_target(&self, removed_target: &str) -> Result<(), OrchestrationError> {
        let mut guard = self
            .data
            .write()
            .map_err(|_| OrchestrationError::Invalid("orchestration lock poisoned".to_owned()))?;
        guard.agent_bindings.retain(|_, b| match b {
            AgentBinding::NativeOfficial => true,
            AgentBinding::LegatoGateway { target_id, .. } => target_id != removed_target,
        });
        prune_auto_routing_target(&mut guard.auto_routing, removed_target);
        save_atomic(&self.config_path, &guard)
    }

    #[must_use]
    pub fn home_dir(&self) -> &Path {
        &self.home_dir
    }
}

fn prune_auto_routing_target(cfg: &mut AutoRoutingConfig, removed_target: &str) {
    let matches_removed = |binding: &AgentBinding| match binding {
        AgentBinding::NativeOfficial => false,
        AgentBinding::LegatoGateway { target_id, .. } => target_id == removed_target,
    };
    if let Some(def) = &cfg.default_slot
        && matches_removed(&def.binding)
    {
        cfg.default_slot = None;
    }
    cfg.failover_chain
        .retain(|slot| !matches_removed(&slot.binding));
    cfg.rules.retain(|r| !matches_removed(&r.target.binding));
}

fn save_atomic(path: &Path, data: &PersistedOrchestration) -> Result<(), OrchestrationError> {
    if path.is_file() {
        let bak = path.with_extension("json.bak");
        let _ = fs::copy(path, bak);
    }
    let json = serde_json::to_string_pretty(data)?;
    write_text_atomic(path, &json, true)
}

pub(crate) fn write_text_atomic(
    path: &Path,
    content: &str,
    owner_only: bool,
) -> Result<(), OrchestrationError> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, content)?;
    if owner_only {
        set_owner_only_perms(&tmp);
    }
    fs::rename(&tmp, path)?;
    if owner_only {
        set_owner_only_perms(path);
    }
    Ok(())
}

#[cfg(unix)]
fn set_owner_only_perms(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn set_owner_only_perms(_path: &Path) {}

#[cfg(test)]
mod tests {
    use legato_protocol::{AutoRouteRule, FailoverPolicyMode};
    use tempfile::tempdir;

    use super::*;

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
        assert_eq!(
            snaps[0].failure_kind,
            Some(ExecutionFailureKind::QuotaExhausted)
        );

        slots.reset(Some("claude::native_official"));
        assert!(!slots.is_cooling_down("claude::native_official"));
    }

    #[test]
    fn orchestration_store_persists_bindings_auto_routing_and_prunes_deleted_target()
    -> Result<(), OrchestrationError> {
        let dir = tempdir()?;
        let store = OrchestrationStore::open(dir.path())?;
        store.set_agent_binding(
            "claude",
            AgentBinding::LegatoGateway {
                target_id: "kimi_plan".to_owned(),
                default_model: Some("kimi-for-coding".to_owned()),
            },
        )?;
        let saved = store.set_auto_routing(AutoRoutingConfig {
            default_slot: Some(ExecutionSlot {
                id: "s1".to_owned(),
                label: Some("Claude Official".to_owned()),
                agent_id: "claude".to_owned(),
                binding: AgentBinding::NativeOfficial,
                model: None,
                enabled: true,
                native_permission: None,
                smart_risk_assist: None,
            }),
            rules: vec![AutoRouteRule {
                id: "r1".to_owned(),
                name: "Coding".to_owned(),
                keywords: vec!["refactor".to_owned()],
                access_filter: Some("write".to_owned()),
                target: ExecutionSlot {
                    id: "s_kimi".to_owned(),
                    label: None,
                    agent_id: "claude".to_owned(),
                    binding: AgentBinding::LegatoGateway {
                        target_id: "kimi_plan".to_owned(),
                        default_model: Some("kimi-for-coding".to_owned()),
                    },
                    model: Some("kimi-for-coding".to_owned()),
                    enabled: true,
                    native_permission: None,
                    smart_risk_assist: None,
                },
                enabled: true,
            }],
            failover_chain: vec![
                ExecutionSlot {
                    id: "f1".to_owned(),
                    label: None,
                    agent_id: "codex".to_owned(),
                    binding: AgentBinding::NativeOfficial,
                    model: None,
                    enabled: true,
                    native_permission: None,
                    smart_risk_assist: None,
                },
                ExecutionSlot {
                    id: "f2".to_owned(),
                    label: None,
                    agent_id: "claude".to_owned(),
                    binding: AgentBinding::LegatoGateway {
                        target_id: "kimi_plan".to_owned(),
                        default_model: Some("kimi-for-coding".to_owned()),
                    },
                    model: None,
                    enabled: true,
                    native_permission: None,
                    smart_risk_assist: None,
                },
            ],
            failover_policy: FailoverPolicyMode::SmartTiered,
        })?;
        assert_eq!(saved.failover_chain.len(), 2);

        store.prune_target("kimi_plan")?;
        let reopened = OrchestrationStore::open(dir.path())?;
        assert_eq!(
            reopened.binding_for_agent("claude"),
            AgentBinding::NativeOfficial
        );
        let after = reopened.get_auto_routing();
        assert_eq!(after.rules.len(), 0);
        assert_eq!(after.failover_chain.len(), 1);
        assert_eq!(after.failover_chain[0].agent_id, "codex");
        Ok(())
    }
}
