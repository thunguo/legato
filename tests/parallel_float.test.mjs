import assert from "node:assert/strict";
import test from "node:test";
import {
  PARALLEL_FLOAT_DEFAULTS,
  classifyToolCall,
  deriveNodeProgress,
  deriveNodeState,
  deriveNodeSummary,
  formatElapsed,
  formatToolSummary,
  patchDiffTotals,
  resolveActiveCompareRun,
  visibleToolActivities,
  worktreeBranchLabel,
} from "../ui/parallelFloatLogic.ts";

const makeRun = (overrides = {}) => ({
  id: "run-1",
  thread_id: "thread-1",
  shape: "compare",
  status: "running",
  isolation_mode: "worktree_cow",
  prompt: "Compare webhook retry queues",
  primary_agent_id: null,
  workflow_def_id: null,
  base_snapshot_id: null,
  summary_md: null,
  error_code: null,
  error_detail: null,
  started_at: 1_000,
  finished_at: null,
  created_at: 1_000,
  updated_at: 2_000,
  ...overrides,
});

const makeNode = (overrides = {}) => ({
  id: "node-1",
  run_id: "run-1",
  node_key: "cand-1",
  kind: "compare",
  label: "Candidate 1",
  agent_id: "claude",
  model: "claude-sonnet-4-6",
  status: "running",
  deps: [],
  worktree_path: "/tmp/wt/claude-wal",
  input_text: null,
  output_md: "",
  exit_code: null,
  tokens_in: 0,
  tokens_out: 0,
  cost_usd: 0,
  error_code: null,
  started_at: 1_000,
  finished_at: null,
  ...overrides,
});

test("parallel float defaults match calibrated compact macOS specs", () => {
  assert.equal(PARALLEL_FLOAT_DEFAULTS.width, 302);
  assert.equal(PARALLEL_FLOAT_DEFAULTS.wideWidth, 322);
  assert.equal(PARALLEL_FLOAT_DEFAULTS.gap, 6);
  assert.equal(PARALLEL_FLOAT_DEFAULTS.radius, 11);
  assert.equal(PARALLEL_FLOAT_DEFAULTS.alphaHex, "e8");
  assert.equal(PARALLEL_FLOAT_DEFAULTS.toolMaxHeight, 96);
  assert.equal(PARALLEL_FLOAT_DEFAULTS.railGap, 12);
  assert.equal(PARALLEL_FLOAT_DEFAULTS.avoidanceMinChatWidth, 880);
});

test("resolveActiveCompareRun prefers explicit id, then running compare, then latest compare", () => {
  const single = makeRun({ id: "r-single", shape: "single", status: "running" });
  const oldDone = makeRun({ id: "r-old", shape: "compare", status: "succeeded" });
  const live = makeRun({ id: "r-live", shape: "compare", status: "running" });
  assert.equal(resolveActiveCompareRun([single])?.id, undefined);
  assert.equal(resolveActiveCompareRun([single, oldDone, live])?.id, "r-live");
  assert.equal(resolveActiveCompareRun([single, oldDone, live], "r-old")?.id, "r-old");
  assert.equal(resolveActiveCompareRun([single, oldDone])?.id, "r-old");
});

test("deriveNodeState & deriveNodeProgress reflect waiting, error, running, and done states", () => {
  assert.equal(deriveNodeState(makeNode({ status: "running" }), true), "waiting");
  assert.equal(deriveNodeState(makeNode({ status: "waiting_approval" }), false), "waiting");
  assert.equal(deriveNodeState(makeNode({ status: "failed" }), false), "error");
  assert.equal(deriveNodeState(makeNode({ status: "running", exit_code: 1 }), false), "error");
  assert.equal(deriveNodeState(makeNode({ status: "succeeded" }), false), "done");

  assert.equal(deriveNodeProgress(makeNode({ status: "succeeded" }), []), 1);
  const runningProg = deriveNodeProgress(makeNode({ status: "running" }), []);
  assert.ok(runningProg >= 0.14 && runningProg < 0.95);
});

