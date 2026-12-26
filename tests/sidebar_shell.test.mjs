import assert from "node:assert/strict";
import test from "node:test";
import {
  DEFAULT_PROJECT_VISIBLE_SESSIONS,
  SIDEBAR_DEFAULT_WIDTH,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  SIDEBAR_SNAP_COLLAPSE,
  clampSidebarWidth,
  cleanBranchLabel,
  deriveSessionMeta,
  formatHoverRelativeTime,
  formatShortRelativeTime,
  normalizeTimestampMs,
  resolveSidebarDrag,
  sliceProjectSessions,
} from "../ui/sidebarLogic.ts";

test("sidebar width clamping and drag snap-collapse math", () => {
  assert.equal(clampSidebarWidth(SIDEBAR_DEFAULT_WIDTH), 240);
  assert.equal(clampSidebarWidth(120), SIDEBAR_MIN_WIDTH);
  assert.equal(clampSidebarWidth(500), SIDEBAR_MAX_WIDTH);
  assert.equal(clampSidebarWidth(Number.NaN), SIDEBAR_DEFAULT_WIDTH);

  assert.deepEqual(resolveSidebarDrag(240, 25), { width: 265, shouldCollapse: false });
  assert.deepEqual(resolveSidebarDrag(240, -60), { width: 188, shouldCollapse: false });
  assert.deepEqual(resolveSidebarDrag(240, -(240 - SIDEBAR_SNAP_COLLAPSE + 1)), {
    width: SIDEBAR_MIN_WIDTH,
    shouldCollapse: true,
  });
});

test("timestamp normalization and concise/hover relative time formatting", () => {
  const now = new Date("2026-12-26T18:00:00Z").getTime();
  assert.equal(normalizeTimestampMs(Math.floor(now / 1000)), now);
  assert.equal(normalizeTimestampMs(now), now);
  assert.equal(normalizeTimestampMs(0), null);

  assert.equal(formatShortRelativeTime(now - 20_000, now), "now");
  assert.equal(formatShortRelativeTime(now - 12 * 60_000, now), "12m");
  assert.equal(formatShortRelativeTime(now - 3 * 3600_000, now), "3h");
  assert.equal(formatShortRelativeTime(now - 2 * 86400_000, now), "2d");
  assert.equal(formatShortRelativeTime(now - 21 * 86400_000, now), "3w");

  assert.equal(formatHoverRelativeTime(now - 20_000, true, now), "刚刚");
  assert.equal(formatHoverRelativeTime(now - 12 * 60_000, true, now), "12 分钟前");
  assert.equal(formatHoverRelativeTime(now - 3 * 3600_000, false, now), "3h ago");
  assert.match(formatHoverRelativeTime(now - 26 * 3600_000, true, now), /^昨天 \d{2}:\d{2}$/);
  assert.equal(formatHoverRelativeTime(now - 21 * 86400_000, true, now), "3 周前");
});

test("project session folding slices at default limit and toggles cleanly", () => {
  const list = [1, 2, 3, 4, 5, 6, 7];
  const folded = sliceProjectSessions(list, false);
  assert.equal(folded.visible.length, DEFAULT_PROJECT_VISIBLE_SESSIONS);
  assert.equal(folded.hiddenCount, 2);
  assert.equal(folded.canCollapse, false);

  const expanded = sliceProjectSessions(list, true);
  assert.equal(expanded.visible.length, 7);
  assert.equal(expanded.hiddenCount, 0);
  assert.equal(expanded.canCollapse, true);

  const small = sliceProjectSessions([1, 2, 3], false);
  assert.equal(small.visible.length, 3);
  assert.equal(small.hiddenCount, 0);
  assert.equal(small.canCollapse, false);
});

test("cleanBranchLabel strips git ref prefixes without adding repo name", () => {
  assert.equal(cleanBranchLabel("refs/heads/wt/diff-compare"), "wt/diff-compare");
  assert.equal(cleanBranchLabel("origin/uiux"), "uiux");
  assert.equal(cleanBranchLabel("  "), "");
});

