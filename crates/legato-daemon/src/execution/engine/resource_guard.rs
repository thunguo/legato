use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use legato_db::{CasOutcome, Store};
use legato_protocol::{
    ConcurrencyLimits, PushEvent, RateLimitHold, ResourceGuardSnapshot, Run, RunWaitingReason,
};
use tokio::sync::{Mutex, Notify, OwnedSemaphorePermit, Semaphore, oneshot};

use crate::infra::orchestration_store::SlotCooldownTracker;
use crate::infra::{EventPublisher, OrchestrationError, OrchestrationStore};

/// Resize the original semaphore in place. Outstanding permits are never revoked. When a
/// reduction exceeds the free permits, the next admission retires the remaining excess.
#[derive(Debug)]
struct Pool {
    sem: Arc<Semaphore>,
    capacity: usize,
}

impl Pool {
    fn new(limit: u32) -> Self {
        Self {
            sem: Arc::new(Semaphore::new(limit as usize)),
            capacity: limit as usize,
        }
    }

    fn resize(&mut self, limit: u32) {
        let target = limit as usize;
        if target > self.capacity {
            self.sem.add_permits(target - self.capacity);
            self.capacity = target;
        } else if target < self.capacity {
            self.capacity -= self.sem.forget_permits(self.capacity - target);
        }
    }

    fn running(&self) -> usize {
        self.capacity - self.sem.available_permits()
    }

    fn acquire(&mut self, limit: u32) -> Option<OwnedSemaphorePermit> {
        self.resize(limit);
        if self.capacity > limit as usize {
            return None;
        }
        Arc::clone(&self.sem).try_acquire_owned().ok()
    }
}

#[derive(Debug)]
struct Waiter {
    run_id: String,
    thread_id: String,
    epoch: i64,
    workspace: String,
    slots: Vec<String>,
    reason: Option<RunWaitingReason>,
    ready: oneshot::Sender<RunConcurrencyPermits>,
}

#[derive(Debug)]
struct Admission {
    limits: ConcurrencyLimits,
    global: Pool,
    workspaces: HashMap<String, Pool>,
    queue: VecDeque<Waiter>,
    holds: HashMap<String, RateLimitHold>,
}

impl Admission {
    fn remove_from_holds(&mut self, run_id: &str, publisher: &EventPublisher) {
        for hold in self.holds.values_mut() {
            let before = hold.held_run_ids.len();
            hold.held_run_ids.retain(|id| id != run_id);
            if hold.held_run_ids.len() != before {
                publisher.emit(PushEvent::RateLimitHoldUpdated(hold.clone()));
            }
        }
    }

    fn blocked_limit(&self, workspace: &str) -> Option<u32> {
        if self.global.running() >= self.limits.global_limit as usize {
            Some(self.limits.global_limit)
        } else if self
            .workspaces
            .get(workspace)
            .is_some_and(|pool| pool.running() >= self.limits.workspace_limit as usize)
        {
            Some(self.limits.workspace_limit)
        } else {
            None
        }
    }

    fn acquire(
        &mut self,
        workspace: &str,
        wake: &Arc<Notify>,
        epoch: i64,
    ) -> Option<RunConcurrencyPermits> {
        let global = self.global.acquire(self.limits.global_limit)?;
        let limit = self.limits.workspace_limit;
        let local = self
            .workspaces
            .entry(workspace.to_owned())
            .or_insert_with(|| Pool::new(limit))
            .acquire(limit)?;
        Some(RunConcurrencyPermits {
            epoch,
            permits: Some((global, local)),
            wake: Arc::clone(wake),
        })
    }

