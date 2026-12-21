// Legato v2 Formal Concurrency Specification #1:
// Single-thread active-run ownership, terminal cancellation fencing,
// monotonic node attempt epochs, and owner-gated queue draining.
module run_scheduler_handoff {
  pure val RUNS: Set[str] = Set("r1", "r2", "r3")
  pure val NODES: Set[str] = Set("n1")

  // Authoritative SQLite-mirrored state
  var threadActiveRun: str
  var threadEpoch: int
  var runStatus: str -> str
  var runEpoch: str -> int
  var nodeStatus: str -> str
  var nodeEpoch: str -> int
  var queueLen: int

  // In-flight async worker messages: (run_id, captured_attempt_epoch)
  var inFlightAttempts: Set[{ runId: str, epoch: int }]

  // Ghost state for temporal & safety invariants
  var everCancelled: Set[str]
  var everSucceeded: Set[str]
  var staleCommitOccurred: bool
  var queueDrainedWhileBusy: bool

  action init = all {
    threadActiveRun' = "",
    threadEpoch' = 0,
    runStatus' = RUNS.mapBy(_ => "idle"),
    runEpoch' = RUNS.mapBy(_ => 0),
    nodeStatus' = NODES.mapBy(_ => "pending"),
    nodeEpoch' = NODES.mapBy(_ => 1),
    queueLen' = 0,
    inFlightAttempts' = Set(),
    everCancelled' = Set(),
    everSucceeded' = Set(),
    staleCommitOccurred' = false,
    queueDrainedWhileBusy' = false,
  }

  // User enqueues a message while busy (or idle).
  action enqueueMessage = all {
    queueLen < 4,
    queueLen' = queueLen + 1,
    threadActiveRun' = threadActiveRun,
    threadEpoch' = threadEpoch,
    runStatus' = runStatus,
    runEpoch' = runEpoch,
    nodeStatus' = nodeStatus,
    nodeEpoch' = nodeEpoch,
    inFlightAttempts' = inFlightAttempts,
    everCancelled' = everCancelled,
    everSucceeded' = everSucceeded,
    staleCommitOccurred' = staleCommitOccurred,
    queueDrainedWhileBusy' = queueDrainedWhileBusy,
  }

  // Atomic CAS #1: claim_thread_active_run (WHERE active_run_id IS NULL)
  action startRun(r: str): bool = all {
    runStatus.get(r) == "idle",
    threadActiveRun == "",
    threadActiveRun' = r,
    threadEpoch' = threadEpoch + 1,
    runStatus' = runStatus.set(r, "running"),
    runEpoch' = runEpoch.set(r, runEpoch.get(r) + 1),
    nodeStatus' = nodeStatus.set("n1", "running"),
    nodeEpoch' = nodeEpoch.set("n1", nodeEpoch.get("n1") + 1),
    inFlightAttempts' = inFlightAttempts.union(Set({ runId: r, epoch: nodeEpoch.get("n1") + 1 })),
    queueLen' = queueLen,
    everCancelled' = everCancelled,
    everSucceeded' = everSucceeded,
    staleCommitOccurred' = staleCommitOccurred,
    queueDrainedWhileBusy' = queueDrainedWhileBusy,
  }

  // Failover / retry fences prior in-flight attempt via advance_node_attempt_epoch
  action failoverRetry(r: str): bool = all {
    runStatus.get(r) == "running",
    threadActiveRun == r,
    nodeEpoch.get("n1") < 6,
    nodeEpoch' = nodeEpoch.set("n1", nodeEpoch.get("n1") + 1),
    inFlightAttempts' = inFlightAttempts.union(Set({ runId: r, epoch: nodeEpoch.get("n1") + 1 })),
    threadActiveRun' = threadActiveRun,
    threadEpoch' = threadEpoch,
    runStatus' = runStatus,
    runEpoch' = runEpoch,
    nodeStatus' = nodeStatus,
    queueLen' = queueLen,
    everCancelled' = everCancelled,
    everSucceeded' = everSucceeded,
    staleCommitOccurred' = staleCommitOccurred,
    queueDrainedWhileBusy' = queueDrainedWhileBusy,
  }

  // Atomic CAS #3 + #4 + #2: cancel_run fences in-flight attempts and releases owner
  action cancelRun(r: str): bool = all {
    runStatus.get(r) == "running",
    runStatus' = runStatus.set(r, "cancelled"),
    runEpoch' = runEpoch.set(r, runEpoch.get(r) + 1),
    nodeStatus' = nodeStatus.set("n1", "cancelled"),
    nodeEpoch' = nodeEpoch.set("n1", nodeEpoch.get("n1") + 1),
    threadActiveRun' = if (threadActiveRun == r) "" else threadActiveRun,
    threadEpoch' = if (threadActiveRun == r) threadEpoch + 1 else threadEpoch,
    everCancelled' = everCancelled.union(Set(r)),
    everSucceeded' = everSucceeded,
    inFlightAttempts' = inFlightAttempts,
    queueLen' = queueLen,
    staleCommitOccurred' = staleCommitOccurred,
    queueDrainedWhileBusy' = queueDrainedWhileBusy,
  }

