use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use legato_protocol::{PushEvent, RateLimitHold, ResourceGuardSnapshot};
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};

use crate::infra::EventPublisher;

/// Two-level concurrency semaphore (`global_limit` + per-workspace `workspace_limit`),
/// live process-tree RSS telemetry, macOS sleep-guard indicator, and account-level `resetAt`
/// rate-limit holds.
#[derive(Debug)]
pub struct ResourceGuardState {
    global_limit: u32,
    workspace_limit: u32,
    rss_limit_mb: u64,
    global_sem: Arc<Semaphore>,
    workspace_sems: Mutex<HashMap<String, Arc<Semaphore>>>,
    current_rss_mb: AtomicU64,
    caffeinate_active: AtomicBool,
    rss_paused_runs: Mutex<Vec<String>>,
    rate_limit_holds: Mutex<HashMap<String, RateLimitHold>>,
}

/// Active concurrency permits held for the duration of one run.
#[derive(Debug)]
pub struct RunConcurrencyPermits {
    _global: OwnedSemaphorePermit,
    _workspace: OwnedSemaphorePermit,
}

impl Default for ResourceGuardState {
    fn default() -> Self {
        Self::new()
    }
}

impl ResourceGuardState {
    #[must_use]
    pub fn new() -> Self {
        let global_limit = std::env::var("LEGATO_MAX_GLOBAL_PARALLEL")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or(6);
        let workspace_limit = std::env::var("LEGATO_MAX_WORKSPACE_PARALLEL")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or(3)
            .min(global_limit);
        let rss_limit_mb = std::env::var("LEGATO_MAX_CHILD_RSS_MB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&mb| mb >= 512)
            .unwrap_or(8192);

        Self {
            global_limit,
            workspace_limit,
            rss_limit_mb,
            global_sem: Arc::new(Semaphore::new(global_limit as usize)),
            workspace_sems: Mutex::new(HashMap::new()),
            current_rss_mb: AtomicU64::new(0),
            caffeinate_active: AtomicBool::new(false),
            rss_paused_runs: Mutex::new(Vec::new()),
            rate_limit_holds: Mutex::new(HashMap::new()),
        }
    }

    /// Acquire both per-workspace and global concurrency permits before spawning a Harness turn.
    pub async fn acquire_permits(&self, workspace_id: &str) -> Option<RunConcurrencyPermits> {
        let ws_sem = {
            let mut map = self.workspace_sems.lock().await;
            Arc::clone(
                map.entry(workspace_id.to_owned())
                    .or_insert_with(|| Arc::new(Semaphore::new(self.workspace_limit as usize))),
            )
        };
        let ws_permit = ws_sem.acquire_owned().await.ok()?;
        let global_permit = Arc::clone(&self.global_sem).acquire_owned().await.ok()?;
        Some(RunConcurrencyPermits {
            _global: global_permit,
            _workspace: ws_permit,
        })
    }

    pub fn update_rss_mb(&self, rss_mb: u64) -> u64 {
        self.current_rss_mb.swap(rss_mb, Ordering::Relaxed)
    }

    pub fn set_caffeinate_active(&self, active: bool) {
        self.caffeinate_active.store(active, Ordering::Relaxed);
    }

    pub async fn record_rss_paused_run(&self, run_id: String) {
        let mut guard = self.rss_paused_runs.lock().await;
        if !guard.iter().any(|r| r == &run_id) {
            guard.push(run_id);
        }
    }

    pub async fn clear_rss_paused_run(&self, run_id: &str) {
        self.rss_paused_runs.lock().await.retain(|r| r != run_id);
    }

    /// Register or extend an account-scoped rate-limit hold with a concrete `reset_at_ms`.
    pub async fn register_rate_limit_hold(
        &self,
        hold: RateLimitHold,
        publisher: &EventPublisher,
    ) {
        self.rate_limit_holds
            .lock()
            .await
            .insert(hold.slot_key.clone(), hold.clone());
        publisher.emit(PushEvent::RateLimitHoldUpdated(hold));
    }

    /// Release any account-level rate-limit holds whose `reset_at_ms` has passed.
    pub async fn release_expired_holds(&self, now_ms: i64, publisher: &EventPublisher) -> Vec<RateLimitHold> {
        let mut expired = Vec::new();
        {
            let mut guard = self.rate_limit_holds.lock().await;
            let keys: Vec<String> = guard
                .iter()
                .filter(|(_, h)| h.reset_at_ms <= now_ms)
                .map(|(k, _)| k.clone())
                .collect();
            for k in keys {
                if let Some(mut h) = guard.remove(&k) {
                    h.held_run_ids.clear();
                    h.reason = "Rate-limit hold expired; slot resumed.".to_owned();
                    expired.push(h);
                }
            }
        }
        for h in &expired {
            publisher.emit(PushEvent::RateLimitHoldUpdated(h.clone()));
        }
        expired
    }

    pub async fn active_holds(&self) -> Vec<RateLimitHold> {
        self.rate_limit_holds
            .lock()
            .await
            .values()
            .cloned()
            .collect()
    }

    pub async fn snapshot(&self, active_runs: usize) -> ResourceGuardSnapshot {
        let rss_paused_runs = self.rss_paused_runs.lock().await.clone();
        let active_holds = self.active_holds().await;
        ResourceGuardSnapshot {
            global_running: u32::try_from(active_runs).unwrap_or(u32::MAX),
            global_limit: self.global_limit,
            workspace_limit: self.workspace_limit,
            process_tree_rss_mb: self.current_rss_mb.load(Ordering::Relaxed),
            rss_limit_mb: self.rss_limit_mb,
            rss_paused_runs,
            caffeinate_active: self.caffeinate_active.load(Ordering::Relaxed),
            active_holds,
        }
    }
}