test("deriveNodeSummary prefers strategy_summary and strips markdown cleanly", () => {
  const withStrategy = deriveNodeSummary(
    makeNode(),
    "",
    [],
    { strategy_summary: "双通道退避队列。已完成 14/16 项回归测试", verify_status: "running", verify_command: "cargo test" },
  );
  assert.equal(withStrategy.fromSmallModel, true);
  assert.equal(withStrategy.doingTitle, "双通道退避队列");
  assert.equal(withStrategy.doingDetail, "已完成 14/16 项回归测试");
  assert.match(withStrategy.willDo, /cargo test/);

  const fromStream = deriveNodeSummary(
    makeNode({ status: "succeeded" }),
    "```rust\nfn x() {}\n```\n## 重构 WAL 重试器\n已完成乐观锁租约列迁移。",
    [],
  );
  assert.equal(fromStream.doingTitle, "重构 WAL 重试器");
  assert.equal(fromStream.doingDetail, "已完成乐观锁租约列迁移。");

  const fromError = deriveNodeSummary(
    makeNode({ status: "failed", error_code: "WORKTREE_REQUIRED" }),
    "",
    [],
    undefined,
    undefined,
    undefined,
    false,
    "当前会话未绑定 Git 仓库",
  );
  assert.match(fromError.doingTitle, /WORKTREE_REQUIRED/);
  assert.match(fromError.doingDetail, /未绑定 Git 仓库/);
});

