import { open, test, expect } from "nsh/test";
import type {
  AttentionItem,
  AttentionMessage,
  PushEvent,
  ThreadLedger,
  Workspace,
} from "./generated/protocol.ts";

function makeWorkspace(id: string, name: string, root: string): Workspace {
  return {
    id,
    name,
    root_path: root,
    mode: "engineering",
    default_isolation: "worktree_cow",
    created_at: 1,
    updated_at: 1,
  };
}

function makePermissionItem(overrides: Partial<AttentionItem> = {}): AttentionItem {
  return {
    id: "attn_perm_1",
    kind: "permission",
    blocking: true,
    status: "pending",
    version: 1,
    workspace_id: "ws_1",
    workspace_name: "Legato",
    thread_id: "thr_1",
    thread_title: "Refactor auth middleware",
    run_id: "run_1",
    node_id: "node_1",
    agent_id: "claude",
    slot_key: "claude:official",
    slot_label: "Claude Code · 官方登录",
    group_key: "run_1",
    title: "Write src/auth.rs",
    original_input: "请重构鉴权中间件并补齐单测",
    question: "Claude Code 请求写入文件 src/auth.rs",
    consequence: "将在工作区写入 1 个文件",
    evidence_json: JSON.stringify({
      tool_name: "Write",
      file_path: "src/auth.rs",
      command: "write src/auth.rs",
    }),
    options: [
      { id: "allow", label: "允许这一次", description: null, action: "allow", high_impact: false },
      { id: "allow_similar", label: "本会话同类自动允许", description: null, action: "allow_similar", high_impact: false },
      { id: "deny", label: "拒绝", description: null, action: "deny", high_impact: false },
    ],
    decision: null,
    decided_by: null,
    delivery_state: "none",
    delivery_error: null,
    resolver_ref: null,
    expire_reason: null,
    summary: null,
    summary_state: "none",
    summary_error: null,
    messages: [],
    read_at: null,
    created_at: Date.now() - 30_000,
    updated_at: Date.now() - 30_000,
    ...overrides,
  };
}

function makeActivityItem(overrides: Partial<AttentionItem> = {}): AttentionItem {
  return {
    id: "attn_done_1",
    kind: "run_completed",
    blocking: false,
    status: "unread",
    version: 2,
    workspace_id: "ws_2",
    workspace_name: "Backend API",
    thread_id: "thr_2",
    thread_title: "Fix SQLite WAL lock",
    run_id: "run_2",
    node_id: "node_2",
    agent_id: "codex",
    slot_key: "codex:official",
    slot_label: "Codex CLI · 官方登录",
    group_key: null,
    title: "任务已完成",
    original_input: "排查并发写入 SQLITE_BUSY 并修复",
    question: "",
    consequence: "",
    evidence_json: "{}",
    options: [],
    decision: null,
    decided_by: null,
    delivery_state: "none",
    delivery_error: null,
    resolver_ref: null,
    expire_reason: null,
    summary: {
      headline: "已启用 busy_timeout 并补齐并发写测试",
      summary: "在连接初始化阶段设置 PRAGMA busy_timeout = 5000，并新增 8 线程并发写入测试全部通过。",
      outcome: "succeeded",
      next_steps: ["运行全量 cargo test --workspace", "验证重启恢复路径"],
      generated_by_agent: "codex",
      generated_by_slot: "Codex CLI · 官方登录",
    },
    summary_state: "ready",
    summary_error: null,
    messages: [],
    read_at: null,
    created_at: Date.now() - 15_000,
    updated_at: Date.now() - 15_000,
    ...overrides,
  };
}

