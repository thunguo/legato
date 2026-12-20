import { open, test, expect } from "nsh/test";
import type {
  MemoryImportCandidate,
  MemoryItem,
  PushEvent,
  Workspace,
} from "./generated/protocol.ts";

function createMemoryMockDaemon() {
  const ws: Workspace = {
    id: "ws_legato",
    name: "legato",
    root_path: "/tmp/legato-repo",
    mode: "engineering",
    default_isolation: "worktree_cow",
    created_at: 1,
    updated_at: 1,
  };

  const now = Date.now();
  const items: MemoryItem[] = [
    {
      id: "mem_rule_1",
      scope: "workspace",
      workspace_id: "ws_legato",
      kind: "rule",
      storage: "shared_agents_md",
      state: "active",
      content_md: "使用 pnpm，不要使用 npm",
      source: { kind: "manual" },
      category: "rule",
      path_globs: [],
      anchor_files: [],
      freshness_state: "fresh",
      auto_mode: "manual",
      confidence: null,
      supersedes_memory_id: null,
      tags: [],
      last_used_at: now - 2 * 3600_000,
      use_count: 4,
      rev: 1,
      created_at: now - 86_400_000,
      updated_at: now - 3600_000,
    },
    {
      id: "mem_fact_1",
      scope: "workspace",
      workspace_id: "ws_legato",
      kind: "memory",
      storage: "local",
      state: "active",
      content_md: "测试命令 cargo test -p legato-daemon",
      source: { kind: "manual" },
      category: "general",
      path_globs: [],
      anchor_files: [],
      freshness_state: "fresh",
      auto_mode: "manual",
      confidence: null,
      supersedes_memory_id: null,
      tags: [],
      last_used_at: now - 3 * 86_400_000,
      use_count: 2,
      rev: 1,
      created_at: now - 4 * 86_400_000,
      updated_at: now - 3 * 86_400_000,
    },
    {
      id: "mem_personal_1",
      scope: "personal",
      workspace_id: null,
      kind: "rule",
      storage: "local",
      state: "active",
      content_md: "所有回复使用简洁中文",
      source: { kind: "manual" },
      category: "rule",
      path_globs: [],
      anchor_files: [],
      freshness_state: "fresh",
      auto_mode: "manual",
      confidence: null,
      supersedes_memory_id: null,
      tags: [],
      last_used_at: now - 600_000,
      use_count: 8,
      rev: 2,
      created_at: now - 5 * 86_400_000,
      updated_at: now - 600_000,
    },
    {
      id: "mem_suggested_1",
      scope: "workspace",
      workspace_id: "ws_legato",
      kind: "memory",
      storage: "local",
      state: "suggested",
      content_md: "本仓库改用 yarn 安装依赖",
      source: {
        kind: "agent_suggested",
        agent_id: "claude",
        run_id: "run_1",
        thread_id: "thr_1",
      },
      category: "general",
      path_globs: [],
      anchor_files: [],
      freshness_state: "fresh",
      auto_mode: "pending_confirm",
      confidence: null,
      supersedes_memory_id: null,
      tags: [],
      last_used_at: null,
      use_count: 0,
      rev: 1,
      created_at: now - 10_000,
      updated_at: now - 10_000,
    },
  ];

  const importCandidates: MemoryImportCandidate[] = [
    {
      id: "imp_1",
      scope: "workspace",
      kind: "rule",
      content_md: "提交前必须运行 scripts/check-ui.py",
      source_path: "/tmp/legato-repo/CLAUDE.md",
      source_label: "CLAUDE.md",
      already_imported: false,
    },
  ];

  const calls: { method: string; params: Record<string, unknown> }[] = [];
  let pushedHandoff = false;

  const ok = (data: unknown) => JSON.stringify({ ok: true, data });

  const modules = {
    "legato-native": {
      "Daemon.subscribe": () => JSON.stringify({ ok: true, data: { subscription_id: "sub_mem" } }),
      "Daemon.unsubscribe": () => JSON.stringify({ ok: true, data: { ok: true } }),
      "Daemon.nextEvent": () => {
        if (!pushedHandoff) {
          pushedHandoff = true;
          const push: PushEvent = {
            event: "handoff_prepared",
            data: {
              run_id: "run_1",
              thread_id: "thr_1",
              from_agent_id: null,
              to_agent_id: "claude",
              mode: "fresh",
              rules_count: 2,
              memory_ids: ["mem_rule_1", "mem_personal_1"],
              diff_files_count: 0,
              summary_preview: "Prepared fresh context for claude (2 memory items)",
              created_at: now - 15_000,
            },
          };
          return JSON.stringify({ ok: true, data: { closed: false, seq: 1, push } });
        }
        return JSON.stringify({ ok: true, data: { closed: true } });
      },
      "Daemon.call": (...rawArgs: unknown[]) => {
        const method = String(rawArgs[0] ?? "");
        const paramsJson = typeof rawArgs[1] === "string" ? rawArgs[1] : "";
        const params = paramsJson ? (JSON.parse(paramsJson) as Record<string, unknown>) : {};
        calls.push({ method, params });

        switch (method) {
          case "daemon.hello":
            return ok({
              daemon_version: "2.0.0",
              protocol_version: 2,
              status: {
                daemon_version: "2.0.0",
                protocol_version: 2,
                pid: 42,
                uptime_secs: 10,
                socket_path: "/tmp/legato.sock",
                ws_url: null,
                db_path: "/tmp/legato.db",
                active_runs: 0,
                pending_approvals: 0,
                unread_activity: 0,
                ready_agents: 2,
              },
            });
          case "workspace.list":
            return ok({ workspaces: [ws] });
          case "thread.list":
            return ok({
              threads: [
                {
                  id: "thr_1",
                  workspace_id: "ws_legato",
                  project_id: null,
                  title: "重构规则与记忆",
                  mode: "engineering",
                  pinned: false,
                  archived: false,
                  active_run_id: null,
                  created_at: now - 30_000,
                  updated_at: now - 10_000,
                },
              ],
            });
          case "thread.get":
            return ok({
              thread: {
                id: "thr_1",
                workspace_id: "ws_legato",
                project_id: null,
                title: "重构规则与记忆",
                mode: "engineering",
                pinned: false,
                archived: false,
                active_run_id: null,
                created_at: now - 30_000,
                updated_at: now - 10_000,
              },
              runs: [
                {
                  id: "run_1",
                  thread_id: "thr_1",
                  shape: "single",
                  status: "succeeded",
                  isolation_mode: "direct_snapshot",
                  prompt: "帮我检查构建脚本",
                  primary_agent_id: "claude",
                  workflow_def_id: null,
                  base_snapshot_id: null,
                  summary_md: "已检查完成，使用 pnpm。",
                  error_code: null,
                  error_detail: null,
                  started_at: now - 20_000,
                  finished_at: now - 10_000,
                  created_at: now - 20_000,
                  updated_at: now - 10_000,
                },
              ],
              nodes: [
                {
                  id: "node_1",
                  run_id: "run_1",
                  node_key: "primary",
                  kind: "agent",
                  label: "Primary",
                  agent_id: "claude",
                  model: "claude-sonnet-4-6",
                  status: "succeeded",
                  deps: [],
                  worktree_path: null,
                  input_text: "帮我检查构建脚本",
                  output_md: "已按要求使用 pnpm 检查构建脚本，全部通过。",
                  exit_code: 0,
                  tokens_in: 50,
                  tokens_out: 20,
                  cost_usd: 0,
                  error_code: null,
                  started_at: now - 20_000,
                  finished_at: now - 10_000,
                },
              ],
              messages: [
                {
                  id: "msg_1",
                  thread_id: "thr_1",
                  run_id: "run_1",
                  node_id: null,
                  role: "user",
                  agent_id: null,
                  content_md: "帮我检查构建脚本",
                  tag: null,
                  created_at: now - 20_000,
                },
                {
                  id: "msg_2",
                  thread_id: "thr_1",
                  run_id: "run_1",
                  node_id: "node_1",
                  role: "assistant",
                  agent_id: "claude",
                  content_md: "已按要求使用 pnpm 检查构建脚本，全部通过。",
                  tag: null,
                  created_at: now - 10_000,
                },
              ],
              patches: [],
              approvals: [],
            });
          case "agent.list":
          case "agent.probe":
            return ok({
              agents: [
                {
                  id: "claude",
                  display_name: "Claude Code",
                  binary_name: "claude",
                  availability: "ready",
                  version: "1.0.0",
                  auth_source: "official",
                  default_model: "claude-sonnet-4-6",
                  models: ["claude-sonnet-4-6"],
                  model_catalog: [],
                  reasoning_efforts: [],
                  auth_methods: [],
                  active_binding: { mode: "native_official" },
                  capabilities: {
                    streaming: true,
                    native_session_resume: true,
                    tool_permissions: true,
                    structured_diff: true,
                    vision: false,
                    cost_reporting: false,
                  },
                  install_hint: null,
                  login_hint: null,
                  diagnostics: null,
                },
              ],
            });
          case "agent.bindings":
            return ok({ bindings: [] });
          case "workflow.list":
            return ok({ workflows: [] });
          case "workflow.templates":
            return ok({ templates: [] });
          case "rule.list":
            return ok({ rules: [] });
          case "provider.presets":
            return ok({ presets: [] });
          case "provider.list":
            return ok({ providers: [], health: [] });
          case "routing.list":
            return ok({ groups: [] });
          case "gateway.status":
            return ok({
              running: true,
              listen_url: "http://127.0.0.1:43123",
              providers_count: 0,
              routing_groups_count: 0,
              health: [],
            });
          case "auto_routing.get":
            return ok({
              config: { default_slot: null, rules: [], failover_chain: [], failover_policy: "smart_tiered" },
              cooldowns: [],
              local_engines: [],
            });
          case "attention.list":
            return ok({ items: [], actionable_count: 0, unread_activity_count: 0, latest_seq: 1 });
          case "mcp.list":
            return ok({ servers: [], strict_harnesses: [] });
          case "skill.list":
            return ok({ skills: [], strict_harnesses: [] });
          case "memory.list": {
            const scope = params.scope as string | undefined;
            const wsId = params.workspace_id as string | undefined;
            const query = String(params.query ?? "").trim().toLowerCase();
            let list = items.filter((i) => i.state !== "archived");
            if (scope) list = list.filter((i) => i.scope === scope);
            if (wsId && scope === "workspace") list = list.filter((i) => i.workspace_id === wsId);
            if (query) list = list.filter((i) => i.content_md.toLowerCase().includes(query));
            return ok({
              items: list,
              global_rev: 5,
              rules_tokens_est: 42,
              rules_over_budget: false,
            });
          }
          case "memory.upsert": {
            const id = (params.id as string | undefined) || `mem_new_${items.length + 1}`;
            const existing = items.find((i) => i.id === id);
            if (existing) {
              existing.content_md = String(params.content_md ?? existing.content_md);
              existing.scope = (params.scope as "personal" | "workspace") ?? existing.scope;
              existing.kind = (params.kind as "rule" | "memory") ?? existing.kind;
              existing.rev += 1;
              existing.state = "active";
              return ok(existing);
            }
            const created: MemoryItem = {
              id,
              scope: (params.scope as "personal" | "workspace") ?? "workspace",
              workspace_id: (params.workspace_id as string | null) ?? null,
              kind: (params.kind as "rule" | "memory") ?? "rule",
              storage: (params.storage as "local" | "shared_agents_md") ?? "local",
              state: "active",
              content_md: String(params.content_md ?? ""),
              source: { kind: "manual" },
              category: "general",
              path_globs: [],
              anchor_files: [],
              freshness_state: "fresh",
              auto_mode: "manual",
              confidence: null,
              supersedes_memory_id: null,
              tags: [],
              last_used_at: null,
              use_count: 0,
              rev: 1,
              created_at: Date.now(),
              updated_at: Date.now(),
            };
            items.unshift(created);
            return ok(created);
          }
          case "memory.delete": {
            const target = items.find((i) => i.id === params.id);
            if (target) target.state = "archived";
            return ok({ deleted: Boolean(target), item: target ?? null });
          }
          case "memory.undo": {
            const target = items.find((i) => i.id === params.id);
            if (target) target.state = "active";
            return ok({ item: target ?? items[0], restored_from_archive: true });
          }
          case "memory.resolve_suggestion": {
            const target = items.find((i) => i.id === params.id);
            if (target) {
              target.state = params.accept ? "active" : "archived";
              if (params.replace_memory_id) {
                const old = items.find((i) => i.id === params.replace_memory_id);
                if (old) old.state = "archived";
              }
            }
            return ok(target ?? items[0]);
          }
          case "memory.import_scan":
            return ok({
              candidates: importCandidates,
              unimported_count: importCandidates.filter((c) => !c.already_imported).length,
            });
          case "memory.import_apply": {
            importCandidates.forEach((c) => {
              c.already_imported = true;
            });
            return ok({ imported: [items[0]], skipped: 0 });
          }
          case "memory.preview_injection":
            return ok({
              rules: items.filter((i) => i.state === "active" && i.kind === "rule"),
              memories: items.filter((i) => i.state === "active" && i.kind === "memory"),
              repo_docs: ["AGENTS.md", "CLAUDE.md"],
              rules_tokens_est: 42,
              memories_tokens_est: 20,
              rules_over_budget: false,
            });
          default:
            return ok({});
        }
      },
    },
  };

  return { modules, calls, items };
}