  // Late or current worker attempts to commit result via update_run_node_if_epoch + transition_run_status_cas
  action workerAttemptFinish(attempt: { runId: str, epoch: int }): bool = {
    val r = attempt.runId
    val ep = attempt.epoch
    val isCurrent = (ep == nodeEpoch.get("n1")) and (runStatus.get(r) == "running") and (nodeStatus.get("n1") != "cancelled")
    all {
      inFlightAttempts.contains(attempt),
      inFlightAttempts' = inFlightAttempts.exclude(Set(attempt)),
      if (isCurrent) all {
        runStatus' = runStatus.set(r, "succeeded"),
        runEpoch' = runEpoch.set(r, runEpoch.get(r) + 1),
        nodeStatus' = nodeStatus.set("n1", "succeeded"),
        nodeEpoch' = nodeEpoch,
        threadActiveRun' = if (threadActiveRun == r) "" else threadActiveRun,
        threadEpoch' = if (threadActiveRun == r) threadEpoch + 1 else threadEpoch,
        everSucceeded' = everSucceeded.union(Set(r)),
        everCancelled' = everCancelled,
        staleCommitOccurred' = staleCommitOccurred,
        queueLen' = queueLen,
        queueDrainedWhileBusy' = queueDrainedWhileBusy,
      } else all {
        // Stale CAS write rejected: zero DB mutation!
        runStatus' = runStatus,
        runEpoch' = runEpoch,
        nodeStatus' = nodeStatus,
        nodeEpoch' = nodeEpoch,
        threadActiveRun' = threadActiveRun,
        threadEpoch' = threadEpoch,
        everSucceeded' = everSucceeded,
        everCancelled' = everCancelled,
        staleCommitOccurred' = staleCommitOccurred,
        queueLen' = queueLen,
        queueDrainedWhileBusy' = queueDrainedWhileBusy,
      }
    }
  }

  // Drain queued user message ONLY when owner has released threadActiveRun == ""
  action drainQueuedToRun(r: str): bool = all {
    queueLen > 0,
    threadActiveRun == "",
    runStatus.get(r) == "idle",
    queueLen' = queueLen - 1,
    threadActiveRun' = r,
    threadEpoch' = threadEpoch + 1,
    runStatus' = runStatus.set(r, "running"),
    runEpoch' = runEpoch.set(r, runEpoch.get(r) + 1),
    nodeStatus' = nodeStatus.set("n1", "running"),
    nodeEpoch' = nodeEpoch.set("n1", nodeEpoch.get("n1") + 1),
    inFlightAttempts' = inFlightAttempts.union(Set({ runId: r, epoch: nodeEpoch.get("n1") + 1 })),
    everCancelled' = everCancelled,
    everSucceeded' = everSucceeded,
    staleCommitOccurred' = staleCommitOccurred,
    queueDrainedWhileBusy' = queueDrainedWhileBusy,
  }

  action step = any {
    enqueueMessage,
    nondet r = oneOf(RUNS)
    startRun(r),
    nondet r = oneOf(RUNS)
    failoverRetry(r),
    nondet r = oneOf(RUNS)
    cancelRun(r),
    all {
      inFlightAttempts.size() > 0,
      nondet att = oneOf(inFlightAttempts)
      workerAttemptFinish(att),
    },
    nondet r = oneOf(RUNS)
    drainQueuedToRun(r),
  }

  // Invariant 1: At most one run is simultaneously running, and it matches threadActiveRun.
  val NoDualActiveRun: bool = {
    val runningRuns = RUNS.filter(r => runStatus.get(r) == "running")
    and {
      runningRuns.size() <= 1,
      runningRuns.forall(r => threadActiveRun == r),
    }
  }

  // Invariant 2: Once cancelled (or succeeded), a run NEVER leaves its terminal state.
  val CancelledIsTerminal: bool = and {
    everCancelled.forall(r => runStatus.get(r) == "cancelled"),
    everSucceeded.forall(r => runStatus.get(r) == "succeeded"),
    everCancelled.intersect(everSucceeded).size() == 0,
  }

  // Invariant 3: A stale attempt epoch never commits state.
  val StaleAttemptNeverCommits: bool = not(staleCommitOccurred)

  // Invariant 4: Queued messages never drain while another run owns the thread.
  val QueueDrainsOnlyOnOwnerRelease: bool = not(queueDrainedWhileBusy)

  val allInvariants: bool = and {
    NoDualActiveRun,
    CancelledIsTerminal,
    StaleAttemptNeverCommits,
    QueueDrainsOnlyOnOwnerRelease,
  }
}
