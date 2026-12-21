// Legato v2 Formal Concurrency Specification #3:
// AttentionBus durable outbox delivery, client_request_id idempotency,
// single-terminal resolution, and cancellation-gated AllowSimilar grants.
module attention_bus_outbox {
  pure val ITEMS: Set[str] = Set("i1", "i2")
  pure val REQ_IDS: Set[str] = Set("req1", "req2")

  var runCancelled: bool
  var itemStatus: str -> str          // "pending" | "delivering" | "resolved" | "expired"
  var itemVersion: str -> int
  var outboxStatus: str -> str        // "none" | "pending" | "delivered" | "failed"
  var seenClientReq: str -> Set[str]
  var deliveryCount: str -> int
  var allowSimilarActive: bool

  // Ghost safety trackers
  var everResolved: Set[str]
  var everExpired: Set[str]
  var terminalMutated: bool
  var duplicateDelivery: bool
  var allowSimilarGrantedOnCancelled: bool

  action init = all {
    runCancelled' = false,
    itemStatus' = ITEMS.mapBy(_ => "pending"),
    itemVersion' = ITEMS.mapBy(_ => 1),
    outboxStatus' = ITEMS.mapBy(_ => "none"),
    seenClientReq' = ITEMS.mapBy(_ => Set()),
    deliveryCount' = ITEMS.mapBy(_ => 0),
    allowSimilarActive' = false,
    everResolved' = Set(),
    everExpired' = Set(),
    terminalMutated' = false,
    duplicateDelivery' = false,
    allowSimilarGrantedOnCancelled' = false,
  }

  // User clicks Allow / AllowSimilar / Deny with (client_request_id, expected_version)
  action beginResolve(aid: str, reqId: str, isAllowSimilar: bool): bool = {
    val alreadySeen = seenClientReq.get(aid).contains(reqId)
    val isPending = itemStatus.get(aid) == "pending"
    all {
      if (alreadySeen) all {
        // Idempotent replay: zero version bump, zero second delivery
        itemStatus' = itemStatus,
        itemVersion' = itemVersion,
        outboxStatus' = outboxStatus,
        seenClientReq' = seenClientReq,
        deliveryCount' = deliveryCount,
        runCancelled' = runCancelled,
        allowSimilarActive' = allowSimilarActive,
        everResolved' = everResolved,
        everExpired' = everExpired,
        terminalMutated' = terminalMutated,
        duplicateDelivery' = duplicateDelivery,
        allowSimilarGrantedOnCancelled' = allowSimilarGrantedOnCancelled,
      } else if (isPending and not(runCancelled)) all {
        itemStatus' = itemStatus.set(aid, "delivering"),
        itemVersion' = itemVersion.set(aid, itemVersion.get(aid) + 1),
        outboxStatus' = outboxStatus.set(aid, "pending"),
        seenClientReq' = seenClientReq.set(aid, seenClientReq.get(aid).union(Set(reqId))),
        deliveryCount' = deliveryCount,
        runCancelled' = runCancelled,
        allowSimilarActive' = (allowSimilarActive or (isAllowSimilar and not(runCancelled))),
        everResolved' = everResolved,
        everExpired' = everExpired,
        terminalMutated' = terminalMutated,
        duplicateDelivery' = duplicateDelivery,
        allowSimilarGrantedOnCancelled' = allowSimilarGrantedOnCancelled,
      } else all {
        // Conflict or cancelled run: reject cleanly without registering AllowSimilar
        itemStatus' = itemStatus,
        itemVersion' = itemVersion,
        outboxStatus' = outboxStatus,
        seenClientReq' = seenClientReq,
        deliveryCount' = deliveryCount,
        runCancelled' = runCancelled,
        allowSimilarActive' = allowSimilarActive,
        everResolved' = everResolved,
        everExpired' = everExpired,
        terminalMutated' = terminalMutated,
        duplicateDelivery' = duplicateDelivery,
        allowSimilarGrantedOnCancelled' = allowSimilarGrantedOnCancelled,
      }
    }
  }

