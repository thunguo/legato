import { open, test, expect } from "nsh/test";
import type { Thread } from "./generated/protocol.ts";

test("chat shows the generated title and persists a manual rename through the daemon", async () => {
  const draft = "请帮我排查登录问题";
  const generated = "登录问题排查";
  const renamed = "我的手动标题";
  let thread: Thread | undefined;
  let request: Record<string, unknown> | undefined;
  let rename: Record<string, unknown> | undefined;
  let deliver = false;
  const ok = (data: unknown) => JSON.stringify({ ok: true, data });
  const ws = { id: "ws", name: "Title test", root_path: ".", mode: "calm" };
  const status = { protocol_version: 2, ready_agents: 1, active_runs: 0, latest_event_seq: 0 };
  const agent = {
    id: "codex", display_name: "Codex", binary_name: "codex", availability: "ready",
    models: [], model_catalog: [], auth_methods: [], capabilities: {}, active_binding: { kind: "native_official" },
  };
  const app = await open("../App.tsx", {
    width: 1200, height: 800, platform: "macos",
    modules: { "legato-native": {
      "Daemon.subscribe": () => ok({ subscription_id: "sub" }),
      "Daemon.unsubscribe": () => ok({}),
      "Daemon.nextEvent": () => {
        if (!thread || !deliver) return ok({ closed: true });
        deliver = false;
        thread = { ...thread, title: generated, title_source: "generated" };
        return ok({ seq: 1, push: { event: "thread_updated", data: thread } });
      },
      "Daemon.call": (...args: unknown[]) => {
        const params = JSON.parse(String(args[1] || "{}"));
        switch (args[0]) {
          case "daemon.hello": return ok({ status, protocol_version: 2 });
          case "daemon.status": return ok(status);
          case "workspace.list": return ok({ workspaces: [ws], projects: [] });
          case "agent.probe":
          case "agent.list": return ok({ agents: [agent] });
          case "attention.list": return ok({ items: [], actionable_count: 0, unread_activity_count: 0, latest_seq: 0 });
          case "events.replay": return ok({ events: [], latest_seq: 0 });
          case "memory.list": return ok({ items: [] });
          case "workflow.templates": return ok({ templates: [] });
          case "thread.list": return ok({ threads: thread ? [thread] : [] });
          case "thread.get": return ok({ thread, runs: [], messages: [], nodes: [], patches: [], attention_items: [] });
          case "thread.create":
            thread = {
              id: "thr", workspace_id: "ws", project_id: null, title: params.title,
              title_source: params.title_is_placeholder ? "placeholder" : "manual", mode: "calm",
              pinned: false, archived: false, active_run_id: null, active_run_epoch: 0, created_at: 1, updated_at: 1,
            };
            return ok(thread);
          case "run.start":
            request = params;
            return ok({ run: { id: "run" }, nodes: [] });
          case "thread.rename":
            rename = params;
            if (thread) thread = { ...thread, title: params.title, title_source: "manual" };
            return ok(thread);
          default: return ok({});
        }
      },
    } },
  });
  await app.waitFor("id:composer");
  await app.type("id:composer", draft);
  await app.waitUntil(() => app.enabled("id:send"));
  await app.press("id:send");
  await app.waitFor("id:session-1");
  expect(thread?.title_source).toBe("placeholder");
  expect(request?.title_input).toBe(draft);
  deliver = true;
  await app.waitFor(generated);
  await app.press("id:more-options");
  await app.press("id:more-rename");
  await app.clear("会话名称");
  await app.type("会话名称", renamed);
  await app.press("确认名称");
  await app.waitFor(renamed);
  expect(rename).toEqual({ thread_id: "thr", title: renamed });
}, 15000);