function createMockDaemon(initialItems: AttentionItem[], opts?: {
  failFirstResolveConflict?: boolean;
  interrupted?: "single" | "dag" | "compare" | "fusion";
  failFirstInterruptionCheck?: boolean;
  ledgers?: Record<string, ThreadLedger>;
}) {
  const items = new Map<string, AttentionItem>(
    initialItems.map((i) => [i.id, JSON.parse(JSON.stringify(i)) as AttentionItem]),
  );
  const workspaces = [
    makeWorkspace("ws_1", "Legato", "/tmp/legato"),
    makeWorkspace("ws_2", "Backend API", "/tmp/backend"),
  ];
  const calls: { method: string; params: Record<string, unknown> }[] = [];
  const pushQueue: { seq: number; push: PushEvent }[] = [];
  let pushWaiter: ((frame: { closed: boolean; seq?: number; push?: PushEvent }) => void) | null = null;
  let seq = 10;
  let conflictThrown = false;
  let resumed = false;
  let checkFailed = false;
  const resumeShape = opts?.interrupted === "fusion" ? "single" : opts?.interrupted;
  const interruptedRun = {
    id: "run_2", thread_id: "thr_2", shape: resumeShape, status: "interrupted", run_epoch: 3,
    prompt: "Fix SQLite WAL lock", created_at: 10, updated_at: 20,
  };
  const interruptedNode = {
    id: "node_2", run_id: "run_2", node_key: opts?.interrupted === "fusion" ? "fusion_chef" : "main", kind: "agent", label: "Codex",
    agent_id: "codex", status: "interrupted", attempt_epoch: 5, deps: [], output_md: "",
  };

  const emit = (push: PushEvent) => {
    seq += 1;
    if (pushWaiter) {
      const fn = pushWaiter;
      pushWaiter = null;
      fn({ closed: false, seq, push });
    } else {
      pushQueue.push({ seq, push });
    }
  };

  const modules = {
    "legato-native": {
      "Daemon.subscribe": () =>
        JSON.stringify({ ok: true, data: { subscription_id: "sub_test" } }),
      "Daemon.unsubscribe": () => JSON.stringify({ ok: true, data: { ok: true } }),
      "Daemon.nextEvent": () =>
        JSON.stringify({ ok: true, data: { closed: true } }),
      "Daemon.call": (...rawArgs: unknown[]) => {
        const method = String(rawArgs[0] ?? "");
        const paramsJson = typeof rawArgs[1] === "string" ? rawArgs[1] : "";
        const params = paramsJson ? (JSON.parse(paramsJson) as Record<string, unknown>) : {};
        calls.push({ method, params });

        const ok = (data: unknown) => JSON.stringify({ ok: true, data });
        const err = (code: string, detail: string) =>
          JSON.stringify({ ok: false, error: { code, jsonrpc_code: -32000, detail } });

        const statusObj = {
          daemon_version: "2.0.0-test",
          protocol_version: 2,
          pid: 4242,
          socket_path: "/tmp/test.sock",
          db_path: "/tmp/test.db",
          ready_agents: 2,
          active_runs: 1,
          latest_event_seq: seq,
        };
        const agentsList = [
          {
            id: "claude",
            display_name: "Claude Code",
            binary_name: "claude",
            availability: "ready",
            version: "2.1.328",
            auth_source: "subscription",
            default_model: "claude-sonnet-4-6",
            models: ["claude-sonnet-4-6"],
            model_catalog: [
              {
                id: "claude-sonnet-4-6",
                label: "Claude Sonnet 4.6",
                is_default: true,
                efforts: ["medium", "high"],
                default_effort: "medium",
                context_window: 200000,
              },
            ],
            reasoning_efforts: ["medium", "high"],
            auth_methods: [],
            active_binding: { kind: "native_official" },
            capabilities: {
              streaming: true,
              native_session_resume: true,
              tool_permissions: true,
              structured_diff: true,
              vision: true,
              cost_reporting: true,
            },
            install_hint: null,
            login_hint: null,
            diagnostics: null,
          },
          {
            id: "pi",
            display_name: "Pi",
            binary_name: "pi",
            availability: "ready",
            version: "1.10.0",
            auth_source: "api_key",
            default_model: "default",
            models: ["default"],
            model_catalog: [
              {
                id: "default",
                label: "Default",
                is_default: true,
                efforts: [],
                default_effort: null,
                context_window: 128000,
              },
            ],
            reasoning_efforts: [],
            auth_methods: [],
            active_binding: { kind: "native_official" },
            capabilities: {
              streaming: true,
              native_session_resume: true,
              tool_permissions: false,
              structured_diff: false,
              vision: false,
              cost_reporting: false,
            },
            install_hint: null,
            login_hint: null,
            diagnostics: null,
          },
        ];
        const allThreads = [
          {
            id: "thr_1",
            workspace_id: "ws_1",
            project_id: null,
            title: "Refactor auth middleware",
            mode: "engineering",
            active_run_id: "run_1",
            archived: false,
            last_agent_id: "claude",
            created_at: 1,
            updated_at: 100,
          },
          {
            id: "thr_2",
            workspace_id: "ws_2",
            project_id: null,
            title: "Fix SQLite WAL lock",
            mode: "engineering",
            active_run_id: null,
            archived: false,
            last_agent_id: "codex",
            created_at: 1,
            updated_at: 90,
          },
        ];

        switch (method) {
          case "daemon.hello":
            return ok({ status: statusObj, protocol_version: 2, server_time: Date.now() });
          case "daemon.status":
            return ok(statusObj);
          case "workspace.list":
            return ok({ workspaces });
          case "agent.list":
          case "agent.probe":
            return ok({ agents: agentsList });
          case "thread.list": {
            const wsId = params.workspace_id ? String(params.workspace_id) : null;
            return ok({
              threads: wsId ? allThreads.filter((t) => t.workspace_id === wsId) : allThreads,
            });
          }
          case "run.resume": {
            if (resumeShape === "single" && calls.filter((c) => c.method === method).length === 1) {
              return err("CONFLICT", "thread busy or no saved attempts");
            }
            resumed = true;
            return ok({
              run: { ...interruptedRun, status: "queued", run_epoch: 4, updated_at: 30 },
              nodes: [{ ...interruptedNode, status: "pending", attempt_epoch: 6 }],
            });
          }
          case "thread.ledger_get":
            return ok({ ledger: opts?.ledgers?.[String(params.thread_id)] ?? null });
          case "thread.get": {
            const tid = String(params.thread_id || "thr_1");
            const isOne = tid === "thr_1";
            if (!isOne && opts?.failFirstInterruptionCheck && !checkFailed) {
              checkFailed = true;
              return err("UNAVAILABLE", "Snapshot unavailable");
            }
            // Replay stale snapshots after acceptance. The resume result must take precedence.
            if (!isOne && resumeShape) {
              return ok({
                thread: allThreads[1], messages: [], patches: [],
                runs: [interruptedRun], nodes: [interruptedNode],
              });
            }
            return ok({
              thread: allThreads.find((t) => t.id === tid) ?? allThreads[0],
              messages: [
                {
                  id: "m1",
                  thread_id: tid,
                  run_id: isOne ? "run_1" : "run_2",
                  node_id: null,
                  role: "user",
                  agent_id: null,
                  content_md: isOne ? "请重构鉴权中间件并补齐单测" : "排查并发写入 SQLITE_BUSY 并修复",
                  tag: null,
                  created_at: 10,
                },
                ...(isOne
                  ? [
                      {
                        id: "m_fq",
                        thread_id: tid,
                        run_id: "run_1",
                        node_id: null,
                        role: "user",
                        agent_id: null,
                        content_md: "这个改动会影响现有 cookie 吗？",
                        tag: "followup_question",
                        created_at: 12,
                      },
                      {
                        id: "m_fa",
                        thread_id: tid,
                        run_id: "run_1",
                        node_id: null,
                        role: "assistant",
                        agent_id: "claude",
                        content_md: "不会，原有 SessionCookie 解析保持向后兼容。",
                        tag: "followup_answer",
                        created_at: 13,
                      },
                    ]
                  : []),
              ],
              runs: [
                {
                  id: isOne ? "run_1" : "run_2",
                  thread_id: tid,
                  workspace_id: isOne ? "ws_1" : "ws_2",
                  shape: "single",
                  isolation: "worktree_cow",
                  status: isOne ? "waiting_approval" : "succeeded",
                  prompt: isOne ? "请重构鉴权中间件并补齐单测" : "排查并发写入 SQLITE_BUSY 并修复",
                  created_at: 10,
                  finished_at: isOne ? null : 20,
                },
              ],
              nodes: [
                {
                  id: isOne ? "node_1" : "node_2",
                  run_id: isOne ? "run_1" : "run_2",
                  node_key: "main",
                  kind: "agent",
                  label: isOne ? "Claude Code" : "Codex",
                  agent_id: isOne ? "claude" : "codex",
                  model: "claude-sonnet-4-6",
                  status: isOne ? "waiting_approval" : "succeeded",
                  deps: [],
                  worktree_path: null,
                  input_text: "",
                  output_md: isOne ? "" : "Fixed WAL lock.",
                  exit_code: isOne ? null : 0,
                  tokens_in: 100,
                  tokens_out: 40,
                  cost_usd: 0,
                  error_code: null,
                  started_at: 10,
                  finished_at: isOne ? null : 20,
                },
              ],
              patches: [],
            });
          }
          case "attention.list": {
            const list = [...items.values()];
            const actionable_count = list.filter(
              (i) => i.blocking && (i.status === "pending" || i.status === "needs_redo"),
            ).length;
            const unread_activity_count = list.filter(
              (i) => !i.blocking && i.read_at == null,
            ).length;
            return ok({
              items: list,
              actionable_count,
              unread_activity_count,
              latest_seq: seq,
            });
          }
          case "attention.get": {
            const item = items.get(String(params.item_id || ""));
            return item ? ok(item) : err("NOT_FOUND", "missing item");
          }
          case "attention.ask": {
            const item = items.get(String(params.item_id || ""));
            if (!item) return err("NOT_FOUND", "missing item");
            const msg: AttentionMessage = {
              id: `amsg_${Date.now()}`,
              item_id: item.id,
              question: String(params.question || ""),
              responder_agent_id: item.agent_id,
              responder_slot_key: item.slot_key,
              mode: "bypass",
              status: "answered",
              answer_md: "只修改 src/auth.rs，不影响公开路由接口。",
              bypass_run_id: "run_bypass_1",
              client_request_id: String(params.client_request_id || "ask_1"),
              created_at: Date.now(),
              answered_at: Date.now(),
            };
            const updated: AttentionItem = {
              ...item,
              messages: [...item.messages, msg],
              updated_at: Date.now(),
            };
            items.set(item.id, updated);
            emit({ event: "attention_message_added", data: msg });
            emit({ event: "attention_changed", data: updated });
            return ok({ item: updated, message: msg, mode: "bypass" });
          }
          case "attention.resolve": {
            const item = items.get(String(params.item_id || ""));
            if (!item) return err("NOT_FOUND", "missing item");
            if (opts?.failFirstResolveConflict && !conflictThrown) {
              conflictThrown = true;
              const bumped: AttentionItem = { ...item, version: item.version + 1 };
              items.set(item.id, bumped);
              return err("CONFLICT", "version mismatch: expected 1, got 2");
            }
            const updated: AttentionItem = {
              ...item,
              status: "resolved",
              version: item.version + 1,
              delivery_state: "delivered",
              decision: {
                action: params.action as AttentionItem["decision"] extends { action: infer A } | null ? A : never,
                selected_option_ids: (params.selected_option_ids as string[]) || [],
                answer_text: (params.answer_text as string | null) ?? null,
                note: (params.note as string | null) ?? null,
                note_delivery: params.note ? "inline_with_response" : "none",
                client_request_id: String(params.client_request_id || ""),
              },
              updated_at: Date.now(),
            };
            items.set(item.id, updated);
            emit({ event: "attention_changed", data: updated });
            return ok({
              item: updated,
              applied_count: 1,
              note_delivery: params.note ? "inline_with_response" : "none",
            });
          }
          case "attention.mark_read": {
            const ids = (params.item_ids as string[]) || [];
            for (const id of ids) {
              const found = items.get(id);
              if (found && found.read_at == null) {
                const updated = { ...found, status: "read" as const, read_at: Date.now() };
                items.set(id, updated);
                emit({ event: "attention_changed", data: updated });
              }
            }
            return ok({ updated: ids.length });
          }
          case "attention.retry_summary": {
            const item = items.get(String(params.item_id || ""));
            if (!item) return err("NOT_FOUND", "missing item");
            const updated: AttentionItem = {
              ...item,
              summary_state: "ready",
              summary_error: null,
              summary: {
                headline: "重试后生成的模型摘要",
                summary: "由备用槽位成功补全结构化摘要。",
                outcome: "succeeded",
                next_steps: ["检查构建产物"],
                generated_by_agent: "codex",
                generated_by_slot: "Codex CLI · 官方登录",
              },
              updated_at: Date.now(),
            };
            items.set(item.id, updated);
            emit({ event: "attention_changed", data: updated });
            return ok(updated);
          }
          case "events.replay":
            return ok({ events: [], latest_seq: seq, needs_snapshot: false });
          case "workflow.templates":
            return ok({ templates: [] });
          case "memory.list":
            return ok({ items: [] });
          case "rule.list":
            return ok({ rules: [] });
          case "provider.list":
            return ok({ providers: [], routing_groups: [] });
          case "gateway.status":
            return ok({ running: true, listen_addr: "127.0.0.1:43123", port: 43123, providers_count: 0, routing_groups_count: 0 });
          case "auto_routing.get":
            return ok({ config: { default_slot: null, rules: [], failover_chain: [], failover_policy: "safe_auto" }, cooldowns: [] });
          default:
            return ok({});
        }
      },
    },
  };

  return { modules, calls, emit, items, resumed: () => resumed };
}

