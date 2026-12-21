use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use sysinfo::{MemoryRefreshKind, RefreshKind, System};

/// Maximum speculative Harness standby slots retained in memory.
pub const MAX_STANDBY_SLOTS: usize = 2;

/// Standby readiness entries expire automatically after 180 seconds of idle time.
pub const STANDBY_TTL: Duration = Duration::from_secs(180);

/// Refuse to prewarm and evict existing standby entries when system available RAM falls below 2 GiB.
pub const MIN_FREE_MEMORY_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct StandbySlot {
    pub agent_id: String,
    pub binary_path: PathBuf,
    pub warmed_at: Instant,
}

/// Bounded 2-slot speculative Harness standby registry with a 180s TTL and 2 GiB free-RAM floor.
///
/// Keeps resolved executable paths and readiness metadata hot for the two most recently used
/// Harnesses without spawning idle shell processes or consuming RAM under memory pressure.
#[derive(Debug, Default)]
pub struct HarnessStandbyPool {
    slots: Mutex<VecDeque<StandbySlot>>,
}

/// Global Harness standby pool shared across `AgentRegistry` and `app::lifecycle` maintenance.
#[must_use]
pub fn global_harness_standby_pool() -> &'static HarnessStandbyPool {
    static POOL: OnceLock<HarnessStandbyPool> = OnceLock::new();
    POOL.get_or_init(HarnessStandbyPool::default)
}

fn current_available_memory_bytes() -> u64 {
    let mut sys = System::new_with_specifics(
        RefreshKind::nothing().with_memory(MemoryRefreshKind::everything()),
    );
    sys.refresh_memory();
    sys.available_memory()
}

impl HarnessStandbyPool {
    /// Record or refresh a ready Harness binary in the bounded 2-slot standby cache if system
    /// memory is safely above `MIN_FREE_MEMORY_BYTES`.
    pub fn record_ready(&self, agent_id: impl Into<String>, binary_path: PathBuf) -> bool {
        self.record_ready_with_free_mem(
            agent_id.into(),
            binary_path,
            current_available_memory_bytes(),
        )
    }

    pub(crate) fn record_ready_with_free_mem(
        &self,
        agent_id: String,
        binary_path: PathBuf,
        available_mem_bytes: u64,
    ) -> bool {
        let mut guard = self.slots.lock().unwrap_or_else(|p| p.into_inner());
        if available_mem_bytes < MIN_FREE_MEMORY_BYTES {
            guard.clear();
            return false;
        }
        guard.retain(|s| s.warmed_at.elapsed() <= STANDBY_TTL && s.agent_id != agent_id);
        while guard.len() >= MAX_STANDBY_SLOTS {
            guard.pop_front();
        }
        guard.push_back(StandbySlot {
            agent_id,
            binary_path,
            warmed_at: Instant::now(),
        });
        true
    }

    /// Look up a live standby slot for `agent_id` (returns `None` if absent or past `STANDBY_TTL`).
    #[must_use]
    pub fn peek(&self, agent_id: &str) -> Option<StandbySlot> {
        let mut guard = self.slots.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|s| s.warmed_at.elapsed() <= STANDBY_TTL);
        guard.iter().find(|s| s.agent_id == agent_id).cloned()
    }

    /// Evict expired slots and flush the entire standby pool if available memory is below 2 GiB.
    pub fn maintain(&self) -> usize {
        self.maintain_with_free_mem(current_available_memory_bytes())
    }

    pub(crate) fn maintain_with_free_mem(&self, available_mem_bytes: u64) -> usize {
        let mut guard = self.slots.lock().unwrap_or_else(|p| p.into_inner());
        let before = guard.len();
        if available_mem_bytes < MIN_FREE_MEMORY_BYTES {
            guard.clear();
            return before;
        }
        guard.retain(|s| s.warmed_at.elapsed() <= STANDBY_TTL && s.binary_path.is_file());
        before.saturating_sub(guard.len())
    }

    /// Active standby slot count.
    #[cfg(test)]
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.slots
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }

    /// Clear all standby slots on daemon shutdown.
    pub fn clear(&self) {
        self.slots
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standby_pool_caps_at_two_slots_and_evicts_under_memory_pressure() {
        let pool = HarnessStandbyPool::default();
        let abundant = MIN_FREE_MEMORY_BYTES * 2;
        assert!(pool.record_ready_with_free_mem(
            "claude".to_owned(),
            PathBuf::from("/usr/bin/env"),
            abundant
        ));
        assert!(pool.record_ready_with_free_mem(
            "codex".to_owned(),
            PathBuf::from("/usr/bin/env"),
            abundant
        ));
        assert_eq!(pool.active_count(), 2);

        // Third agent evicts LRU ("claude") so pool never exceeds MAX_STANDBY_SLOTS = 2.
        assert!(pool.record_ready_with_free_mem(
            "kimi".to_owned(),
            PathBuf::from("/usr/bin/env"),
            abundant
        ));
        assert_eq!(pool.active_count(), 2);
        assert!(pool.peek("claude").is_none());
        assert!(pool.peek("codex").is_some());
        assert!(pool.peek("kimi").is_some());

        // Memory pressure (<2 GiB available) immediately evicts all standby entries.
        let evicted = pool.maintain_with_free_mem(MIN_FREE_MEMORY_BYTES / 2);
        assert_eq!(evicted, 2);
        assert_eq!(pool.active_count(), 0);

        // Recording under memory pressure is rejected cleanly.
        assert!(!pool.record_ready_with_free_mem(
            "claude".to_owned(),
            PathBuf::from("/usr/bin/env"),
            MIN_FREE_MEMORY_BYTES / 2
        ));
        assert_eq!(pool.active_count(), 0);
    }
}
