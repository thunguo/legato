// Legato v2 Formal Concurrency Specification #2:
// Compare candidate WorktreeLease lifecycle, epoch-fenced 30s auto-verification,
// ParkedInDiscuss / Fusing GC protection, and SingleWinnerApplied adoption.
module compare_worktree_lease {
  pure val LEASES: Set[str] = Set("l1", "l2", "l3")

  var leaseStatus: str -> str
  var leaseEpoch: str -> int
  var verifyStatus: str -> str

  // Pending background 30s verification tasks carrying captured lease_epoch
  var pendingVerifies: Set[{ leaseId: str, epoch: int }]

  // Ghost safety flags
  var verifyWroteAfterTerminal: bool
  var reapedProtectedLease: bool

  pure def isTerminal(s: str): bool =
    s == "adopted" or s == "discarded" or s == "cleaned"

  action init = all {
    leaseStatus' = LEASES.mapBy(_ => "running"),
    leaseEpoch' = LEASES.mapBy(_ => 1),
    verifyStatus' = LEASES.mapBy(_ => "pending"),
    pendingVerifies' = LEASES.map(l => { leaseId: l, epoch: 1 }),
    verifyWroteAfterTerminal' = false,
    reapedProtectedLease' = false,
  }

  // Candidate execution finishes and enters awaiting_decision (keeping worktree alive)
  action finishCandidate(l: str): bool = all {
    leaseStatus.get(l) == "running",
    leaseStatus' = leaseStatus.set(l, "awaiting_decision"),
    leaseEpoch' = leaseEpoch.set(l, leaseEpoch.get(l) + 1),
    verifyStatus' = verifyStatus,
    // Re-spawn verification at the new epoch (simulating manual re-verify)
    pendingVerifies' = pendingVerifies.union(Set({ leaseId: l, epoch: leaseEpoch.get(l) + 1 })),
    verifyWroteAfterTerminal' = verifyWroteAfterTerminal,
    reapedProtectedLease' = reapedProtectedLease,
  }

  // Compare -> Discuss parks candidate worktrees so they cannot be reaped
  action parkInDiscuss(l: str): bool = all {
    leaseStatus.get(l) == "awaiting_decision",
    leaseStatus' = leaseStatus.set(l, "parked_in_discuss"),
    leaseEpoch' = leaseEpoch.set(l, leaseEpoch.get(l) + 1),
    verifyStatus' = verifyStatus,
    pendingVerifies' = pendingVerifies,
    verifyWroteAfterTerminal' = verifyWroteAfterTerminal,
    reapedProtectedLease' = reapedProtectedLease,
  }

  // Compare / Discuss -> Semantic Fusion locks candidate worktrees
  action startFusion(l: str): bool = all {
    leaseStatus.get(l) == "awaiting_decision" or leaseStatus.get(l) == "parked_in_discuss",
    leaseStatus' = leaseStatus.set(l, "fusing"),
    leaseEpoch' = leaseEpoch.set(l, leaseEpoch.get(l) + 1),
    verifyStatus' = verifyStatus,
    pendingVerifies' = pendingVerifies,
    verifyWroteAfterTerminal' = verifyWroteAfterTerminal,
    reapedProtectedLease' = reapedProtectedLease,
  }

  // Atomic CAS #5a: Adopt a single winning candidate (rejects if any sibling is already adopted)
  action adoptWinner(l: str): bool = {
    val alreadyAdopted = LEASES.exists(x => leaseStatus.get(x) == "adopted")
    all {
      not(alreadyAdopted),
      leaseStatus.get(l) == "awaiting_decision" or leaseStatus.get(l) == "fusing",
      leaseStatus' = leaseStatus.set(l, "adopted"),
      leaseEpoch' = leaseEpoch.set(l, leaseEpoch.get(l) + 1),
      verifyStatus' = verifyStatus,
      pendingVerifies' = pendingVerifies,
      verifyWroteAfterTerminal' = verifyWroteAfterTerminal,
      reapedProtectedLease' = reapedProtectedLease,
    }
  }