test("classifyToolCall, visibleToolActivities, and formatToolSummary produce quiet structured labels", () => {
  const acts = [
    {
      id: "e0",
      run_id: "run-1",
      node_id: "node-1",
      thread_id: "t1",
      kind: "thinking_delta",
      label: "Thinking…",
      created_at: 0,
    },
    {
      id: "e1",
      run_id: "run-1",
      node_id: "node-1",
      thread_id: "t1",
      kind: "tool_finished",
      label: "Read queue.rs",
      path: "crates/daemon/queue.rs",
      status: "completed",
      created_at: 1,
    },
    {
      id: "e2",
      run_id: "run-1",
      node_id: "node-1",
      thread_id: "t1",
      kind: "file_changed",
      label: "Edit queue.rs",
      path: "crates/daemon/queue.rs",
      additions: 42,
      deletions: 7,
      status: "completed",
      created_at: 2,
    },
    {
      id: "e3-start",
      run_id: "run-1",
      node_id: "node-1",
      thread_id: "t1",
      kind: "tool_started",
      label: "Run tests",
      command: "cargo test webhook",
      status: "running",
      created_at: 3,
    },
    {
      id: "e3",
      run_id: "run-1",
      node_id: "node-1",
      thread_id: "t1",
      kind: "tool_finished",
      label: "Run tests",
      command: "cargo test webhook",
      status: "failed",
      detail: "Exited with code 1",
      created_at: 4,
    },
  ];

  const rows = visibleToolActivities(acts);
  assert.equal(rows.length, 3);

  const editCall = classifyToolCall(rows[1]);
  assert.equal(editCall.icon, "square_pen");
  assert.equal(editCall.delta, "+42 -7");
  assert.equal(editCall.isFile, true);

  const cmdCall = classifyToolCall(rows[2]);
  assert.equal(cmdCall.icon, "terminal");
  assert.equal(cmdCall.exitCode, 1);
  assert.equal(cmdCall.shielded, true);

  // Completed / terminal nodes must never report active loading even on trailing tool_started
  const trailingStarted = classifyToolCall(acts[3], false, true);
  assert.equal(trailingStarted.active, false);

  // Claude ("Read" -> "Tool completed", plus Write + file_changed dedup) &
  // OpenCode ("bash" + path:"." -> real shell command, "glob" -> "tool", "task" -> subagent)
  const paired = visibleToolActivities([
    {
      id: "cl-s",
      run_id: "r1",
      node_id: "n-cl",
      thread_id: "t1",
      kind: "tool_started",
      label: "Read",
      path: "/Users/sawtone/dev/legato/ui/chat.tsx",
      created_at: 1,
    },
    {
      id: "cl-f",
      run_id: "r1",
      node_id: "n-cl",
      thread_id: "t1",
      kind: "tool_finished",
      label: "Tool completed",
      status: "ok",
      created_at: 2,
    },
    {
      id: "cl-w-s",
      run_id: "r1",
      node_id: "n-cl",
      thread_id: "t1",
      kind: "tool_started",
      label: "Write",
      path: "/Users/sawtone/dev/legato/ui/chat.tsx",
      created_at: 3,
    },
    {
      id: "cl-w-fc",
      run_id: "r1",
      node_id: "n-cl",
      thread_id: "t1",
      kind: "file_changed",
      label: "Modified /Users/sawtone/dev/legato/ui/chat.tsx",
      path: "/Users/sawtone/dev/legato/ui/chat.tsx",
      additions: 12,
      deletions: 3,
      created_at: 4,
    },
    {
      id: "cl-w-f",
      run_id: "r1",
      node_id: "n-cl",
      thread_id: "t1",
      kind: "tool_finished",
      label: "Tool completed",
      status: "ok",
      created_at: 5,
    },
    {
      id: "oc-s",
      run_id: "r1",
      node_id: "n-oc",
      thread_id: "t1",
      kind: "tool_started",
      label: "bash",
      path: ".",
      created_at: 6,
    },
    {
      id: "oc-f",
      run_id: "r1",
      node_id: "n-oc",
      thread_id: "t1",
      kind: "tool_finished",
      label: "ls && cat package.json",
      status: "completed",
      created_at: 7,
    },
    {
      id: "oc-cat-s",
      run_id: "r1",
      node_id: "n-oc",
      thread_id: "t1",
      kind: "tool_started",
      label: "bash",
      path: ".",
      created_at: 8,
    },
    {
      id: "oc-cat-f",
      run_id: "r1",
      node_id: "n-oc",
      thread_id: "t1",
      kind: "tool_finished",
      label: "cat README.md | head -60",
      status: "completed",
      created_at: 9,
    },
    {
      id: "oc-glob-s",
      run_id: "r1",
      node_id: "n-oc",
      thread_id: "t1",
      kind: "tool_started",
      label: "glob",
      created_at: 10,
    },
    {
      id: "oc-glob-f",
      run_id: "r1",
      node_id: "n-oc",
      thread_id: "t1",
      kind: "tool_finished",
      label: "tool",
      status: "completed",
      created_at: 11,
    },
    {
      id: "oc-task-s",
      run_id: "r1",
      node_id: "n-oc",
      thread_id: "t1",
      kind: "tool_started",
      label: "task",
      created_at: 12,
    },
    {
      id: "oc-task-f",
      run_id: "r1",
      node_id: "n-oc",
      thread_id: "t1",
      kind: "tool_finished",
      label: "方案A 极简键盘计算器",
      status: "completed",
      created_at: 13,
    },
  ]);
  assert.equal(paired.length, 6);
  const clRead = classifyToolCall(paired[0]);
  assert.equal(clRead.verb, "已读取");
  assert.equal(clRead.target, "ui/chat.tsx");

  const clWrite = classifyToolCall(paired[1]);
  assert.equal(clWrite.verb, "已编辑");
  assert.equal(clWrite.target, "ui/chat.tsx");
  assert.equal(clWrite.delta, "+12 -3");

  const ocLs = classifyToolCall(paired[2]);
  assert.equal(ocLs.icon, "terminal");
  assert.equal(ocLs.verb, "已运行");
  assert.equal(ocLs.target, "ls && cat package.json");

  const ocCat = classifyToolCall(paired[3]);
  assert.equal(ocCat.icon, "terminal");
  assert.equal(ocCat.verb, "已运行");
  assert.equal(ocCat.target, "cat README.md | head -60");

  const ocGlob = classifyToolCall(paired[4]);
  assert.equal(ocGlob.icon, "search");
  assert.equal(ocGlob.verb, "已搜索");
  assert.equal(ocGlob.target, "工作区文件");

  const ocTask = classifyToolCall(paired[5]);
  assert.equal(ocTask.icon, "layers");
  assert.equal(ocTask.verb, "子任务");
  assert.equal(ocTask.target, "方案A 极简键盘计算器");

  const summary = formatToolSummary(acts);
  assert.match(summary, /已读取 1 个文件/);
  assert.match(summary, /已编辑 1 个文件/);
  assert.match(summary, /已运行 1 条命令/);
  assert.match(summary, /1 项失败/);
});

test("patchDiffTotals, worktreeBranchLabel, and formatElapsed format cleanly", () => {
  assert.deepEqual(
    patchDiffTotals({
      files_changed: [
        { path: "a.rs", additions: 10, deletions: 2 },
        { path: "b.rs", additions: 5, deletions: 1 },
      ],
    }),
    { files: 2, add: 15, del: 3 },
  );
  assert.equal(worktreeBranchLabel("/tmp/worktrees/claude-wal/", "cand-1"), "wt/claude-wal");
  assert.equal(formatElapsed(10_000, 146_000, 200_000), "02:16");
});
