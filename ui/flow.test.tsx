import { open, test, expect } from "nsh/test";
import { serializeWorkflowYaml, workflowDraft } from "./canvasLogic";
import type {
  DiscussionRoom,
  ExternalSideEffect,
  NodeArtifact,
  Patch,
  QueuedThreadMessage,
  RoomMessage,
  ThreadSnapshot,
  WorkflowDef,
  WorkflowValidateResult,
  Workspace,
  WorktreeLeaseRecord,
} from "./generated/protocol.ts";

function createFourShapeMockDaemon(previewFailure?: "stale" | "offline") {
  const ws: Workspace = {
    id: "ws_flow",
    name: "legato-flow",
    root_path: "/tmp/legato-flow",
    mode: "engineering",
    default_isolation: "worktree_cow",
    created_at: 1,
    updated_at: 1,
  };

  const now = Date.now();
  const calls: { method: string; params: Record<string, unknown> }[] = [];

  const room1: DiscussionRoom = {
    id: "room_1",
    thread_id: "thr_flow",
    run_id: "run_disc",
    moderator_agent_id: "claude",
    participants: ["claude", "codex"],
    topic: "隔离锁边界与状态一致性设计",
    source_patch_id: null,
    parked_compare_run_id: null,
    claims_board: {
      entries: [
        {
          id: "c1",
          text: "锁粒度应限定在内存状态表，避免跨 await 持有",
          status: "consensus",
          proponent_agent_id: "claude",
          evidence_refs: ["src/auth.rs:12"],
          round_count: 1,
        },
        {
          id: "c2",
          text: "热更新是否允许强制中断执行中的审批节点",
          status: "active_dispute",
          proponent_agent_id: "codex",
          evidence_refs: ["src/auth.rs:42"],
          round_count: 2,
        },
      ],
    },
    decision_packet: {
      summary_md: "两位执行者一致同意采用细粒度非阻塞锁，仅在热升级宽限期策略上有权衡待你拍板。",
      consensus: ["细粒度锁不跨 await 持有"],
      open_tradeoffs: [
        {
          id: "tr_grace",
          question: "热升级时对运行中的长任务采取哪种策略？",
          options: [
            {
              id: "opt_drain",
              label: "优雅等待完成",
              agent_id: "claude",
              evidence: "src/auth.rs:12",
              cost: "升级耗时最多增加 10s",
            },
            {
              id: "opt_fast",
              label: "立即接管并重连",
              agent_id: "codex",
              evidence: "src/auth.rs:42",
              cost: "需客户端补发事件",
            },
          ],
          chosen_option_id: null,
        },
      ],
      rejected_pitfalls: ["禁止在 MutexGuard 内调用异步网络 I/O"],
      evidence_anchors: ["src/auth.rs:12", "src/auth.rs:42"],
      recommended_next_action: "implement",
    },
    status: "awaiting_decision",
    round_count: 2,
    created_at: now - 12_000,
    updated_at: now - 8_000,
  };

  const roomMessages: RoomMessage[] = [
    {
      id: "rmsg_1",
      room_id: "room_1",
      seq: 1,
      sender_kind: "moderator",
      agent_id: "claude",
      reply_to_msg_id: null,
      evidence_refs: ["src/auth.rs:12"],
      reaction_kind: "open",
      content_md: "建议采用非阻塞读写锁并在 await 前立即释放守卫。",
      created_at: now - 11_000,
    },
    {
      id: "rmsg_2",
      room_id: "room_1",
      seq: 2,
      sender_kind: "participant",
      agent_id: "codex",
      reply_to_msg_id: "rmsg_1",
      evidence_refs: ["src/auth.rs:42"],
      reaction_kind: "rebuttal",
      content_md: "同意锁边界方案；但热升级时需要明确长任务的宽限期上限。",
      created_at: now - 9_000,
    },
  ];

  const leases: WorktreeLeaseRecord[] = [
    {
      id: "wt_cand_a",
      thread_id: "thr_flow",
      run_id: "run_cmp",
      node_id: "node_cmp_a",
      repo_root: "/tmp/legato-flow",
      worktree_path: "/tmp/legato-wt-a",
      base_ref: "HEAD",
      base_snapshot_id: "snap_1",
      status: "awaiting_decision",
      lease_epoch: 1,
      verify_status: "passed",
      verify_command: "cargo check --quiet",
      verify_log: "$ cargo check --quiet\n[exit_code=0]",
      strategy_summary: "修改 1 个文件（+14/-2）：采用最小改动方案保持接口兼容",
      created_at: now - 7_000,
      updated_at: now - 5_000,
    },
    {
      id: "wt_cand_b",
      thread_id: "thr_flow",
      run_id: "run_cmp",
      node_id: "node_cmp_b",
      repo_root: "/tmp/legato-flow",
      worktree_path: "/tmp/legato-wt-b",
      base_ref: "HEAD",
      base_snapshot_id: "snap_1",
      status: "awaiting_decision",
      lease_epoch: 1,
      verify_status: "pending",
      verify_command: "cargo check --quiet",
      verify_log: null,
      strategy_summary: "修改 1 个文件（+22/-6）：重构鉴权校验逻辑并增加单元测试",
      created_at: now - 7_000,
      updated_at: now - 5_000,
    },
  ];

  const patches: Patch[] = [
    {
      id: "patch_cmp_a",
      run_id: "run_cmp",
      node_id: "node_cmp_a",
      thread_id: "thr_flow",
      title: "Candidate A · claude",
      summary: "最小改动方案 (+14/-2)",
      base_ref: "HEAD",
      target_branch: null,
      worktree_path: "/tmp/legato-wt-a",
      diff_blob_hash: "hash_a",
      files_changed: [{ path: "src/auth.rs", additions: 14, deletions: 2, status: "modified" }],
      verification_status: "passed",
      verification_log: "ok",
      apply_status: "draft",
      created_at: now - 6_000,
      updated_at: now - 5_000,
    },
    {
      id: "patch_cmp_b",
      run_id: "run_cmp",
      node_id: "node_cmp_b",
      thread_id: "thr_flow",
      title: "Candidate B · codex",
      summary: "重构鉴权与测试 (+22/-6)",
      base_ref: "HEAD",
      target_branch: null,
      worktree_path: "/tmp/legato-wt-b",
      diff_blob_hash: "hash_b",
      files_changed: [{ path: "src/auth.rs", additions: 22, deletions: 6, status: "modified" }],
      verification_status: "pending",
      verification_log: null,
      apply_status: "draft",
      created_at: now - 6_000,
      updated_at: now - 5_000,
    },
  ];

  const queuedMessages: QueuedThreadMessage[] = [
    {
      id: "qmsg_1",
      board_enabled: false,
      thread_id: "thr_flow",
      prompt: "顺手补一下空 token 的边界测试",
      agents: [{ agent_id: "claude" }],
      references: [],
      status: "queued",
      created_at: now - 2_000,
      updated_at: now - 2_000,
    },
  ];

  const artifacts: NodeArtifact[] = [];
  const plans = new Map<string, WorkflowDef>();

  function externalAction(op: string, summary: string, status: ExternalSideEffect["status"]): ExternalSideEffect {
    return {
      idempotency_key: `run_single:node_single:e1:${op}:1`,
      run_id: "run_single", node_id: "node_single", attempt_epoch: 1, op, call_seq: 1,
      summary, status, created_at: now - 500, finished_at: status === "completed" ? now : null,
    };
  }
  const pushed = externalAction("git.push", "git push origin review", "completed");
  const pending = externalAction("forge.create_pr", "Create PR #8", "pending");
  const uncertain = externalAction("mcp.write", "Update issue #12", "unknown");
  const ok = (data: unknown) => JSON.stringify({ ok: true, data });
  let pushedSeq = 0;

  const modules = {
    "legato-native": {
      "Daemon.subscribe": () => ok({ subscription_id: "sub_flow" }),
      "Daemon.unsubscribe": () => ok({ ok: true }),
      "Daemon.nextEvent": () => {
        if (pushedSeq === 0) {
          pushedSeq = 1;
          return ok({
            closed: false,
            seq: 1,
            push: {
              event: "run_activity",
              data: {
                id: "act_1",
                run_id: "run_single",
                node_id: "node_single",
                thread_id: "thr_flow",
                agent_id: "claude",
                kind: "tool_finished",
                label: "Read src/auth.rs",
                detail: null,
                path: "src/auth.rs",
                command: null,
                status: "ok",
                duration_ms: 14,
                additions: null,
                deletions: null,
                created_at: now - 22_000,
              },
            },
          });
        }
        if (pushedSeq === 1) {
          pushedSeq = 2;
          return ok({
            closed: false,
            seq: 2,
            push: {
              event: "memory_auto_saved",
              data: {
                id: "mem_auto_1",
                scope: "personal",
                workspace_id: null,
                kind: "memory",
                storage: "local",
                state: "active",
                content_md: "重构核心架构前默认开启多模型讨论室",
                source: {
                  kind: "auto_extracted",
                  run_id: "run_single",
                  thread_id: "thr_flow",
                  shape: "single",
                },
                category: "orchestration_pref",
                path_globs: [],
                anchor_files: [],
                freshness_state: "fresh",
                auto_mode: "auto_active",
                confidence: 0.9,
                supersedes_memory_id: null,
                tags: ["discuss", "architecture"],
                last_used_at: null,
                use_count: 0,
                rev: 1,
                created_at: now - 1_000,
                updated_at: now - 1_000,
              },
            },
          });
        }
        return ok({ closed: true });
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
                pid: 9999,
                uptime_secs: 10,
                socket_path: "/tmp/mock.sock",
                ws_url: null,
                db_path: "/tmp/mock.db",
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
                  id: "thr_flow",
                  workspace_id: "ws_flow",
                  project_id: null,
                  title: "四态心流端到端验证",
                  mode: "engineering",
                  active_run_id: null,
                  archived: false,
                  created_at: now - 30_000,
                  updated_at: now,
                },
              ],
            });
          case "run.board.enable":
          case "run.board.watch":
            return ok({ board: method==="run.board.enable"||params.enabled ? {
              run_id: params.run_id, run_status: "succeeded", revision: 1, partial_history: false,
              cards: [{ id: "c1", title: "执行记录 " + params.run_id, objects: [], facts: [], edges: [] }],
              pending: [],
            } : null });
          case "thread.get":
            return ok({
              thread: {
                id: "thr_flow",
                workspace_id: "ws_flow",
                project_id: null,
                title: "四态心流端到端验证",
                mode: "engineering",
                active_run_id: null,
                archived: false,
                created_at: now - 30_000,
                updated_at: now,
              },
              runs: [
                {
                  id: "run_single",
                  thread_id: "thr_flow",
                  shape: "single",
                  status: "succeeded",
                  isolation_mode: "direct_snapshot",
                  prompt: "检查 src/auth.rs 的锁边界",
                  primary_agent_id: "claude",
                  workflow_def_id: null,
                  base_snapshot_id: "snap_0",
                  summary_md: "已完成 src/auth.rs 锁边界检查。",
                  error_code: null,
                  error_detail: null,
                  started_at: now - 25_000,
                  finished_at: now - 20_000,
                  created_at: now - 25_000,
                  updated_at: now - 20_000,
                },
                {
                  id: "run_disc",
                  thread_id: "thr_flow",
                  shape: "discuss",
                  status: "succeeded",
                  isolation_mode: "read_only",
                  prompt: "讨论隔离锁边界与状态一致性设计",
                  primary_agent_id: "claude",
                  workflow_def_id: null,
                  base_snapshot_id: null,
                  summary_md: "讨论室已收束",
                  error_code: null,
                  error_detail: null,
                  started_at: now - 15_000,
                  finished_at: now - 10_000,
                  created_at: now - 15_000,
                  updated_at: now - 10_000,
                },
                {
                  id: "run_cmp",
                  thread_id: "thr_flow",
                  shape: "compare",
                  status: "succeeded",
                  isolation_mode: "worktree_cow",
                  prompt: "分别实现 auth 校验改进",
                  primary_agent_id: "claude",
                  workflow_def_id: null,
                  base_snapshot_id: "snap_1",
                  summary_md: "已完成 2 个隔离候选方案",
                  error_code: null,
                  error_detail: null,
                  started_at: now - 8_000,
                  finished_at: now - 4_000,
                  created_at: now - 8_000,
                  updated_at: now - 4_000,
                },
              ],
              nodes: [
                {
                  id: "node_single",
                  run_id: "run_single",
                  node_key: "answer",
                  kind: "agent",
                  label: "Agent · claude",
                  agent_id: "claude",
                  model: "claude-sonnet-4-6",
                  status: "succeeded",
                  deps: [],
                  worktree_path: null,
                  input_text: "检查 src/auth.rs 的锁边界",
                  output_md: "已检查 `src/auth.rs`，建议将锁边界收窄。",
                  exit_code: 0,
                  tokens_in: 40,
                  tokens_out: 30,
                  cost_usd: 0,
                  error_code: null,
                  started_at: now - 25_000,
                  finished_at: now - 20_000,
                },
                {
                  id: "node_disc_1",
                  run_id: "run_disc",
                  node_key: "p1",
                  kind: "agent",
                  label: "Claude",
                  agent_id: "claude",
                  model: "claude-sonnet-4-6",
                  status: "succeeded",
                  deps: [],
                  worktree_path: null,
                  input_text: "讨论隔离锁边界",
                  output_md: "讨论室结论已生成",
                  exit_code: 0,
                  tokens_in: 20,
                  tokens_out: 20,
                  cost_usd: 0,
                  error_code: null,
                  started_at: now - 15_000,
                  finished_at: now - 10_000,
                },
                {
                  id: "node_cmp_a",
                  run_id: "run_cmp",
                  node_key: "cand_1",
                  kind: "agent",
                  label: "Candidate A · claude",
                  agent_id: "claude",
                  model: "claude-sonnet-4-6",
                  status: "succeeded",
                  deps: [],
                  worktree_path: "/tmp/legato-wt-a",
                  input_text: "分别实现 auth 校验改进",
                  output_md: "最小改动方案已完成",
                  exit_code: 0,
                  tokens_in: 40,
                  tokens_out: 35,
                  cost_usd: 0,
                  error_code: null,
                  started_at: now - 8_000,
                  finished_at: now - 4_000,
                },
                {
                  id: "node_cmp_b",
                  run_id: "run_cmp",
                  node_key: "cand_2",
                  kind: "agent",
                  label: "Candidate B · codex",
                  agent_id: "codex",
                  model: "gpt-5-codex",
                  status: "succeeded",
                  deps: [],
                  worktree_path: "/tmp/legato-wt-b",
                  input_text: "分别实现 auth 校验改进",
                  output_md: "重构鉴权与测试已完成",
                  exit_code: 0,
                  tokens_in: 45,
                  tokens_out: 40,
                  cost_usd: 0,
                  error_code: null,
                  started_at: now - 8_000,
                  finished_at: now - 4_000,
                },
              ],
              messages: [
                {
                  id: "m1",
                  thread_id: "thr_flow",
                  run_id: "run_single",
                  node_id: null,
                  role: "user",
                  agent_id: null,
                  content_md: "检查 src/auth.rs 的锁边界",
                  tag: null,
                  created_at: now - 25_000,
                },
                {
                  id: "m2",
                  thread_id: "thr_flow",
                  run_id: "run_single",
                  node_id: "node_single",
                  role: "assistant",
                  agent_id: "claude",
                  content_md: "已检查 `src/auth.rs`，建议将锁边界收窄。",
                  tag: null,
                  created_at: now - 20_000,
                },
              ],
              patches,
              attention_items: [],
              ledger: null,
              discussions: [room1],
              worktree_leases: leases,
              queued_messages: queuedMessages,
              node_artifacts: artifacts,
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
                    mcp_stdio: true,
                    worktree_compatible: true,
                    supports_tool_permissions: true,
                    supports_user_questions: true,
                    supports_readonly_bypass: true,
                  },
                },
                {
                  id: "codex",
                  display_name: "Codex",
                  binary_name: "codex",
                  availability: "ready",
                  version: "1.0.0",
                  auth_source: "official",
                  default_model: "gpt-5-codex",
                  models: ["gpt-5-codex"],
                  model_catalog: [],
                  reasoning_efforts: [],
                  auth_methods: [],
                  active_binding: { mode: "native_official" },
                  capabilities: {
                    streaming: true,
                    native_session_resume: true,
                    mcp_stdio: true,
                    worktree_compatible: true,
                    supports_tool_permissions: true,
                    supports_user_questions: true,
                    supports_readonly_bypass: true,
                  },
                },
              ],
            });
          case "discussion.get":
            return ok({ room: room1, messages: roomMessages });
          case "discussion.interject": {
            const nextMsg: RoomMessage = {
              id: `rmsg_human_${roomMessages.length + 1}`,
              room_id: String(params.room_id ?? "room_1"),
              seq: roomMessages.length + 1,
              sender_kind: "human",
              agent_id: null,
              reply_to_msg_id: null,
              evidence_refs: [],
              reaction_kind: "human_preempt",
              content_md: String(params.content ?? ""),
              created_at: Date.now(),
            };
            roomMessages.push(nextMsg);
            return ok(nextMsg);
          }
          case "discussion.decide_tradeoff": {
            if (room1.decision_packet) {
              for (const t of room1.decision_packet.open_tradeoffs) {
                if (t.id === params.tradeoff_id) {
                  t.chosen_option_id = String(params.option_id ?? "");
                }
              }
            }
            room1.status = "settled";
            return ok(room1);
          }
          case "patch.get_diff": {
            const pt = patches.find((p) => p.id === params.patch_id) ?? patches[0]!;
            return ok({
              patch: pt,
              diff_text:
                "diff --git a/src/auth.rs b/src/auth.rs\n--- a/src/auth.rs\n+++ b/src/auth.rs\n@@ -1,3 +1,4 @@\n pub fn verify() -> bool {\n+    // narrowed lock boundary\n     true\n }\n",
              files: [
                {
                  path: "src/auth.rs",
                  status: "modified",
                  additions: 1,
                  deletions: 0,
                  hunks: [
                    {
                      hunk_id: "src/auth.rs#0",
                      file_path: "src/auth.rs",
                      header: "@@ -1,3 +1,4 @@",
                      old_start: 1,
                      old_lines: 3,
                      new_start: 1,
                      new_lines: 4,
                      additions: 1,
                      deletions: 0,
                      lines: ["+    // narrowed lock boundary"],
                    },
                  ],
                },
              ],
              comments: [],
            });
          }
          case "run.reverify_compare": {
            const lease = leases.find((l) => l.id === params.lease_id) ?? leases[0]!;
            lease.verify_status = "passed";
            return ok(lease);
          }
          case "run.fuse":
            return ok({
              strategy: params.strategy ?? "agent_synthesize",
              patch: patches[0],
              run: null,
              apply_mode: "clean",
              verify_log: "ok",
            });
          case "thread.rollback_preview": {
            const failure = previewFailure;
            previewFailure = undefined;
            if (failure === "offline") return JSON.stringify({ ok: false, error: { code: "INTERNAL_ERROR", detail: "preview offline" } });
            return ok({
              ...params,
              target_run_id: failure === "stale" ? "another_run" : params.target_run_id,
              irreversible_side_effects: params.mode === "fork_thread" ? [] : [pushed, pending, uncertain],
            });
          }
          case "thread.rollback":
            return ok({
              mode: params.mode,
              thread_id: params.thread_id,
              forked_thread_id: params.mode === "fork_thread" ? "thr_fork" : null,
              irreversible_side_effects: [pushed, uncertain, externalAction("forge.create_pr", "Created PR #8", "completed")],
              restored_files: 1,
              removed_files: 0,
              invalidated_bindings: 1,
              ledger_rev: 2,
            });
          case "thread.queue_update":
            return ok({ ...queuedMessages[0], status: "promoted_to_steer" });
          case "workflow.plan_from_prompt": {
            const defaults = { join_policy: "all_success", max_reworks: 2 } as const;
            const workflow: WorkflowDef = {
              name: "重构 auth 锁边界并加验证",
              description: String(params.prompt ?? ""),
              isolation: "worktree_cow",
              clean_session_per_step: false,
              defer_worktree_until_write: true,
              nodes: [
                {
                  ...defaults,
                  id: "implement",
                  label: "实现改动",
                  kind: "agent",
                  agent: "claude",
                  deps: [],
                  prompt: "实现锁边界改动",
                  read_only: false,
                },
                {
                  ...defaults,
                  id: "verify",
                  label: "自动验证与测试",
                  kind: "command",
                  deps: ["implement"],
                  command: "cargo check --quiet",
                  read_only: false,
                  on_fail: {
                    target_node_key: "implement",
                    max_retries: 2,
                    inject: ["stderr", "failing_tests"],
                  },
                },
                {
                  ...defaults,
                  id: "review",
                  label: "交叉代码审查",
                  kind: "agent",
                  agent: "codex",
                  deps: ["verify"],
                  prompt: "Review diff",
                  read_only: true,
                },
              ],
            };
            const draft = workflowDraft({
              id: "plan_1",
              thread_id: "thr_flow",
              based_on_habit: "默认 Claude 实现 + Codex 审查",
              created_at: Date.now(),
            }, workflow);
            const edited = {
              ...workflow,
              nodes: workflow.nodes.map((node) => node.id === "implement" ? { ...node, agent: "codex" } : node),
            };
            plans.set(draft.yaml_source, workflow);
            plans.set(serializeWorkflowYaml(edited), edited);
            return ok(draft);
          }
          case "workflow.validate": {
            const parsed = plans.get(String(params.yaml_source));
            if (!parsed) throw new Error("Unexpected Living Plan YAML");
            const result: WorkflowValidateResult = {
              parsed,
              validation: { valid: true, topological_order: ["implement", "verify", "review"], issues: [] },
            };
            return ok(result);
          }
          case "run.start":
            return ok({
              run: {
                id: "run_wf_new",
                thread_id: "thr_flow",
                shape: params.shape ?? "dag",
                status: "running",
                isolation_mode: "worktree_cow",
                prompt: String(params.prompt ?? ""),
                primary_agent_id: "claude",
                workflow_def_id: null,
                base_snapshot_id: null,
                summary_md: null,
                error_code: null,
                error_detail: null,
                started_at: Date.now(),
                finished_at: null,
                created_at: Date.now(),
                updated_at: Date.now(),
              },
              nodes: [],
            });
          case "attention.list":
            return ok({ items: [], actionable_count: 0, unread_activity_count: 0, latest_seq: 1 });
          case "memory.list":
            return ok({ items: [], global_rev: 1, rules_tokens_est: 0, rules_over_budget: false });
          case "memory.delete":
            return ok({ deleted: true, item: null });
          case "memory.settings_get":
            return ok({
              auto_extract_enabled: true,
              strict_confirm_all: false,
              claude_native_mode: "coexist_dedup",
              dreaming_enabled: true,
            });
          case "memory.settings_set":
            return ok(params);
          case "memory.run_dreaming":
            return ok({
              merged_count: 1,
              stale_flagged_count: 1,
              decayed_archived_count: 0,
              pending_confirm_count: 0,
              ran_at: Date.now(),
            });
          case "intent.analyze":
            if (String(params.prompt || "").includes("架构")) {
              return ok({
                suggestion: {
                  suggested_shape: "discuss",
                  confidence: 0.9,
                  reason: "依据你的习惯「重构核心架构前默认开启多模型讨论室」推荐此形态",
                  agents: [
                    { agent_id: "claude", role_tag: "Lead" },
                    { agent_id: "codex", role_tag: "Peer" },
                  ],
                  habit_memory_id: "mem_auto_1",
                  plan_draft: null,
                },
              });
            }
            return ok({ suggestion: null });
          case "workflow.list":
            return ok({ workflows: [] });
          case "workflow.templates":
            return ok({ templates: [] });
          case "gateway.status":
            return ok({
              running: true,
              listen_addr: "127.0.0.1:0",
              providers: [],
              failover_pools: [],
              presets: [],
            });
          case "mcp.list":
            return ok({ servers: [] });
          case "skill.list":
            return ok({ skills: [] });
          default:
            return ok({});
        }
      },
    },
  };

  return { modules, calls };
}