test("Inbox and session overview show only the selected thread’s blocker and acceptance criteria", async () => {
  const ledger: ThreadLedger = {
    thread_id: "thr_1", rev: 3, goal_md: "Review authentication", created_at: 1,
    blocked_reason: "Waiting for staging access", acceptance_criteria: ["Keep cookies valid", " ", "Test expired sessions"],
    decisions: [], constraints: [], verified_anchors: [], changes_digest: [], open_questions: [],
  };
  const mock = createMockDaemon([makePermissionItem(), makeActivityItem()], { ledgers: { thr_1: ledger } });
  const app = await open("../App.tsx", { width: 1240, height: 820, platform: "macos", modules: mock.modules });
  await app.waitFor("id:nav-inbox");
  await app.press("id:nav-inbox");
  await app.waitFor("id:inbox-ledger-perm-group:run_1-criteria");
  await app.waitFor("id:attention-ledger-attn_perm_1-blocked");
  await app.waitFor("2. Test expired sessions");
  expect(mock.calls.filter(c => c.method === "thread.ledger_get" && c.params.thread_id === "thr_1").length).toBe(1);
  await app.press("id:inbox-tab-activity");
  await app.waitFor("id:attention-detail-attn_done_1");
  await app.waitUntil(() => mock.calls.some(c => c.method === "thread.ledger_get" && c.params.thread_id === "thr_2"));
  expect(app.shows("id:attention-ledger-attn_done_1")).toBe(false);
  expect(app.shows("2. Test expired sessions")).toBe(false);
  await app.press("id:session-1");
  await app.waitFor("id:overview-panel");
  await app.press("id:overview-panel");
  await app.waitFor("id:overview-ledger-blocked");
  await app.waitFor("id:overview-ledger-criteria");
  await app.waitFor("2. Test expired sessions");
}, 20000);

