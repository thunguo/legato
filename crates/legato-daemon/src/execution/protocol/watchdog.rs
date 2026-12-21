use std::time::{Duration, Instant};

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// Three-tier silent orphan watchdog thresholds (Gas Town / Vicoa / Cezar dual-signal design).
pub const NORMAL_SILENCE_SECS: u64 = 120;
pub const COMPACTING_OR_SUBAGENT_SILENCE_SECS: u64 = 30 * 60;
pub const POST_USAGE_GRACE_SECS: u64 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogTier {
    /// Standard active turn expecting streaming tokens or tool progress within 120s.
    Normal,
    /// Context compaction or delegated subagent running — 30-minute floor prevents false kills.
    CompactingOrSubagent,
    /// Final usage metrics already arrived; process should exit cleanly within 20s.
    PostUsageGrace,
}

impl WatchdogTier {
    #[must_use]
    pub const fn threshold(self) -> Duration {
        match self {
            Self::Normal => Duration::from_secs(NORMAL_SILENCE_SECS),
            Self::CompactingOrSubagent => Duration::from_secs(COMPACTING_OR_SUBAGENT_SILENCE_SECS),
            Self::PostUsageGrace => Duration::from_secs(POST_USAGE_GRACE_SECS),
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "normal(120s)",
            Self::CompactingOrSubagent => "compacting_or_subagent(30m)",
            Self::PostUsageGrace => "post_usage_grace(20s)",
        }
    }
}

/// Deterministic, zero-LLM three-tier orphan stall detector with dual-signal verification:
/// a child process is ONLY declared stalled when BOTH:
/// 1. Stream silence exceeds the active `WatchdogTier` threshold, AND
/// 2. OS process inspection (`sysinfo`, zero `unsafe`) confirms zero CPU/disk-I/O progress
///    across the child process and its descendants since the previous check.
#[derive(Debug)]
pub struct OrphanWatchdog {
    last_activity: Instant,
    compacting_or_subagent: bool,
    saw_usage: bool,
    normal_override: Option<Duration>,
    post_usage_override: Option<Duration>,
    last_proc_sample: Option<ProcActivitySample>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProcActivitySample {
    cpu_run_time_secs: u64,
    disk_bytes: u64,
    descendant_count: usize,
}

impl Default for OrphanWatchdog {
    fn default() -> Self {
        Self::new()
    }
}

impl OrphanWatchdog {
    #[must_use]
    pub fn new() -> Self {
        Self {
            last_activity: Instant::now(),
            compacting_or_subagent: false,
            saw_usage: false,
            normal_override: None,
            post_usage_override: None,
            last_proc_sample: None,
        }
    }

    /// Construct a watchdog with custom short durations for deterministic unit/integration tests.
    #[cfg(test)]
    #[must_use]
    pub fn with_test_thresholds(normal: Duration, post_usage: Duration) -> Self {
        Self {
            last_activity: Instant::now(),
            compacting_or_subagent: false,
            saw_usage: false,
            normal_override: Some(normal),
            post_usage_override: Some(post_usage),
            last_proc_sample: None,
        }
    }

    /// Record any fresh stdout frame, tool activity, or attention resolution.
    pub fn mark_activity(&mut self) {
        self.last_activity = Instant::now();
        self.last_proc_sample = None;
    }

    /// Enter or leave the 30-minute compaction / subagent floor.
    pub fn set_compacting_or_subagent(&mut self, active: bool) {
        if self.compacting_or_subagent != active {
            self.compacting_or_subagent = active;
            self.last_activity = Instant::now();
            self.last_proc_sample = None;
        }
    }

    /// Signal that final token usage was observed; tightens trailing silence grace to 20s.
    pub fn mark_usage_seen(&mut self) {
        if !self.saw_usage {
            self.saw_usage = true;
            self.last_activity = Instant::now();
            self.last_proc_sample = None;
        }
    }

    #[must_use]
    pub fn current_tier(&self) -> WatchdogTier {
        if self.saw_usage {
            WatchdogTier::PostUsageGrace
        } else if self.compacting_or_subagent {
            WatchdogTier::CompactingOrSubagent
        } else {
            WatchdogTier::Normal
        }
    }

    #[must_use]
    pub fn current_threshold(&self) -> Duration {
        match self.current_tier() {
            WatchdogTier::Normal => self
                .normal_override
                .unwrap_or_else(|| WatchdogTier::Normal.threshold()),
            WatchdogTier::CompactingOrSubagent => WatchdogTier::CompactingOrSubagent.threshold(),
            WatchdogTier::PostUsageGrace => self
                .post_usage_override
                .unwrap_or_else(|| WatchdogTier::PostUsageGrace.threshold()),
        }
    }