test("parallel sidebar restores the preference and keeps workspace switching above settings", async () => {
  const mock = createFourShapeMockDaemon();
  const native = mock.modules["legato-native"];
  const call = native["Daemon.call"];
  native["Daemon.call"] = (...args:unknown[]) => {
    const response = JSON.parse(call(...args));
    if (args[0] === "workspace.list") {
      const [ws] = response.data.workspaces;
      response.data.workspaces.push({...ws,id:"ws_second",name:"第二个工作空间",root_path:"/tmp/second"});
    }
    if (args[0] === "thread.list") response.data.threads = [];
    if (args[0] === "thread.preview.list") response.data.previews = [];
    return JSON.stringify(response);
  };
  const app = await open("../App.tsx",{width:1280,height:820,platform:"macos",modules:mock.modules,
    storage:{"legato.sidebar.mode":"parallel"}});
  await app.waitFor("id:parallel-cards");
  await app.waitFor("id:switch-space");
  const workspace = app.layout("id:switch-space")!;
  expect(app.layout("id:sidebar-mode-1")!.y < workspace.y).toBe(true);
  expect(workspace.y+workspace.height <= app.layout("id:settings")!.y).toBe(true);
  await app.press("id:switch-space");
  await app.waitFor("id:space-option-ws_second");
  const option = app.layout("id:space-option-ws_second")!;
  expect(option.y+option.height <= workspace.y).toBe(true);
  await app.keyboard.press("escape");
  await app.press("id:sidebar-mode-0");
  expect(app.shows("id:switch-space")).toBe(true);
},15000);

