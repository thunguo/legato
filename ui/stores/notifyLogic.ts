import type { AttentionItem } from "../generated/protocol.ts";

export const MIN_ACTIVITY_NOTIFY_DURATION_MS = 10_000;

export interface NotificationGateDecision {
  allow: boolean;
  silent: boolean;
  reason?: string;
}

/**
 * 5-Gate Anti-Interruption Notification Filter (Wave 2):
 * 1. Global notification toggle enabled
 * 2. Main window unfocused
 * 3. For non-blocking completions: `run_duration_ms` >= 10s (if reported) unless failed/handoff
 * 4. For non-blocking completions: `tool_calls_count` > 0 (if reported) unless failed/handoff
 * 5. Deduplicated per `(item.id, status/summary_state)`
 *
 * Blocking items always emit audible sound (`silent: false`); non-blocking completions are ALWAYS `silent: true`.
 */
export function evaluateNotificationGates(
  item: Pick<
    AttentionItem,
    | "id"
    | "blocking"
    | "status"
    | "kind"
    | "read_at"
    | "summary_state"
    | "run_duration_ms"
    | "tool_calls_count"
  >,
  opts: { enabled: boolean; windowFocused: boolean; alreadyNotified: boolean },
): NotificationGateDecision {
  if (!opts.enabled) return { allow: false, silent: true, reason: "disabled" };
  if (opts.windowFocused) return { allow: false, silent: true, reason: "focused" };
  if (opts.alreadyNotified) return { allow: false, silent: true, reason: "duplicate" };

  const shouldNotifyBlocking =
    item.blocking && (item.status === "pending" || item.status === "needs_redo");
  if (shouldNotifyBlocking) {
    return { allow: true, silent: false };
  }

  const shouldNotifyActivity =
    !item.blocking &&
    item.read_at == null &&
    (item.kind === "handoff_done" ||
      item.summary_state === "ready" ||
      item.summary_state === "failed");
  if (!shouldNotifyActivity) {
    return { allow: false, silent: true, reason: "not_ready" };
  }

  if (item.kind === "run_completed") {
    if (
      item.run_duration_ms != null &&
      item.run_duration_ms < MIN_ACTIVITY_NOTIFY_DURATION_MS
    ) {
      return { allow: false, silent: true, reason: "micro_turn" };
    }
    if (item.tool_calls_count != null && item.tool_calls_count === 0) {
      return { allow: false, silent: true, reason: "zero_tools" };
    }
  }

  return { allow: true, silent: true };
}
