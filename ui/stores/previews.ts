import type { PushEvent, ThreadPreview } from "../generated/protocol.ts";
import { activityLabel } from "./activity.ts";
import type { DaemonTransport } from "../transport/daemon.ts";

// One coalesced request at a time. A reply from an old scope must never
// repopulate cards after a workspace switch or after leaving parallel mode.
export function createPreviews(
  transport: Pick<DaemonTransport,"call">,
  publish: (rows: ReadonlyMap<string,ThreadPreview>) => void,
) {
  let scope: Set<string> | null = null;
  let rows = new Map<string, ThreadPreview>();
  const dirty = new Set<string>();
  let reading = false;
  let generation = 0;
  let watching = Promise.resolve();

  function watch(enabled:boolean) {
    watching = watching.then(async () => {
      if (enabled === !!scope) await transport.call("thread.preview.watch", {enabled});
    }).catch(error => console.warn("thread.preview.watch",error));
  }

  function schedule() {
    if (reading || !dirty.size) return;
    reading = true;
    setTimeout(async () => {
      const thread_ids = [...dirty];
      dirty.clear();
      const version = generation;
      try {
        if (!thread_ids.length) return;
        const result = await transport.call("thread.preview.list", {thread_ids});
        if (version !== generation || !scope) return;
        const next = new Map(rows);
        for (const id of thread_ids) next.delete(id);
        for (const row of result.previews) {
          if (scope.has(row.thread_id)) next.set(row.thread_id,row);
        }
        publish(rows = next);
      } catch (error) {
        console.warn("thread.preview.list",error);
      } finally {
        reading = false;
        schedule();
      }
    }, 32);
  }

  return {
    scope(ids:string[] | null) {
      const previous = scope;
      scope = ids ? new Set(ids) : null;
      if (!!scope !== !!previous) {
        generation++;
        watch(!!scope);
      }
      if (!scope && !previous) return;
      for (const id of dirty) if (!scope?.has(id)) dirty.delete(id);
      if (previous && Array.from(previous).some(id => !scope?.has(id))) {
        publish(rows = new Map([...rows].filter(([id]) => scope?.has(id))));
      }
      for (const id of scope ?? []) if (!previous?.has(id)) dirty.add(id);
      schedule();
    },
    reconnect() {
      if (!scope) return;
      generation++;
      watch(true);
      for (const id of scope) dirty.add(id);
      schedule();
    },
    observe(event:PushEvent) {
      if (!scope) return;
      let id:string;
      switch (event.event) {
        case "thread_updated": id = event.data.id; break;
        case "message_created":
          if (event.data.role !== "user") return;
          id = event.data.thread_id; break;
        case "thread_stage_summary_changed":
        case "attention_changed":
        case "run_updated": id = event.data.thread_id; break;
        case "run_activity": {
          const a = event.data;
          const current = rows.get(a.thread_id);
          if (!current || current.run_id !== a.run_id || current.status !== "running" ||
              !["tool_started","tool_finished","file_changed","plan_updated"].includes(a.kind)) return;
          // Show the program and a familiar subcommand without exposing shell arguments.
          const [program,sub] = a.command?.trim().split(/\s+/,2) ?? [];
          const command = program && /^[\w.-]+$/.test(program)
            ? program + (sub && /^(test|build|check|run|diff|status|log|install|lint)$/.test(sub) ? " "+sub : "")
            : "";
          const target = a.path?.split(/[\\/]/).pop() || command;
          const label = activityLabel(a);
          const action = target && !label.includes(target) ? label+" · "+target : label;
          publish(rows = new Map(rows).set(a.thread_id,{
            ...current, current_action:action, agent_id:a.agent_id ?? current.agent_id,
          }));
          return;
        }
        default: return;
      }
      if (scope.has(id)) {
        dirty.add(id);
        schedule();
      }
    },
  };
}