test("parallel sidebar shows the active new chat immediately after its first send", async () => {
  const mock = createFourShapeMockDaemon();
  const native = mock.modules["legato-native"];
  const call = native["Daemon.call"];
  const ok = (data:unknown) => JSON.stringify({ok:true,data});
  const input = "检查登录状态";
  let created = false;
  let started = false;
  native["Daemon.call"] = (...args:unknown[]) => {
    const response = JSON.parse(call(...args));
    const params = JSON.parse(String(args[1] ?? "{}"));
    switch (args[0]) {
      case "thread.create":
        created = true;
        return ok({id:"thr_flow",workspace_id:"ws_flow",title:params.title});
      case "run.start":
        started = true;
        break;
      case "thread.list":
        if (!created) return ok({threads:[]});
        break;
      case "thread.preview.list":
        return ok({previews:started && params.thread_ids.includes("thr_flow") ? [{
          thread_id:"thr_flow",run_id:"run_wf_new",run_epoch:1,last_user_message:input,
          stage_summary:null,status:"running",agent_id:"claude",current_action:null,
          waiting_question:null,waiting_since:null,started_at:Date.now(),finished_at:null,updated_at:Date.now()
        }] : []});
    }
    return JSON.stringify(response);
  };
  const app = await open("../App.tsx",{width:1280,height:820,platform:"macos",modules:mock.modules,
    storage:{"legato.sidebar.mode":"parallel"}});
  await app.waitFor("id:parallel-cards");
  await app.waitFor("id:composer");
  expect(app.shows("id:parallel-1")).toBe(false);
  await app.type("id:composer",input);
  await app.press("id:send");
  await app.waitFor("id:history");
  expect(mock.calls.some(c=>c.method==="run.start" && c.params.title_input===input)).toBe(true);
  await app.waitFor("id:parallel-1");
  const card = app.accessibility("id:parallel-1")!;
  expect(card.label?.includes(input)).toBe(true);
  expect(card.selected).toBe(true);
},15000);