test("deriveSessionMeta decouples completed parallel/discuss/workflow shape from right relative time", () => {
  const now = new Date("2026-12-26T18:00:00Z").getTime();
  const meta = deriveSessionMeta({
    title: "并行对比 Diff 审阅底栏方案",
    cwd: "/Users/dev/legato",
    archived: false,
    updatedAt: now - 12 * 60_000,
    workerOnline: true,
    runs: [
      {
        shape: "compare",
        status: "succeeded",
        primary_agent_id: "claude",
        summary_md: "3 份隔离工作树均已产出候选补丁，可在对比矩阵中逐项审阅。",
        updated_at: now - 12 * 60_000,
      },
    ],
    latestRunNodes: [
      { agent_id: "claude", status: "succeeded" },
      { agent_id: "codex", status: "succeeded" },
      { agent_id: "agy", status: "succeeded" },
    ],
    worktreeLeases: [
      { status: "adopted", base_ref: "refs/heads/wt/diff-compare" },
      { status: "discarded", base_ref: "refs/heads/wt/diff-b" },
    ],
    isZh: true,
    nowMs: now,
  });

  // Finished parallel session returns to idle right-slot relative time while preserving shape for HoverCard
  assert.equal(meta.status, "idle");
  assert.equal(meta.isLive, false);
  assert.equal(meta.shortTime, "12m");
  assert.equal(meta.hoverTime, "12 分钟前");
  assert.equal(meta.shape, "parallel");
  assert.equal(meta.shapeLabel, "并行");
  assert.equal(meta.shapeIcon, "git_branch");
  assert.equal(meta.branch, "wt/diff-compare");
  assert.deepEqual(meta.agents, ["claude", "codex", "antigravity"]);
  assert.match(meta.excerpt, /3 份隔离工作树/);
});

test("deriveSessionMeta prioritizes transient waiting/running/queued and offline fallback", () => {
  const now = new Date("2026-12-26T18:00:00Z").getTime();

  const waiting = deriveSessionMeta({
    title: "讨论记忆提取边界与同步策略",
    cwd: "/Users/dev/legato",
    archived: false,
    updatedAt: now - 5 * 60_000,
    workerOnline: true,
    discussions: [
      {
        status: "awaiting_decision",
        topic: "两位执行者已收敛方案，等待确认是否默认开启自动提取。",
        participants: ["claude", "codex"],
      },
    ],
    workspaceBranch: "uiux",
    isZh: true,
    nowMs: now,
  });
  assert.equal(waiting.shape, "discuss");
  assert.equal(waiting.shapeIcon, "layers");
  assert.equal(waiting.status, "waiting");
  assert.equal(waiting.statusLabel, "等你确认");
  assert.equal(waiting.isUrgent, true);
  assert.equal(waiting.branch, "uiux");

  const queued = deriveSessionMeta({
    title: "刷新令牌并发冲突与单飞锁",
    cwd: "/Users/dev/atlas-api",
    archived: false,
    workerOnline: true,
    queuedCount: 2,
    workspaceBranch: "fix/token-lock",
    isZh: true,
    nowMs: now,
  });
  assert.equal(queued.status, "queued");
  assert.equal(queued.statusLabel, "排队 #2");

  const offlineRunning = deriveSessionMeta({
    title: "Legato Left Sidebar UIUX",
    cwd: "/Users/dev/legato",
    archived: false,
    jobState: "running",
    jobHarness: "codex",
    workerOnline: false,
    patches: [{ files_changed: [{ additions: 84, deletions: 19 }] }],
    isZh: true,
    nowMs: now,
  });
  assert.equal(offlineRunning.status, "running");
  assert.equal(offlineRunning.statusLabel, "等待重连");
  assert.equal(offlineRunning.addCount, 84);
  assert.equal(offlineRunning.delCount, 19);
  assert.match(offlineRunning.excerpt, /本地服务已离线/);

  const dupPrompt = deriveSessionMeta({
    title: "x1",
    cwd: "/Users/dev/legato",
    archived: false,
    workerOnline: true,
    runs: [{ shape: "single", status: "succeeded", prompt: "x1" }],
    isZh: true,
    nowMs: now,
  });
  assert.notEqual(dupPrompt.excerpt, "x1");
});