    fn cooldown(
        &self,
        waiter: &Waiter,
        slots: Option<&SlotCooldownTracker>,
    ) -> Option<RunWaitingReason> {
        let holds = self
            .holds
            .values()
            .filter(|hold| {
                hold.held_run_ids.contains(&waiter.run_id)
                    || waiter.slots.iter().any(|key| {
                        key == &hold.slot_key
                            || (hold.account_scoped
                                && hold.provider_id.as_deref().is_some_and(|id| {
                                    key.split_once("::gateway::")
                                        .is_some_and(|(_, target)| target == id)
                                }))
                    })
            })
            .map(|h| (&h.slot_key, h.reset_at_ms));
        let cooling = waiter
            .slots
            .iter()
            .filter_map(|key| Some((key, slots?.cooldown_reset_at_ms(key)?)));
        holds
            .chain(cooling)
            .max_by_key(|(key, until)| (*until, *key))
            .map(|(key, reset_at_ms)| RunWaitingReason::WaitingCooldown {
                slot_key: key.clone(),
                reset_at_ms,
            })
    }
}

/// Two-level concurrency semaphore (`global_limit` + per-workspace `workspace_limit`),
/// live process-tree RSS telemetry, macOS sleep-guard indicator, and account-level `resetAt`
/// rate-limit holds.
#[derive(Debug)]
pub struct ResourceGuardState {
    admission: Mutex<Admission>,
    wake: Arc<Notify>,
    rss_limit_mb: u64,
    current_rss_mb: AtomicU64,
    caffeinate_active: AtomicBool,
    rss_paused_runs: Mutex<Vec<String>>,
}

/// Active concurrency permits held for the duration of one run.
#[derive(Debug)]
pub struct RunConcurrencyPermits {
    pub(super) epoch: i64,
    permits: Option<(OwnedSemaphorePermit, OwnedSemaphorePermit)>,
    wake: Arc<Notify>,
}

impl Drop for RunConcurrencyPermits {
    fn drop(&mut self) {
        drop(self.permits.take());
        self.wake.notify_one();
    }
}

impl Default for ResourceGuardState {
    fn default() -> Self {
        Self::new()
    }
}

impl ResourceGuardState {
    #[must_use]
    pub fn new() -> Self {
        Self::with_limits(None)
    }

    pub(super) fn with_limits(saved: Option<ConcurrencyLimits>) -> Self {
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

        let limits = saved
            .filter(|l| l.workspace_limit > 0 && l.workspace_limit <= l.global_limit)
            .unwrap_or(ConcurrencyLimits {
                global_limit,
                workspace_limit,
            });
        Self {
            admission: Mutex::new(Admission {
                limits,
                global: Pool::new(limits.global_limit),
                workspaces: HashMap::new(),
                queue: VecDeque::new(),
                holds: HashMap::new(),
            }),
            wake: Arc::new(Notify::new()),
            rss_limit_mb,
            current_rss_mb: AtomicU64::new(0),
            caffeinate_active: AtomicBool::new(false),
            rss_paused_runs: Mutex::new(Vec::new()),
        }
    }

    /// Called on a blocking worker. Serialize persistence and admission so concurrent RPCs
    /// cannot apply a different order in memory from the order committed to disk.
    pub(crate) fn persist_limits(
        &self,
        config: &OrchestrationStore,
        limits: ConcurrencyLimits,
    ) -> Result<(), OrchestrationError> {
        let mut state = self.admission.blocking_lock();
        config.set_concurrency_limits(limits)?;
        state.limits = limits;
        state.global.resize(limits.global_limit);
        for pool in state.workspaces.values_mut() {
            pool.resize(limits.workspace_limit);
        }
        self.wake.notify_one();
        Ok(())
    }

    pub(crate) fn notify_change(&self) {
        self.wake.notify_one();
    }

    pub(crate) async fn changed(&self) {
        self.wake.notified().await;
    }

    /// Keep the original task, cancel channel, permissions and workflow context intact.
    /// Only an uncontended run can skip the FIFO. Queued tasks cannot race to take permits.
    pub(super) async fn request(
        &self,
        run: &Run,
        workspace: &str,
        slots: Vec<String>,
        cooldowns: Option<&SlotCooldownTracker>,
    ) -> oneshot::Receiver<RunConcurrencyPermits> {
        let (ready, rx) = oneshot::channel();
        let waiter = Waiter {
            run_id: run.id.clone(),
            thread_id: run.thread_id.clone(),
            epoch: run.run_epoch,
            workspace: workspace.to_owned(),
            slots,
            reason: run.waiting_reason.clone(),
            ready,
        };
        let mut state = self.admission.lock().await;
        if state.queue.is_empty()
            && state.cooldown(&waiter, cooldowns).is_none()
            && let Some(permits) = state.acquire(workspace, &self.wake, waiter.epoch)
        {
            let _ = waiter.ready.send(permits);
        } else {
            state.queue.push_back(waiter);
        }
        self.wake.notify_one();
        rx
    }