test("whiteboard selects the latest round and opens older runs only on demand", async () => {
  const mock = createFourShapeMockDaemon();
  const watched = () => mock.calls.filter(c => c.method === "run.board.watch" && c.params.enabled);
  const app = await open("../App.tsx", { width: 1280, height: 820, platform: "macos", modules: mock.modules });
  await app.waitFor("id:session-1");
  await app.press("id:session-1");
  await app.waitFor("id:silent-queue-bar");
  expect(watched().length).toBe(0);
  await app.press("id:chat-view-1");
  await app.waitFor("id:board-round-run_cmp");
  expect(app.shows("id:board-slogan")).toBe(false);
  await app.waitFor("执行记录 run_cmp");
  expect(watched().every(c=>c.params.run_id==="run_cmp")).toBe(true);
  await app.press("id:board-round-run_disc");
  await app.waitFor("执行记录 run_disc");
  expect(app.shows("执行记录 run_cmp")).toBe(true);
  expect(mock.calls.some(c=>c.method==="run.board.enable")).toBe(false);
  await app.press("id:chat-view-0");
  await app.waitFor("id:silent-queue-bar");
  expect(app.shows("id:run-board")).toBe(false);
}, 15000);

test("whiteboard restores the current drawing and queues Enter with the chosen Codex agent", async () => {
  const mock = createFourShapeMockDaemon();
  const native = mock.modules["legato-native"], call = native["Daemon.call"];
  const next=native["Daemon.nextEvent"];
  const board = {run_id:"run_single",native_board:true,board_enabled:true,run_status:"running",
    drawing_state:"active",revision:1,partial_history:false,cards:[],pending:[]};
  let sent = board.revision;
  native["Daemon.nextEvent"]=()=>{
    if (board.revision > sent) {
      sent = board.revision;
      return JSON.stringify({ok:true,data:{closed:false,seq:0,push:{event:"run_board_changed",data:board}}});
    }
    const result=JSON.parse(next());
    if(result.data.push?.event==="run_activity")Object.assign(result.data.push.data,{
      agent_id:"codex",kind:"tool_started",tool_call_id:"read-1",label:"js",tool_title:"读取主卷容量和可用空间"
    });
    return JSON.stringify(result);
  };
  native["Daemon.call"] = (...args:unknown[]) => {
    const response = JSON.parse(call(...args));
    if (args[0] === "auto_routing.preview") response.data={slot:{agent_id:"codex"},reason:"匹配白板测试规则"};
    if (args[0] === "thread.get") {
      const {runs,nodes,thread} = response.data;
      thread.active_run_id = "run_single";
      response.data.runs = [{...runs[0],primary_agent_id:"codex",status:"running",finished_at:null}];
      response.data.nodes = [{...nodes[0],agent_id:"codex",status:"running",finished_at:null}];
    }
    if ((args[0] === "run.board.watch"||args[0] === "run.board.enable") && response.data.board) {
      Object.assign(response.data.board,board);
    }
    return JSON.stringify(response);
  };
  const app = await open("../App.tsx", {width:1280,height:820,platform:"macos",modules:mock.modules});
  await app.waitFor("id:session-1");
  await app.press("id:session-1");
  await app.waitFor("id:silent-queue-bar");
  await app.press("id:chat-view-1");
  await app.waitFor("id:board-skeleton-run_single");
  await app.waitFor("id:board-user-run_single");
  await app.waitFor("读取主卷容量和可用空间");
  expect(mock.calls.filter(c=>c.method==="run.board.enable").map(c=>c.params)).toEqual([
    {run_id:"run_single",drawing:{reasoning_effort:"low"}}
  ]);
  expect(app.shows("id:board-live-run_single")).toBe(false);
  expect(app.shows("执行记录 run_single")).toBe(false);
  expect(app.shows("id:composer")).toBe(true);
  Object.assign(board,{revision:2,drawing_error:"drawing_timeout"});
  await app.waitFor("id:board-question-run_single");
  await app.waitFor("本次绘图超时，主任务不受影响。");
  expect(app.shows("id:board-skeleton-run_single")).toBe(false);
  Object.assign(board,{revision:3,drawing_error:null});
  await app.waitFor("id:board-skeleton-run_single");
  Object.assign(board,{revision:4,scene:{layout:"summary",components:{summary:{type:"text",data:{title:"真实进度"}}}}});
  await app.waitFor("id:board-live-run_single");
  expect(app.shows("id:board-skeleton-run_single")).toBe(false);
  await app.press("id:chat-view-0");
  await app.waitFor("id:history");
  await app.press("id:chat-view-1");
  await app.waitFor("id:board-live-run_single");
  expect(app.shows("id:board-skeleton-run_single")).toBe(false);
  expect(app.shows("id:board-user-run_single")).toBe(true);
  expect(app.shows("id:board-question-run_single")).toBe(false);
  expect(app.shows("执行记录 run_single")).toBe(false);
  const queued = () => mock.calls.filter(c=>c.method==="thread.queue_message");
  for (const selector of ["claude","auto"]) {
    await app.press("id:target");
    await app.waitFor("id:pick-"+selector);
    await app.press("id:pick-"+selector);
    await app.type("id:composer", selector==="auto" ? "请再检查一次" : "@Codex 请再检查一次");
    if (selector==="auto") await app.waitUntil(()=>mock.calls.some(c=>c.method==="auto_routing.preview"));
    await app.waitUntil(() => app.enabled("id:send"));
    const count = queued().length;
    await app.keyboard.press("enter");
    await app.waitUntil(() => queued().length > count);
    const {params} = queued()[count];
    expect(params.board_enabled).toBe(true);
    expect(params.drawing).toEqual({reasoning_effort:"low"});
    expect((params.agents as {agent_id:string}[])[0].agent_id).toBe("codex");
  }
  expect(mock.calls.some(c=>c.method==="run.start")).toBe(false);
}, 15000);