test("Inbox separates actionable badge from activity, handles follow-up ask, conflict draft preservation, resolve, and jump-back", async () => {
  const perm = makePermissionItem();
  const done = makeActivityItem();
  const failedSummary = makeActivityItem({
    id: "attn_fail_sum",
    thread_id: "thr_2",
    title: "构建检查完成",
    summary: null,
    summary_state: "failed",
    summary_error: "all slots rate-limited",
    created_at: Date.now() - 5_000,
  });

  const mock = createMockDaemon([perm, done, failedSummary], { failFirstResolveConflict: true });
  const app = await open("../App.tsx", {
    width: 1240,
    height: 820,
    platform: "macos",
    modules: mock.modules,
  });

  // 1. Open Inbox from sidebar
  await app.waitFor("id:nav-inbox");
  await app.press("id:nav-inbox");
  await app.waitFor("id:inbox-root");
  await app.waitFor("id:attention-detail-attn_perm_1");

  // 2. Ask a read-only follow-up question right inside the Inbox detail view
  await app.waitFor("id:attention-ask-input");
  await app.type("id:attention-ask-input", "会改公开接口吗？");
  await app.press("id:attention-ask-submit");
  await app.waitUntil(() => mock.calls.some((c) => c.method === "attention.ask"));
  const askCall = mock.calls.find((c) => c.method === "attention.ask")!;
  expect(askCall.params.item_id).toBe("attn_perm_1");
  expect(askCall.params.question).toBe("会改公开接口吗？");
  expect(typeof askCall.params.client_request_id).toBe("string");

  // 3. Type supplementary note, trigger version conflict on first Allow, verify note draft is preserved!
  await app.waitFor("id:attention-note-input");
  await app.type("id:attention-note-input", "仅改内部实现");
  await app.press("id:attention-allow");
  await app.waitUntil(() => mock.calls.filter((c) => c.method === "attention.resolve").length === 1);
  // Draft MUST remain intact after conflict
  expect(app.value("id:attention-note-input")).toBe("仅改内部实现");

  // 4. Refresh & re-submit Allow with explicit typed action + supplementary note
  await app.press("id:attention-allow");
  await app.waitUntil(() => mock.calls.filter((c) => c.method === "attention.resolve").length === 2);
  const secondResolve = mock.calls.filter((c) => c.method === "attention.resolve")[1]!;
  expect(secondResolve.params.action).toBe("allow");
  expect(secondResolve.params.note).toBe("仅改内部实现");
  expect(typeof secondResolve.params.client_request_id).toBe("string");

  // 5. Switch to Activity tab (`动态`), verify mark_read fires and Retry Summary works on failed summary
  await app.press("id:inbox-tab-activity");
  await app.waitFor("id:inbox-row-attn_fail_sum");
  await app.press("id:inbox-row-attn_fail_sum");
  await app.waitFor("id:attention-retry-summary");
  await app.press("id:attention-retry-summary");
  await app.waitUntil(() => mock.calls.some((c) => c.method === "attention.retry_summary"));
  await app.waitUntil(() => mock.calls.some((c) => c.method === "attention.mark_read"));

  // 6. Jump back to original thread via「回到原会话」and verify target turn highlight & follow-up messages
  await app.press("id:inbox-tab-actionable");
  await app.press("id:inbox-toggle-history");
  await app.waitFor("id:inbox-row-attn_perm_1");
  await app.press("id:inbox-row-attn_perm_1");
  await app.waitFor("id:attention-jump-source");
  await app.press("id:attention-jump-source");
  await app.waitFor("id:turn-located-1");
  expect(app.shows("id:turn-located-1")).toBe(true);
}, 25000);

