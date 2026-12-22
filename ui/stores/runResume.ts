import type { AttentionItem, Run } from "../generated/protocol.ts";

// Viewing an activity marks it read. Only a change of run state or epoch retires it.
export function interruptionEpoch(item: AttentionItem): number | undefined {
  let value = Number(item.resolver_ref);
  if (!value) {
    try {
      value = Number(JSON.parse(item.evidence_json)?.run_epoch);
    } catch {
      return undefined;
    }
  }
  return Number.isSafeInteger(value) && value > 0 ? value : undefined;
}

export function currentInterruption(item: AttentionItem, run?: Run): boolean {
  if (item.kind !== "run_interrupted") return true;
  if (item.blocking || !item.run_id || !item.thread_id || !["unread", "read"].includes(item.status)) {
    return false;
  }
  // An unopened thread may have no local snapshot yet. Check it before enabling Resume.
  if (!run) return true;
  const epoch = interruptionEpoch(item);
  return run.id === item.run_id && run.thread_id === item.thread_id && run.shape !== "discuss" &&
    run.status === "interrupted" && (epoch == null || epoch === run.run_epoch);
}

// A delayed snapshot or resume response can arrive after a newer run_updated push.
export function latestRun(previous: Run | undefined, incoming: Run): Run {
  if (!previous) return incoming;
  const delta = (incoming.run_epoch ?? 1) - (previous.run_epoch ?? 1);
  if (delta !== 0) return delta < 0 ? previous : incoming;
  return previous.updated_at > incoming.updated_at ? previous : incoming;
}