test("Redesigned Rules & Memory UI: MemoryUsageChip, Suggestion conflict bar, and unified MemoryPage", async () => {
  const mock = createMemoryMockDaemon();
  const app = await open("../App.tsx", {
    width: 1240,
    height: 820,
    platform: "macos",
    modules: mock.modules,
  });

  // 1. Open thread -> verify "用到 2 条记忆" chip & turn-bottom suggestion conflict bar
  await app.waitFor("id:session-1");
  await app.press("id:session-1");
  await app.waitFor("id:turn-memory-chip-1");
  expect(app.shows("id:turn-memory-chip-1")).toBe(true);

  // Open chip -> see both injected memories and toggle "本轮不用"
  await app.press("id:turn-memory-chip-1");
  await app.waitFor("id:turn-memory-popover-1");
  await app.waitFor("id:turn-memory-exclude-mem_rule_1");
  await app.press("id:turn-memory-exclude-mem_rule_1");

  // Verify agent suggestion bar appears below turn and passes replace_memory_id on conflict!
  await app.waitFor("id:memory-suggestion-mem_suggested_1");
  await app.press("id:suggestion-accept-ws-mem_suggested_1");
  await app.waitUntil(() =>
    mock.calls.some(
      (c) =>
        c.method === "memory.resolve_suggestion" &&
        c.params.id === "mem_suggested_1" &&
        c.params.accept === true &&
        c.params.replace_memory_id === "mem_rule_1",
    ),
  );

  // 2. Open unified Rules & Memory page from sidebar
  await app.waitFor("id:rules-memory");
  await app.press("id:rules-memory");
  await app.waitFor("id:memory-page");
  await app.waitFor("id:memory-scope-personal");
  await app.waitFor("id:memory-scope-workspace");

  // Verify first-run import banner & checklist
  await app.waitFor("id:memory-import-banner");
  await app.press("id:memory-import-review");
  await app.waitFor("id:memory-import-panel");
  await app.press("id:memory-import-confirm");
  await app.waitUntil(() => mock.calls.some((c) => c.method === "memory.import_apply"));

  // Switch to Personal -> verify Personal rule renders, delete + undo works!
  await app.press("id:memory-scope-personal");
  await app.waitFor("id:memory-row-mem_personal_1");
  await app.press("id:memory-delete-mem_personal_1");
  await app.waitFor("id:memory-undo-bar");
  await app.press("id:memory-undo-delete");
  await app.waitUntil(() =>
    mock.calls.some((c) => c.method === "memory.undo" && c.params.id === "mem_personal_1"),
  );

  // Open "+ 新建" inline form -> create new rule
  await app.press("id:memory-new");
  await app.waitFor("id:memory-create-form");
  await app.type("id:memory-form-content", "不要自动 git push");
  await app.press("id:memory-form-save");
  await app.waitUntil(() =>
    mock.calls.some(
      (c) =>
        c.method === "memory.upsert" &&
        String(c.params.content_md || "").includes("不要自动 git push"),
    ),
  );
}, 30000);