    /// Next instant when the caller should wake up to run a dual-signal stall check.
    #[must_use]
    pub fn next_deadline(&self) -> tokio::time::Instant {
        let elapsed = self.last_activity.elapsed();
        let threshold = self.current_threshold();
        let remaining = threshold.saturating_sub(elapsed);
        tokio::time::Instant::now() + remaining.max(Duration::from_millis(50))
    }

    /// Dual-signal stall verdict:
    /// - Returns `false` (and extends activity) if the child tree is actively consuming CPU or I/O
    ///   (for example: compiling Rust or running tests inside a tool call with buffered output).
    /// - Returns `true` when BOTH stream silence >= threshold AND OS process tree shows no
    ///   activity delta (or process disappeared).
    pub fn check_stalled(&mut self, child_pid: Option<u32>) -> bool {
        if self.last_activity.elapsed() < self.current_threshold() {
            return false;
        }
        // In PostUsageGrace the model has already finished generating; do not let idle child linger.
        if self.current_tier() == WatchdogTier::PostUsageGrace {
            return true;
        }
        let Some(pid_u32) = child_pid else {
            return true;
        };
        let Some(sample) = sample_process_tree_activity(pid_u32) else {
            return true;
        };
        match self.last_proc_sample {
            None => {
                // First sample at threshold: give one short grace probe (15s) to detect I/O delta
                // unless overridden in unit tests.
                self.last_proc_sample = Some(sample);
                let grace = self
                    .normal_override
                    .map(|d| d / 2)
                    .unwrap_or(Duration::from_secs(15));
                let target_elapsed = self.current_threshold().saturating_sub(grace);
                self.last_activity = Instant::now()
                    .checked_sub(target_elapsed)
                    .unwrap_or_else(Instant::now);
                false
            }
            Some(prev) => {
                let progressed = sample.disk_bytes > prev.disk_bytes
                    || sample.descendant_count > prev.descendant_count
                    || sample.cpu_run_time_secs > prev.cpu_run_time_secs + 1;
                if progressed {
                    // Process tree is genuinely working (e.g. long cargo build): reset silence clock.
                    self.last_proc_sample = Some(sample);
                    self.last_activity = Instant::now();
                    false
                } else {
                    true
                }
            }
        }
    }
}

fn sample_process_tree_activity(root_pid: u32) -> Option<ProcActivitySample> {
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cpu().with_disk_usage(),
    );
    let root = Pid::from_u32(root_pid);
    let root_proc = sys.process(root)?;
    let mut stack = vec![root];
    let mut seen = std::collections::HashSet::new();
    seen.insert(root);

    let mut cpu_run_time_secs = root_proc.run_time();
    let root_disk = root_proc.disk_usage();
    let mut disk_bytes = root_disk
        .total_read_bytes
        .saturating_add(root_disk.total_written_bytes);
    let mut descendant_count = 0usize;

    while let Some(parent) = stack.pop() {
        for (pid, proc_info) in sys.processes() {
            if proc_info.parent() == Some(parent) && seen.insert(*pid) {
                descendant_count += 1;
                cpu_run_time_secs = cpu_run_time_secs.saturating_add(proc_info.run_time());
                let du = proc_info.disk_usage();
                disk_bytes = disk_bytes
                    .saturating_add(du.total_read_bytes)
                    .saturating_add(du.total_written_bytes);
                stack.push(*pid);
            }
        }
    }

    Some(ProcActivitySample {
        cpu_run_time_secs,
        disk_bytes,
        descendant_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watchdog_tiers_follow_normal_compacting_and_post_usage_priority() {
        let mut wd = OrphanWatchdog::new();
        assert_eq!(wd.current_tier(), WatchdogTier::Normal);
        assert_eq!(wd.current_threshold(), Duration::from_secs(120));

        wd.set_compacting_or_subagent(true);
        assert_eq!(wd.current_tier(), WatchdogTier::CompactingOrSubagent);
        assert_eq!(wd.current_threshold(), Duration::from_secs(1800));

        wd.mark_usage_seen();
        assert_eq!(wd.current_tier(), WatchdogTier::PostUsageGrace);
        assert_eq!(wd.current_threshold(), Duration::from_secs(20));

        wd.set_compacting_or_subagent(false);
        assert_eq!(wd.current_tier(), WatchdogTier::PostUsageGrace);
    }

    #[test]
    fn watchdog_detects_post_usage_stall_immediately_after_grace() {
        let mut wd =
            OrphanWatchdog::with_test_thresholds(Duration::from_millis(80), Duration::from_millis(20));
        wd.mark_usage_seen();
        assert!(!wd.check_stalled(None));
        std::thread::sleep(Duration::from_millis(30));
        assert!(wd.check_stalled(None));
    }
}
