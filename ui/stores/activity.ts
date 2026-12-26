import type { RunActivityEvent } from "../generated/protocol.ts";

export function activityLabel(event: RunActivityEvent): string {
  return event.tool_title?.trim() || event.label;
}

// Keep the raw event stream intact. In the activity strip a completed call replaces
// its own running row, even if several calls to the same tool were interleaved.
export function activityRows(events: RunActivityEvent[]): RunActivityEvent[] {
  const finished = new Set<string>();
  const rows: RunActivityEvent[] = [];
  for (let i = events.length - 1; i >= 0; i--) {
    const event = events[i];
    if (event.tool_call_id) {
      const key = JSON.stringify([
        event.run_id, event.node_id, event.run_epoch, event.attempt_epoch, event.attempt_count, event.tool_call_id,
      ]);
      if (event.kind === "tool_finished") finished.add(key);
      if (event.kind === "tool_started" && finished.delete(key)) continue;
    }
    rows.push(event);
  }
  return rows.reverse();
}