  // Cleanup / GC attempts to discard/clean non-protected leases ONLY (Running / AwaitingDecision)
  action reapLease(l: str): bool = all {
    leaseStatus.get(l) == "awaiting_decision" or leaseStatus.get(l) == "running",
    leaseStatus' = leaseStatus.set(l, "discarded"),
    leaseEpoch' = leaseEpoch.set(l, leaseEpoch.get(l) + 1),
    verifyStatus' = verifyStatus,
    pendingVerifies' = pendingVerifies,
    verifyWroteAfterTerminal' = verifyWroteAfterTerminal,
    reapedProtectedLease' = reapedProtectedLease,
  }

  // Final directory cleanup of already adopted/discarded lease
  action markCleaned(l: str): bool = all {
    leaseStatus.get(l) == "discarded",
    leaseStatus' = leaseStatus.set(l, "cleaned"),
    leaseEpoch' = leaseEpoch.set(l, leaseEpoch.get(l) + 1),
    verifyStatus' = verifyStatus,
    pendingVerifies' = pendingVerifies,
    verifyWroteAfterTerminal' = verifyWroteAfterTerminal,
    reapedProtectedLease' = reapedProtectedLease,
  }

  // Atomic CAS #5b: Background 30s auto-verify attempts to write result with captured lease_epoch
  action verifyComplete(task: { leaseId: str, epoch: int }): bool = {
    val l = task.leaseId
    val ep = task.epoch
    val allowed = (leaseEpoch.get(l) == ep) and not(isTerminal(leaseStatus.get(l)))
    all {
      pendingVerifies.contains(task),
      pendingVerifies' = pendingVerifies.exclude(Set(task)),
      if (allowed) all {
        verifyStatus' = verifyStatus.set(l, "passed"),
        leaseStatus' = leaseStatus,
        leaseEpoch' = leaseEpoch,
        verifyWroteAfterTerminal' = (verifyWroteAfterTerminal or isTerminal(leaseStatus.get(l))),
        reapedProtectedLease' = reapedProtectedLease,
      } else all {
        // Stale epoch or terminal status: silently drop without DB write or PushEvent!
        verifyStatus' = verifyStatus,
        leaseStatus' = leaseStatus,
        leaseEpoch' = leaseEpoch,
        verifyWroteAfterTerminal' = verifyWroteAfterTerminal,
        reapedProtectedLease' = reapedProtectedLease,
      }
    }
  }

  action step = any {
    nondet l = oneOf(LEASES)
    finishCandidate(l),
    nondet l = oneOf(LEASES)
    parkInDiscuss(l),
    nondet l = oneOf(LEASES)
    startFusion(l),
    nondet l = oneOf(LEASES)
    adoptWinner(l),
    nondet l = oneOf(LEASES)
    reapLease(l),
    nondet l = oneOf(LEASES)
    markCleaned(l),
    all {
      pendingVerifies.size() > 0,
      nondet task = oneOf(pendingVerifies)
      verifyComplete(task),
    },
  }

  // Invariant 1: Background verification NEVER writes to a terminal lease.
  val NoVerifyWriteAfterTerminal: bool = not(verifyWroteAfterTerminal)

  // Invariant 2: ParkedInDiscuss and Fusing leases are NEVER reaped.
  val ParkedOrFusingNeverReaped: bool = not(reapedProtectedLease)

  // Invariant 3: At most one candidate lease per Compare run is ever Adopted.
  val SingleWinnerApplied: bool =
    LEASES.filter(l => leaseStatus.get(l) == "adopted").size() <= 1

  val allInvariants: bool = and {
    NoVerifyWriteAfterTerminal,
    ParkedOrFusingNeverReaped,
    SingleWinnerApplied,
  }
}