    /// One pass in arrival order. A full workspace or a cooling account consumes neither a
    /// global permit nor another workspace's place. Retry transient DB failures on the next tick.
    pub(crate) async fn reconcile(
        &self,
        store: &Store,
        publisher: &EventPublisher,
        cooldowns: Option<&SlotCooldownTracker>,
        draining: impl Fn() -> bool,
    ) {
        let mut state = self.admission.lock().await;
        let mut position = 0_u32;
        for _ in 0..state.queue.len() {
            if draining() {
                break;
            }
            let Some(mut waiter) = state.queue.pop_front() else {
                break;
            };
            if waiter.ready.is_closed() {
                state.remove_from_holds(&waiter.run_id, publisher);
                continue;
            }
            let reason = state.cooldown(&waiter, cooldowns).or_else(|| {
                state.blocked_limit(&waiter.workspace).map(|limit| {
                    position = position.saturating_add(1);
                    RunWaitingReason::WaitingConcurrencySlot { position, limit }
                })
            });
            let rid = waiter.run_id.clone();
            let epoch = waiter.epoch;
            if let Some(reason) = reason {
                if let RunWaitingReason::WaitingCooldown { slot_key, .. } = &reason
                    && let Some(hold) = state.holds.get_mut(slot_key)
                    && !hold.held_run_ids.contains(&rid)
                {
                    hold.held_run_ids.push(rid.clone());
                    publisher.emit(PushEvent::RateLimitHoldUpdated(hold.clone()));
                }
                if waiter.reason.as_ref() != Some(&reason) {
                    match store
                        .run_write(move |s| s.set_queued_run_reason(&rid, epoch, &reason))
                        .await
                    {
                        Ok(Some(updated)) => {
                            waiter.reason = updated.waiting_reason.clone();
                            waiter.epoch = updated.run_epoch;
                            publisher.emit(PushEvent::RunUpdated(updated));
                        }
                        Ok(None) => {
                            state.remove_from_holds(&waiter.run_id, publisher);
                            continue;
                        }
                        Err(err) => tracing::warn!(%err, "could not persist queue reason"),
                    }
                }
            } else {
                let tid = waiter.thread_id.clone();
                let claim = store
                    .run_write(move |s| s.claim_queued_run(&tid, &rid, epoch))
                    .await;
                let owned = match claim {
                    Ok(None) => continue,
                    Ok(Some(CasOutcome::Applied(thread))) => {
                        publisher.emit(PushEvent::ThreadUpdated(thread));
                        true
                    }
                    // The normal start path reserves the thread before queuing. A different
                    // owner must finish first. Never clear it in order to make a new claim.
                    Ok(Some(CasOutcome::Stale { current_status, .. })) => {
                        current_status == waiter.run_id
                    }
                    Err(err) => {
                        tracing::warn!(%err, "could not claim queued run");
                        false
                    }
                };
                if owned
                    && !draining()
                    && let Some(permits) =
                        state.acquire(&waiter.workspace, &self.wake, waiter.epoch)
                {
                    let _ = waiter.ready.send(permits);
                    continue;
                }
            }
            state.queue.push_back(waiter);
        }
    }