for (const [kind, offered, allowed] of [
  ["mcp_tool_approval", false, false], ["mcp_tool_approval", true, true], ["permission", false, true],
] as const) {
  test(`Allow Similar in thread, Inbox and shortcuts (${kind}, offered=${offered})`, async () => {
    const item = makePermissionItem({ kind });
    if (!offered) item.options = item.options.filter(option => option.id !== "allow_similar");
    const mock = createMockDaemon([item]);
    const app = await open("../App.tsx", { width: 1240, height: 820, platform: "macos", modules: mock.modules });
    await app.waitFor("id:session-1");
    await app.press("id:session-1");
    await app.waitFor(`id:inline-attention-${item.id}`);
    expect(app.shows(`id:inline-allow-similar-${item.id}`)).toBe(allowed);
    await app.press("id:nav-inbox");
    await app.waitFor("id:attention-allow");
    expect(app.shows("id:attention-allow-similar")).toBe(allowed);
    await app.keyboard.press("mod+shift+enter");
    if (!allowed) await app.press("id:attention-allow");
    const decisions = () => mock.calls.filter(c => c.method === "attention.resolve");
    await app.waitUntil(() => decisions().length > 0);
    expect(decisions().map(c => c.params.action)).toEqual([allowed ? "allow_similar" : "allow"]);
  }, 20000);
}

