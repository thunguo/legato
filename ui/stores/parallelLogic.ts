import type { ThreadPreview } from "../generated/protocol.ts";

export function state(row:ThreadPreview) {
  return row.waiting_since != null || row.waiting_question ? "waiting_approval" : row.status;
}

const priority = {waiting_approval:0, failed:1, running:2, queued:2, succeeded:3, cancelled:3, interrupted:3};

export function parallelOrder(rows:ThreadPreview[], previous:string[], frozen:boolean) {
  const position = new Map(previous.map((id,i) => [id,i]));
  const rank = (p:ThreadPreview) => position.get(p.thread_id) ?? previous.length;
  return rows.slice().sort((a,b) => {
    if (frozen) return rank(a)-rank(b);
    return priority[state(a)] - priority[state(b)] || b.updated_at - a.updated_at || rank(a) - rank(b);
  }).map(p => p.thread_id);
}

export function isLive(row:ThreadPreview) {
  return ["running","waiting_approval","queued"].includes(state(row));
}

export function elapsed(row:ThreadPreview, now:number) {
  const start = row.waiting_since ?? row.started_at;
  const end = isLive(row) ? now : row.finished_at;
  if (start == null || end == null) return "—";
  return elapsedTime(end-start);
}

export function elapsedTime(milliseconds:number) {
  const seconds = Math.max(0, Math.floor(milliseconds / 1000));
  const pad = (n:number) => String(n).padStart(2,"0");
  const hours = Math.floor(seconds / 3600);
  return (hours ? hours + ":" : "") + pad(Math.floor(seconds / 60) % 60) + ":" + pad(seconds % 60);
}