    async fn withdraw(&self, run_id: &str, publisher: &EventPublisher) {
        let mut state = self.admission.lock().await;
        state.queue.retain(|waiter| waiter.run_id != run_id);
        state.remove_from_holds(run_id, publisher);
        self.wake.notify_one();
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
        mut hold: RateLimitHold,
        publisher: &EventPublisher,
    ) {
        let mut state = self.admission.lock().await;
        if let Some(prev) = state.holds.get(&hold.slot_key) {
            hold.reset_at_ms = hold.reset_at_ms.max(prev.reset_at_ms);
            hold.account_scoped |= prev.account_scoped;
            hold.held_run_ids.extend(prev.held_run_ids.iter().cloned());
            hold.held_run_ids.sort();
            hold.held_run_ids.dedup();
        }
        state.holds.insert(hold.slot_key.clone(), hold.clone());
        publisher.emit(PushEvent::RateLimitHoldUpdated(hold));
        self.wake.notify_one();
    }

    pub(crate) async fn release_holds(
        &self,
        publisher: &EventPublisher,
        release: impl Fn(&RateLimitHold) -> bool,
    ) {
        let mut state = self.admission.lock().await;
        state.holds.retain(|_, hold| {
            if !release(hold) {
                return true;
            }
            hold.held_run_ids.clear();
            hold.reason = "Rate-limit hold released.".to_owned();
            publisher.emit(PushEvent::RateLimitHoldUpdated(hold.clone()));
            false
        });
    }

    pub async fn active_holds(&self) -> Vec<RateLimitHold> {
        self.admission
            .lock()
            .await
            .holds
            .values()
            .cloned()
            .collect()
    }

    pub async fn snapshot(&self) -> ResourceGuardSnapshot {
        let rss_paused_runs = self.rss_paused_runs.lock().await.clone();
        let state = self.admission.lock().await;
        ResourceGuardSnapshot {
            global_running: u32::try_from(state.global.running()).unwrap_or(u32::MAX),
            global_limit: state.limits.global_limit,
            workspace_limit: state.limits.workspace_limit,
            process_tree_rss_mb: self.current_rss_mb.load(Ordering::Relaxed),
            rss_limit_mb: self.rss_limit_mb,
            rss_paused_runs,
            caffeinate_active: self.caffeinate_active.load(Ordering::Relaxed),
            active_holds: state.holds.values().cloned().collect(),
        }
    }
}

impl super::RunEngine {
    pub(super) async fn acquire_run_permits(
        &self,
        run: &Run,
        nodes: &[legato_protocol::RunNode],
        ctx: &super::RunExecutionContext,
    ) -> Option<RunConcurrencyPermits> {
        let orchestration = self.agents.orchestration();
        let mut slots = Vec::new();
        for agent in nodes
            .iter()
            .filter(|n| n.status == legato_protocol::NodeStatus::Pending)
            .filter_map(|n| {
                n.agent_id.as_deref().or_else(|| {
                    (n.kind == legato_protocol::NodeKind::Agent).then_some("legato-demo")
                })
            })
        {
            let binding = ctx.binding_map.get(agent).and_then(Option::as_ref);
            let key =
                crate::execution::routing::current_slot_for_run(&self.agents, agent, binding, None)
                    .id;
            if !slots.contains(&key) {
                slots.push(key);
            }
        }
        let mut cancel = ctx.cancel_rx.clone();
        let ready = self
            .resources
            .request(
                run,
                &ctx.workspace_id,
                slots,
                orchestration.as_ref().map(|o| &o.slot_cooldowns),
            )
            .await;
        let mut draining = self.drain.draining.subscribe();
        let permits = tokio::select! {
            biased;
            _ = draining.wait_for(|done| *done) => None,
            _ = cancel.wait_for(|cancelled| *cancelled) => None,
            result = ready => result.ok(),
        };
        if permits.is_none() {
            self.resources.withdraw(&run.id, &self.publisher).await;
        }
        permits
    }

    pub(crate) async fn reconcile_queued_runs(&self, now_ms: i64) {
        if self.is_draining() {
            return;
        }
        let guard = self.resources();
        guard
            .release_holds(&self.publisher, |h| h.reset_at_ms <= now_ms)
            .await;
        let orchestration = self.agents.orchestration();
        guard
            .reconcile(
                &self.store,
                &self.publisher,
                orchestration.as_ref().map(|o| &o.slot_cooldowns),
                || self.is_draining(),
            )
            .await;
    }
}

#[cfg(test)]
mod phase4_concurrency;