async function openBoardHistory(count:number) {
  const mock=createFourShapeMockDaemon();
  const native=mock.modules["legato-native"],call=native["Daemon.call"];
  native["Daemon.call"]=(...args:unknown[])=>{
    const response=JSON.parse(call(...args));
    if(args[0]==="thread.get") {
      const {runs,nodes}=response.data as ThreadSnapshot;
      response.data.runs=Array.from({length:count},(_,i)=>({...runs[0],id:"turn_"+i,
        primary_agent_id:"codex",status:"succeeded",prompt:"问题 "+(i+1),created_at:runs[0].created_at+i}));
      response.data.nodes=Array.from({length:count},(_,i)=>({...nodes[0],id:"answer_"+i,run_id:"turn_"+i,agent_id:"codex"}));
      response.data.messages=[];
    }
    if(args[0]==="run.board.watch"&&response.data.board) {
      const board=response.data.board,older=board.run_id==="turn_0";
      Object.assign(board,{native_board:true,board_enabled:true,drawing_state:older?"finished":"finalizing",
        drawing_error:older?"drawing_timeout":undefined,
        scene:{layout:"main",components:{main:{type:"text",data:{title:board.run_id}}}}});
    }
    return JSON.stringify(response);
  };
  const app=await open("../App.tsx",{width:1280,height:1040,platform:"macos",modules:mock.modules});
  await app.waitFor("id:session-1");
  await app.press("id:session-1");
  await app.waitFor("id:history");
  await app.press("id:chat-view-1");
  await app.waitFor("id:board-live-turn_"+(count-1));
  return {app,mock};
}