  // Protocol bridge acknowledges outbox delivery -> atomically mark delivered & resolved
  action ackDelivery(aid: str): bool = all {
    itemStatus.get(aid) == "delivering",
    outboxStatus.get(aid) == "pending",
    outboxStatus' = outboxStatus.set(aid, "delivered"),
    itemStatus' = itemStatus.set(aid, "resolved"),
    itemVersion' = itemVersion.set(aid, itemVersion.get(aid) + 1),
    deliveryCount' = deliveryCount.set(aid, deliveryCount.get(aid) + 1),
    everResolved' = everResolved.union(Set(aid)),
    duplicateDelivery' = (duplicateDelivery or (deliveryCount.get(aid) >= 1)),
    seenClientReq' = seenClientReq,
    runCancelled' = runCancelled,
    allowSimilarActive' = allowSimilarActive,
    everExpired' = everExpired,
    terminalMutated' = terminalMutated,
    allowSimilarGrantedOnCancelled' = allowSimilarGrantedOnCancelled,
  }

  // Delivery fails (channel closed): item stays non-resolved or expires; never marked resolved
  action failDelivery(aid: str): bool = all {
    itemStatus.get(aid) == "delivering",
    outboxStatus.get(aid) == "pending",
    outboxStatus' = outboxStatus.set(aid, "failed"),
    itemStatus' = itemStatus.set(aid, "expired"),
    itemVersion' = itemVersion.set(aid, itemVersion.get(aid) + 1),
    everExpired' = everExpired.union(Set(aid)),
    seenClientReq' = seenClientReq,
    deliveryCount' = deliveryCount,
    runCancelled' = runCancelled,
    allowSimilarActive' = allowSimilarActive,
    everResolved' = everResolved,
    terminalMutated' = terminalMutated,
    duplicateDelivery' = duplicateDelivery,
    allowSimilarGrantedOnCancelled' = allowSimilarGrantedOnCancelled,
  }

  // Parent run is cancelled -> expire all non-terminal items & revoke session allow_similar
  action cancelParentRun: bool = all {
    not(runCancelled),
    runCancelled' = true,
    allowSimilarActive' = false,
    itemStatus' = ITEMS.mapBy(i =>
      if (itemStatus.get(i) == "pending" or itemStatus.get(i) == "delivering") "expired"
      else itemStatus.get(i)
    ),
    everExpired' = everExpired.union(
      ITEMS.filter(i => itemStatus.get(i) == "pending" or itemStatus.get(i) == "delivering")
    ),
    itemVersion' = itemVersion,
    outboxStatus' = outboxStatus,
    seenClientReq' = seenClientReq,
    deliveryCount' = deliveryCount,
    everResolved' = everResolved,
    terminalMutated' = terminalMutated,
    duplicateDelivery' = duplicateDelivery,
    allowSimilarGrantedOnCancelled' = allowSimilarGrantedOnCancelled,
  }

  action step = any {
    nondet aid = oneOf(ITEMS)
    nondet reqId = oneOf(REQ_IDS)
    nondet allowSim = oneOf(Set(true, false))
    beginResolve(aid, reqId, allowSim),
    nondet aid = oneOf(ITEMS)
    ackDelivery(aid),
    nondet aid = oneOf(ITEMS)
    failDelivery(aid),
    cancelParentRun,
  }

  // Invariant 1: An item transitions to at most one terminal state (resolved XOR expired).
  val AtMostOnceTerminal: bool = and {
    not(terminalMutated),
    everResolved.intersect(everExpired).size() == 0,
    everResolved.forall(i => itemStatus.get(i) == "resolved"),
    everExpired.forall(i => itemStatus.get(i) == "expired"),
  }

  // Invariant 2: Duplicate client_request_id never causes duplicate delivery.
  val IdempotentClientRequest: bool = and {
    not(duplicateDelivery),
    ITEMS.forall(i => deliveryCount.get(i) <= 1),
  }

  // Invariant 3: No item can be marked resolved unless its outbox entry was delivered.
  val DeliveryAckBeforeResolved: bool =
    ITEMS.forall(i => itemStatus.get(i) == "resolved" implies outboxStatus.get(i) == "delivered")

  // Invariant 4: AllowSimilar is never active on a cancelled run.
  val NoAllowSimilarOnCancelledRun: bool =
    not(allowSimilarGrantedOnCancelled) and (runCancelled implies not(allowSimilarActive))

  val allInvariants: bool = and {
    AtMostOnceTerminal,
    IdempotentClientRequest,
    DeliveryAckBeforeResolved,
    NoAllowSimilarOnCancelledRun,
  }
}