for (const [choice, action, selector] of [
  ["force_merge", "allow", "confirm"], ["ai_repair", "answer", "repair"], ["cancel", "deny", "cancel"],
] as const) {
  test(`Merge verification gate sends only the selected decision (${choice})`, async () => {
    const gate = makePermissionItem({
      kind: "human_gate", id: "failed_merge", title: "Merge verification failed",
      evidence_json: JSON.stringify({ kind: "merge_verification_failed", log: "cargo check failed" }),
      options: [
        { id: "force_merge", action: "allow", high_impact: true, label: "Force", description: null },
        { id: "ai_repair", action: "answer", high_impact: false, label: "Repair", description: null },
        { id: "cancel", action: "deny", high_impact: false, label: "Cancel", description: null },
      ],
    });
    const mock = createMockDaemon([gate]);
    const calls = () => mock.calls.filter(c => c.method === "attention.resolve");
    const app = await open("../App.tsx", { width: 1240, height: 820, platform: "macos", modules: mock.modules });
    await app.waitFor("id:nav-inbox");
    await app.press("id:nav-inbox");
    await app.waitFor("id:merge-gate-log");
    expect(app.shows("id:attention-allow")).toBe(false);
    expect(app.shows("id:attention-exit-plan-modes")).toBe(false);
    if (choice === "force_merge") {
      await app.keyboard.press("r");
      await app.press("id:merge-gate-force");
      await app.waitFor("id:merge-gate-back");
      await app.press("id:merge-gate-back");
      await app.waitUntil(() => !app.shows("id:merge-gate-confirm"));
      expect(calls().length).toBe(0);
      await app.press("id:merge-gate-force");
    }
    await app.waitFor("id:merge-gate-" + selector);
    await app.press("id:merge-gate-" + selector);
    await app.waitUntil(() => calls().length > 0);
    expect(calls().length).toBe(1);
    expect(calls()[0]!.params.action).toBe(action);
    expect(calls()[0]!.params.selected_option_ids).toEqual([choice]);
    expect(calls()[0]!.params.exit_plan_action).toBe(undefined);
  }, 20000);
}