test("whiteboard shows independent Codex turns with the original messages and never starts drawing on history", async () => {
  const {app,mock}=await openBoardHistory(2);
  await app.waitFor("id:board-live-turn_0");
  expect(app.shows("问题 1")).toBe(true);
  expect(app.shows("问题 2")).toBe(true);
  expect(app.shows("正在整理最终画面…")).toBe(true);
  expect(app.shows("本次绘图超时，主任务不受影响。")).toBe(true);
  expect(app.layout("id:board-live-turn_0")!.y<app.layout("id:board-user-turn_1")!.y).toBe(true);
  expect(mock.calls.some(c=>c.method==="run.board.enable")).toBe(false);
},15000);

test("whiteboard reads earlier Codex scenes when they enter the viewport",async()=>{
  const {app,mock}=await openBoardHistory(38);
  const opened=()=>mock.calls.filter(c=>c.method==="run.board.watch"&&c.params.enabled);
  expect(opened().some(c=>c.params.run_id==="turn_0")).toBe(false);
  // Wheel over the native status row. A drag would simulate every 10pt frame
  // across 38 turns, and a wheel over the WebView goes to the WebView itself.
  await app.wheel("id:board-status-turn_37",{y:-20000});
  await app.waitFor("id:board-live-turn_0");
  expect(app.shows("问题 1")).toBe(true);
  expect(mock.calls.some(c=>c.method==="run.board.enable")).toBe(false);
},15000);

