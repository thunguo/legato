import { open } from "nsh/test";
import type { RunStartParams } from "./generated/protocol.ts";

const ok = (data: unknown) => JSON.stringify({ ok: true, data });
const fail = (detail: string) => JSON.stringify({ ok: false, error: { code: "INTERNAL_ERROR", jsonrpc_code: -32603, detail } });

export function openComposer(options: {
  pick?: () => string | null | Error;
  session?: boolean;
  models?: string[];
  storage?: Record<string,string>;
  analyze?: (prompt: string) => unknown;
} = {}) {
  const calls: string[] = [];
  const starts: RunStartParams[] = [];
  const status = { protocol_version: 2, ready_agents: 1, active_runs: 0, latest_event_seq: 0 };
  const workspaces = [{ id: "ws", name: "Personal", root_path: ".", mode: "calm" }];
  const agent = { id: "codex", display_name: "Codex", binary_name: "codex", availability: "ready",
    models: [], model_catalog: (options.models||[]).map((id,i)=>({id,display_name:id,reasoning_efforts:["low","high"],is_default:i===0})),
    auth_methods: [], capabilities: {}, active_binding: { mode: "native_official" } };
  const thread = { id: "thr", workspace_id: "ws", title: "原会话", title_source: "manual", mode: "calm",
    pinned: false, archived: false, active_run_id: null, active_run_epoch: 0, created_at: 1, updated_at: 1 };
  const app = open("../App.tsx", { width: 1220, height: 790, platform: "macos",
    storage: { "legato.v2.locale": "zh-CN", ...options.storage }, modules: { "legato-native": {
      "Daemon.subscribe": () => ok({ subscription_id: "sub" }),
      "Daemon.unsubscribe": () => ok({}),
      "Daemon.nextEvent": () => ok({ closed: true }),
      "Daemon.pickFolder": () => {
        const path = options.pick?.();
        return path instanceof Error ? fail(path.message) : ok({ path });
      },
      "Daemon.call": (method: string, raw: string) => {
        const params = JSON.parse(raw);
        switch (method) {
          case "daemon.hello": return ok({ status, protocol_version: 2 });
          case "daemon.status": return ok(status);
          case "workspace.list": return ok({ workspaces, projects: [] });
          case "workspace.create": {
            const workspace = { ...params, id: `ws-${workspaces.length}` };
            workspaces.push(workspace);
            return ok(workspace);
          }
          case "agent.probe":
          case "agent.list": return ok({ agents: [agent] });
          case "attention.list": return ok({ items: [], actionable_count: 0, unread_activity_count: 0, latest_seq: 0 });
          case "events.replay": return ok({ events: [], latest_seq: 0 });
          case "memory.list": return ok({ items: [] });
          case "workflow.templates": return ok({ templates: [] });
          case "thread.list": return ok({ threads: options.session ? [thread] : [] });
          case "thread.get": return ok({ thread, runs: [], messages: [], nodes: [], patches: [], attention_items: [] });
          case "thread.create": return ok(thread);
          case "intent.analyze": return ok({ suggestion: options.analyze?.(params.prompt) ?? null });
          case "run.start":
            starts.push(params);
            calls.push([params.shape, params.agents.map((a: { agent_id: string }) => a.agent_id).join(), params.prompt].join("|"));
            return fail("synthetic stop");
          case "workflow.plan_from_prompt":
          case "workflow.save":
          case "workflow.save_repo":
          case "memory.upsert":
            calls.push(`${method}|${params.prompt}`);
            return fail("synthetic stop");
          default: return ok({});
        }
      },
    } },
  });
  return { app, calls, starts };
}