test("An unopened thread must still be interrupted after retrying its status check", async () => {
  const item = makeActivityItem({
    id: "old-notice", kind: "run_interrupted", resolver_ref: "3", node_id: null,
    title: "运行已中断", summary: null, summary_state: "none",
  });
  const mock = createMockDaemon([item], { failFirstInterruptionCheck: true });
  const app = await open("../App.tsx", { width: 1240, height: 820, platform: "macos", modules: mock.modules });
  await app.waitFor("id:nav-inbox");
  await app.press("id:nav-inbox");
  await app.waitFor("id:inbox-tab-activity");
  await app.press("id:inbox-tab-activity");
  await app.waitFor("id:resume-check-run_2");
  expect(app.shows("id:attention-resume-run_2")).toBe(false);
  await app.press("id:resume-check-run_2");
  await app.waitUntil(() => !app.shows("id:inbox-row-old-notice"));
  expect(mock.calls.some((c) => c.method === "run.resume")).toBe(false);
}, 20000);

test("An interrupted fusion cannot be resumed as a normal chat turn", async () => {
  const mock = createMockDaemon([makeActivityItem()], { interrupted: "fusion" });
  const app = await open("../App.tsx", { width: 1240, height: 820, platform: "macos", modules: mock.modules });
  for (const id of ["nav-inbox", "inbox-tab-activity", "attention-jump-source"]) {
    await app.waitFor("id:" + id);
    await app.press("id:" + id);
  }
  await app.waitFor("id:turn-interrupted-run_2");
  expect(app.shows("id:turn-resume-run_2")).toBe(false);
  expect(mock.calls.some(c => c.method === "run.resume")).toBe(false);
}, 20000);

for (const shape of ["single", "dag", "compare"] as const) {
  test(`Interrupted ${shape} resumes in place and retires its stale activity`, async () => {
    const item = makeActivityItem({
      id: "interruption", kind: "run_interrupted", resolver_ref: "3", node_id: null,
      title: "运行已中断", summary: null, summary_state: "none",
    });
    const mock = createMockDaemon([item], { interrupted: shape });
    const app = await open("../App.tsx", { width: 1240, height: 820, platform: "macos", modules: mock.modules });
    const calls = () => mock.calls.filter((c) => c.method === "run.resume");
    await app.waitFor("id:nav-inbox");
    await app.press("id:nav-inbox");
    await app.waitFor("id:inbox-tab-activity");
    expect(app.shows("id:inbox-row-interruption")).toBe(false);
    await app.press("id:inbox-tab-activity");
    await app.waitFor("id:attention-resume-run_2");
    expect(app.shows("id:attention-allow")).toBe(false);
    expect(calls().length).toBe(0);
    if (shape === "single") {
      await app.press("id:attention-resume-run_2");
      await app.waitFor("id:resume-error-run_2");
      expect(app.texts().some(text => text.includes("会话正忙") || text.includes("session is busy"))).toBe(true);
      expect(mock.items.get(item.id)?.status).toBe("read");
      await app.press("id:attention-resume-run_2");
    } else {
      await app.press("id:attention-jump-source");
      await app.waitFor("id:turn-resume-run_2");
      await app.press("id:turn-resume-run_2");
      await app.waitUntil(() => !app.shows("id:turn-resume-run_2"));
      await app.press("id:nav-inbox");
      await app.waitFor("id:inbox-tab-activity");
      await app.press("id:inbox-tab-activity");
    }
    await app.waitUntil(() => mock.resumed() && !app.shows("id:inbox-row-interruption"));
    expect(calls().length).toBe(shape === "single" ? 2 : 1);
    expect(calls()[0]!.params).toEqual({ run_id: "run_2" });
    expect(mock.calls.some((c) => c.method === "attention.resolve" || c.method === "run.start")).toBe(false);
  }, 20000);
}