test("parallel sidebar switches modes and opens a preview without changing the transcript", async () => {
  const mock = createFourShapeMockDaemon();
  const native = mock.modules["legato-native"];
  const call = native["Daemon.call"];
  native["Daemon.call"] = (...args:unknown[]) => {
    if (args[0] === "thread.preview.list") return JSON.stringify({ok:true,data:{previews:[{
      thread_id:"thr_flow",run_id:"run_single",run_epoch:1,last_user_message:"继续",
      stage_summary:"核对锁的边界",status:"running",agent_id:"codex",current_action:"读取 auth.rs",
      waiting_question:null,waiting_since:null,started_at:Date.now()-3000,finished_at:null,updated_at:Date.now()
    }]}});
    return call(...args);
  };
  const app = await open("../App.tsx",{width:1280,height:820,platform:"macos",modules:mock.modules});
  await app.waitFor("id:session-1");
  await app.type("id:composer","还没发出的消息");
  await app.press("id:sidebar-mode-1");
  await app.waitFor("id:parallel-1");
  expect(app.storage()["legato.sidebar.mode"]).toBe("parallel");
  expect(app.value("id:composer")).toBe("还没发出的消息");
  expect(app.shows("核对锁的边界")).toBe(true);
  expect(app.shows("Codex · 读取 auth.rs")).toBe(true);
  expect(app.shows("继续")).toBe(true);
  expect(app.shows("id:session-1")).toBe(false);
  await app.press("id:parallel-1");
  await app.waitFor("id:silent-queue-bar");
  expect(app.shows("id:parallel-1")).toBe(true);
  expect(app.accessibility("id:parallel-1")?.selected).toBe(true);
  await app.press("id:sidebar-mode-0");
  await app.waitFor("id:session-1");
  expect(app.shows("id:parallel-cards")).toBe(false);
  expect(app.storage()["legato.sidebar.mode"]).toBe("normal");
  expect(app.shows("id:silent-queue-bar")).toBe(true);
},15000);

test("M3 Four-Shape Natural-Flow UI: Discuss 2A Room, Compare Matrix/Fusion, Living Plan, Silent Queue & 3-State Rollback", async () => {
  const mock = createFourShapeMockDaemon();
  const app = await open("../App.tsx", {
    width: 1320,
    height: 860,
    platform: "macos",
    modules: mock.modules,
  });

  // Open the thread containing all shapes
  await app.waitFor("id:session-1");
  await app.press("id:session-1");

  // 1. Silent Queue Bar (D7) & Compare Limbo Bar (D12) above composer
  await app.waitFor("id:silent-queue-bar");
  await app.waitFor("id:compare-limbo-bar");
  await app.press("id:queue-promote-qmsg_1");
  await app.waitUntil(() =>
    mock.calls.some(
      (c) =>
        c.method === "thread.queue_update" &&
        c.params.id === "qmsg_1" &&
        c.params.promote_to_steer === true,
    ),
  );

  // 2. Single Turn Escalation Bar (D2) + 3-State Rollback Menu (D13)
  await app.waitFor("id:turn-escalate-1");
  await app.press("id:rollback-menu-1");
  await app.waitFor("id:rollback-options-1");
  await app.press("id:rollback-code-only-1");
  await app.waitFor("id:rollback-confirm");
  expect(mock.calls.some((c) => c.method === "thread.rollback")).toBe(false);
  expect(app.shows("git push origin review")).toBe(true);
  expect(app.shows("Create PR #8")).toBe(true);
  expect(app.shows("Update issue #12")).toBe(true);
  expect(app.texts().filter((text) => text === "结果未确认" || text === "Outcome uncertain").length).toBe(2);
  await app.press("id:rollback-confirm");
  await app.waitFor("id:rollback-done");
  expect(app.shows("Created PR #8")).toBe(true);
  expect(app.shows("Create PR #8")).toBe(false);
  expect(app.shows("Update issue #12")).toBe(true);
  await app.press("id:rollback-done");
  await app.waitUntil(() =>
    mock.calls.some(
      (c) =>
        c.method === "thread.rollback" &&
        c.params.mode === "code_only_keep_memory",
    ),
  );

  // 3. Escalate Single -> Workflow Living Plan Card (D10), swap agent inline & confirm!
  await app.press("id:escalate-workflow-1");
  await app.waitFor("id:living-plan-card");
  await app.waitUntil(() => app.enabled("id:living-plan-confirm"));
  const lastValidation = () => mock.calls.findLast((c) => c.method === "workflow.validate")!.params;
  const initial = lastValidation();
  expect(initial.workspace_id).toBe("ws_flow");
  expect(initial.yaml_source).toContain('agent: "claude"');
  await app.press("id:living-plan-agent-implement");
  // A fast daemon can finish the edit while press() drains the event queue.
  // Wait for this revision, never the enabled state left over from the first draft.
  await app.waitUntil(() => lastValidation().yaml_source !== initial.yaml_source &&
    app.enabled("id:living-plan-confirm"));
  const edited = lastValidation();
  expect(edited.workspace_id).toBe("ws_flow");
  expect(edited.yaml_source).toBe(String(initial.yaml_source).replace('agent: "claude"', 'agent: "codex"'));
  expect(mock.calls.some((c) => c.method === "run.start" && c.params.shape === "dag")).toBe(false);
  await app.press("id:living-plan-confirm");
  await app.waitUntil(() =>
    mock.calls.some((c) => c.method === "run.start" && c.params.shape === "dag"),
  );

  const dag = mock.calls.find((c) => c.method === "run.start" && c.params.shape === "dag")!.params;
  expect(dag.workflow_yaml).toBe(edited.yaml_source);
  expect(dag.isolation_mode).toBe("worktree_cow");

  // 4. Discuss Compact Card -> Open Right Panel 2A Room -> Interject & 1-Click Tradeoff!
  await app.waitFor("id:discuss-card-room_1");
  await app.press("id:open-room-room_1");
  await app.waitFor("id:discussion-room-panel");
  expect(app.shows("id:room-msg-1")).toBe(true);
  expect(app.shows("id:room-msg-2")).toBe(true);
  await app.type("id:room-interject-input", "优先保障优雅等待完成");
  await app.press("id:room-interject-send");
  await app.waitUntil(() =>
    mock.calls.some(
      (c) =>
        c.method === "discussion.interject" &&
        String(c.params.content || "").includes("优先保障优雅等待完成"),
    ),
  );
  await app.press("id:tradeoff-tr_grace-opt_drain");
  await app.waitUntil(() =>
    mock.calls.some(
      (c) =>
        c.method === "discussion.decide_tradeoff" &&
        c.params.tradeoff_id === "tr_grace" &&
        c.params.option_id === "opt_drain",
    ),
  );

  // 5. Compare Matrix Card -> Open Right Panel Compare Detail -> Reverify -> Smart Fuse Chef!
  await app.waitFor("id:compare-matrix-run_cmp");
  await app.press("id:compare-open-detail-run_cmp");
  await app.waitFor("id:compare-detail-panel");
  await app.press("id:compare-reverify");
  await app.waitUntil(() => mock.calls.some((c) => c.method === "run.reverify_compare"));

  await app.press("智能融合");
  await app.waitFor("id:fusion-chef-codex");
  await app.press("id:fusion-chef-codex");
  await app.press("id:fusion-run-apply");
  await app.waitUntil(() =>
    mock.calls.some(
      (c) =>
        c.method === "run.fuse" &&
        c.params.strategy === "agent_synthesize" &&
        c.params.apply_immediately === true,
    ),
  );

  // 6. D14 Quiet Auto-Memory Toast + 1-click Undo
  await app.waitFor("id:auto-memory-toast");
  await app.press("id:auto-memory-undo");
  await app.waitUntil(() =>
    mock.calls.some((c) => c.method === "memory.delete" && c.params.id === "mem_auto_1"),
  );

  // 7. D1 Inline Intent Shape Bar triggered by personal orchestration_pref habit
  await app.type("id:composer", "帮我重新设计权限校验模块架构");
  await app.waitFor("id:intent-shape-bar");
  await app.press("id:intent-shape-accept");
  await app.waitUntil(() =>
    mock.calls.some((c) => c.method === "run.start" && c.params.shape === "discuss"),
  );

  // 8. Rules & Memory Auto-Memory & Dreaming controls
  await app.press("规则与记忆");
  await app.waitFor("id:memory-auto-config-toggle");
  await app.press("id:memory-auto-config-toggle");
  await app.waitFor("id:memory-auto-settings-panel");
  await app.press("id:memory-strict-confirm-switch");
  await app.waitUntil(() => mock.calls.some((c) => c.method === "memory.settings_set"));
  await app.press("id:memory-run-dreaming");
  await app.waitUntil(() => mock.calls.some((c) => c.method === "memory.run_dreaming"));
}, 30000);

for (const [button, mode, failure] of [
  ["rollback-code-chat-1", "code_and_chat", "stale"],
  ["rollback-fork-1", "fork_thread", "offline"],
] as const) {
  test(`Rollback ${mode} rejects ${failure} preview, allows retry and cancellation, then shows the receipt`, async () => {
    const mock = createFourShapeMockDaemon(failure);
    const app = await open("../App.tsx", { width: 1120, height: 760, platform: "macos", modules: mock.modules });
    const applied = () => mock.calls.filter((call) => call.method === "thread.rollback");
    await app.waitFor("id:session-1");
    await app.press("id:session-1");
    await app.waitFor("id:rollback-menu-1");
    await app.press("id:rollback-menu-1");
    await app.press(`id:${button}`);
    await app.waitFor("id:rollback-retry");
    expect(app.shows("id:rollback-confirm")).toBe(false);
    await app.press("id:rollback-retry");
    await app.waitFor("id:rollback-confirm");
    expect(app.shows("id:rollback-empty")).toBe(mode === "fork_thread");
    await app.press("id:rollback-cancel");
    await app.waitUntil(() => !app.shows("id:rollback-confirm"));
    expect(applied().length).toBe(0);
    await app.press("id:rollback-menu-1");
    await app.press(`id:${button}`);
    await app.waitFor("id:rollback-confirm");
    await app.press("id:rollback-confirm");
    await app.waitFor("id:rollback-done");
    expect(app.shows("Created PR #8")).toBe(true);
    expect(app.shows("id:rollback-empty")).toBe(false);
    expect(applied().length).toBe(1);
    const params = applied()[0]!.params;
    expect(params.mode).toBe(mode);
    expect(params.thread_id).toBe("thr_flow");
    expect(params.target_run_id).toBe("run_single");
    await app.press("id:rollback-done");
  });
}
