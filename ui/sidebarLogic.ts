export const SIDEBAR_DEFAULT_WIDTH = 240;
export const SIDEBAR_MIN_WIDTH = 188;
export const SIDEBAR_MAX_WIDTH = 340;
export const SIDEBAR_SNAP_COLLAPSE = 124;
export const DEFAULT_PROJECT_VISIBLE_SESSIONS = 5;

export type SidebarSessionShape = "chat" | "parallel" | "discuss" | "workflow";
export type SidebarSessionStatus = "running" | "waiting" | "queued" | "idle";
export type SidebarShapeIcon = "git_branch" | "layers" | "workflow" | null;

export function clampSidebarWidth(width: number): number {
  if (!Number.isFinite(width)) return SIDEBAR_DEFAULT_WIDTH;
  return Math.round(Math.min(SIDEBAR_MAX_WIDTH, Math.max(SIDEBAR_MIN_WIDTH, width)));
}

export function resolveSidebarDrag(
  startWidth: number,
  dx: number,
): { width: number; shouldCollapse: boolean } {
  const raw = startWidth + dx;
  if (raw < SIDEBAR_SNAP_COLLAPSE) {
    return { width: SIDEBAR_MIN_WIDTH, shouldCollapse: true };
  }
  return { width: clampSidebarWidth(raw), shouldCollapse: false };
}

export function normalizeTimestampMs(ts?: number | null): number | null {
  if (typeof ts !== "number" || !Number.isFinite(ts) || ts <= 0) return null;
  // Protocol timestamps may be unix seconds (< 1e12) or milliseconds (>= 1e12).
  return ts < 1_000_000_000_000 ? ts * 1000 : ts;
}

export function formatShortRelativeTime(ts?: number | null, nowMs = Date.now()): string {
  const ms = normalizeTimestampMs(ts);
  if (ms === null) return "";
  const diffSec = Math.max(0, Math.floor((nowMs - ms) / 1000));
  if (diffSec < 60) return "now";
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h`;
  const days = Math.floor(hours / 24);
  if (days < 7) return `${days}d`;
  const weeks = Math.floor(days / 7);
  if (weeks < 8) return `${weeks}w`;
  const months = Math.max(1, Math.floor(days / 30));
  return `${months}mo`;
}

export function formatHoverRelativeTime(
  ts?: number | null,
  isZh = true,
  nowMs = Date.now(),
): string {
  const ms = normalizeTimestampMs(ts);
  if (ms === null) return "";
  const diffSec = Math.max(0, Math.floor((nowMs - ms) / 1000));
  if (diffSec < 60) return isZh ? "刚刚" : "Just now";
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return isZh ? `${mins} 分钟前` : `${mins}m ago`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return isZh ? `${hours} 小时前` : `${hours}h ago`;
  const days = Math.floor(hours / 24);
  if (days === 1) {
    const d = new Date(ms);
    const hh = String(d.getHours()).padStart(2, "0");
    const mm = String(d.getMinutes()).padStart(2, "0");
    return isZh ? `昨天 ${hh}:${mm}` : `Yesterday ${hh}:${mm}`;
  }
  if (days < 7) return isZh ? `${days} 天前` : `${days}d ago`;
  const weeks = Math.floor(days / 7);
  if (weeks < 8) return isZh ? `${weeks} 周前` : `${weeks}w ago`;
  const months = Math.max(1, Math.floor(days / 30));
  return isZh ? `${months} 个月前` : `${months}mo ago`;
}

export function sliceProjectSessions<T>(
  items: readonly T[],
  expanded: boolean,
  limit = DEFAULT_PROJECT_VISIBLE_SESSIONS,
): { visible: T[]; hiddenCount: number; canCollapse: boolean } {
  const safeLimit = Math.max(1, Math.floor(limit));
  if (items.length <= safeLimit) {
    return { visible: [...items], hiddenCount: 0, canCollapse: false };
  }
  if (expanded) {
    return { visible: [...items], hiddenCount: 0, canCollapse: true };
  }
  return {
    visible: items.slice(0, safeLimit),
    hiddenCount: items.length - safeLimit,
    canCollapse: false,
  };
}

export function cleanBranchLabel(raw?: string | null): string {
  const v = (raw ?? "").trim();
  if (!v) return "";
  return v.replace(/^refs\/heads\//, "").replace(/^origin\//, "");
}

function normalizeUiAgent(id?: string | null): string {
  if (!id) return "";
  const trimmed = id.trim();
  if (!trimmed) return "";
  return trimmed === "agy" ? "antigravity" : trimmed;
}

function cleanExcerptText(raw?: string | null, maxLen = 140): string {
  const text = (raw ?? "")
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/[#>*_~[\]]+/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  if (!text) return "";
  if (text.length <= maxLen) return text;
  return `${text.slice(0, maxLen - 1).trimEnd()}…`;
}

export interface SidebarSessionMetaInput {
  title: string;
  cwd: string | null;
  archived: boolean;
  updatedAt?: number | null;
  jobState?: string | null;
  jobHarness?: string | null;
  jobPreview?: string | null;
  workerOnline: boolean;
  hasWorktreeBranch?: boolean;
  workspaceBranch?: string | null;
  runs?: ReadonlyArray<{
    shape?: string | null;
    status?: string | null;
    prompt?: string | null;
    primary_agent_id?: string | null;
    summary_md?: string | null;
    updated_at?: number | null;
  }>;
  latestRunNodes?: ReadonlyArray<{
    agent_id?: string | null;
    status?: string | null;
    label?: string | null;
  }>;
  discussions?: ReadonlyArray<{
    status?: string | null;
    topic?: string | null;
    participants?: readonly string[];
    updated_at?: number | null;
  }>;
  worktreeLeases?: ReadonlyArray<{
    status?: string | null;
    base_ref?: string | null;
    worktree_path?: string | null;
    strategy_summary?: string | null;
    updated_at?: number | null;
  }>;
  patches?: ReadonlyArray<{
    files_changed?: ReadonlyArray<{ additions?: number; deletions?: number }>;
  }>;
  queuedCount?: number;
  ledgerSummary?: string | null;
  lastMessageExcerpt?: string | null;
  isZh?: boolean;
  nowMs?: number;
}

export interface SidebarSessionMeta {
  shape: SidebarSessionShape;
  shapeLabel: string;
  shapeIcon: SidebarShapeIcon;
  status: SidebarSessionStatus;
  statusLabel: string;
  queueCount: number;
  shortTime: string;
  hoverTime: string;
  branch: string;
  excerpt: string;
  agents: string[];
  addCount: number;
  delCount: number;
  hasDiff: boolean;
  isUrgent: boolean;
  isLive: boolean;
}

export function deriveSessionMeta(input: SidebarSessionMetaInput): SidebarSessionMeta {
  const isZh = input.isZh ?? true;
  const nowMs = input.nowMs ?? Date.now();
  const runs = input.runs ?? [];
  const latestRun = runs.length > 0 ? runs[runs.length - 1] : undefined;
  const nodes = input.latestRunNodes ?? [];
  const discussions = input.discussions ?? [];
  const leases = input.worktreeLeases ?? [];
  const patches = input.patches ?? [];
  const queueCount = Math.max(0, input.queuedCount ?? 0);

  // 1. Collect unique agents (up to 3 for HoverCard footer)
  const agents: string[] = [];
  const pushAgent = (id?: string | null) => {
    const norm = normalizeUiAgent(id);
    if (norm && !agents.includes(norm)) agents.push(norm);
  };
  pushAgent(input.jobHarness);
  for (const room of discussions) {
    for (const p of room.participants ?? []) pushAgent(p);
  }
  if (latestRun) pushAgent(latestRun.primary_agent_id);
  for (const n of nodes) pushAgent(n.agent_id);

  // 2. Decoupled session shape (persists even after run finishes!)
  let shape: SidebarSessionShape = "chat";
  const latestShape = latestRun?.shape ?? "";
  if (latestShape === "compare" || leases.length > 1) {
    shape = "parallel";
  } else if (latestShape === "discuss" || discussions.length > 0) {
    shape = "discuss";
  } else if (latestShape === "dag") {
    shape = "workflow";
  }

  const shapeLabel =
    shape === "parallel"
      ? isZh ? "并行" : "Parallel"
      : shape === "discuss"
        ? isZh ? "讨论" : "Discuss"
        : shape === "workflow"
          ? isZh ? "工作流" : "Workflow"
          : "";
  const shapeIcon: SidebarShapeIcon =
    shape === "parallel"
      ? "git_branch"
      : shape === "discuss"
        ? "layers"
        : shape === "workflow"
          ? "workflow"
          : null;

  // 3. Transient liveness status ONLY (idle/completed restores relative time!)
  const pendingRoom = discussions.find((r) => r.status === "awaiting_decision");
  const pendingLease = leases.find((l) => l.status === "awaiting_decision");
  const waitingNode = nodes.some((n) => n.status === "waiting_approval");
  const runningNode = nodes.some((n) => n.status === "running");

  let status: SidebarSessionStatus = "idle";
  if (
    input.jobState === "waiting" ||
    latestRun?.status === "waiting_approval" ||
    waitingNode ||
    !!pendingRoom ||
    !!pendingLease
  ) {
    status = "waiting";
  } else if (
    input.jobState === "running" ||
    latestRun?.status === "running" ||
    runningNode
  ) {
    status = "running";
  } else if (
    input.jobState === "queued" ||
    latestRun?.status === "queued" ||
    queueCount > 0
  ) {
    status = "queued";
  }

  const isLive = status !== "idle";
  let statusLabel = "";
  if (isLive) {
    if (!input.workerOnline) {
      statusLabel = isZh ? "等待重连" : "Reconnecting";
    } else if (status === "running") {
      statusLabel = isZh ? "运行中" : "Running";
    } else if (status === "waiting") {
      statusLabel = isZh ? "等你确认" : "Needs review";
    } else {
      const qn = queueCount > 0 ? queueCount : 1;
      statusLabel = isZh ? `排队 #${qn}` : `Queued #${qn}`;
    }
  }

  // 4. Timestamp resolution (prefer freshest updated_at across thread/run/discussion/lease)
  const latestTimestamp = Math.max(
    normalizeTimestampMs(input.updatedAt) ?? 0,
    normalizeTimestampMs(latestRun?.updated_at) ?? 0,
    normalizeTimestampMs(discussions[discussions.length - 1]?.updated_at) ?? 0,
    normalizeTimestampMs(leases[leases.length - 1]?.updated_at) ?? 0,
  );
  const effectiveTs = latestTimestamp > 0 ? latestTimestamp : null;
  const shortTime = formatShortRelativeTime(effectiveTs, nowMs);
  const hoverTime = formatHoverRelativeTime(effectiveTs, isZh, nowMs);

  // 5. Branch label (NEVER include repo name — user is already under the project folder!)
  let branch = "";
  const leaseWithRef = leases.find((l) => cleanBranchLabel(l.base_ref));
  if (leaseWithRef) {
    branch = cleanBranchLabel(leaseWithRef.base_ref);
  } else if (input.hasWorktreeBranch) {
    branch = cleanBranchLabel(input.workspaceBranch) || "worktree";
  } else if (input.cwd) {
    branch = cleanBranchLabel(input.workspaceBranch);
  }

  // 6. Diff totals
  let addCount = 0;
  let delCount = 0;
  for (const patch of patches) {
    for (const file of patch.files_changed ?? []) {
      addCount += file.additions ?? 0;
      delCount += file.deletions ?? 0;
    }
  }
  const hasDiff = addCount > 0 || delCount > 0;

  // 7. Natural 1–2 line context excerpt
  let excerpt = "";
  if (!input.workerOnline && isLive) {
    excerpt = isZh
      ? "本地服务已离线，已保留会话位置，恢复连接后自动同步。"
      : "Local daemon offline. Session position preserved and will sync on reconnect.";
  } else {
    const candidates = [
      pendingRoom?.topic,
      pendingLease?.strategy_summary,
      input.jobPreview,
      latestRun?.summary_md,
      input.lastMessageExcerpt,
      input.ledgerSummary,
      discussions[discussions.length - 1]?.topic,
      latestRun?.prompt,
    ];
    const normalizedTitle = cleanExcerptText(input.title).toLowerCase();
    for (const c of candidates) {
      const cleaned = cleanExcerptText(c);
      if (cleaned && cleaned.toLowerCase() !== normalizedTitle) {
        excerpt = cleaned;
        break;
      }
    }
  }
  if (!excerpt) {
    if (input.archived) {
      excerpt = isZh
        ? "已归档的历史会话，可随时取消归档恢复继续对话。"
        : "Archived session. Unarchive anytime to resume.";
    } else if (status === "running") {
      excerpt = isZh
        ? "执行者正在处理当前会话任务，点击进入查看实时输出。"
        : "Agent is actively working on this session. Click to view live progress.";
    } else if (status === "waiting") {
      excerpt = isZh
        ? "当前步骤正在等待你的审批或决策，点击进入处理。"
        : "Waiting for your approval or decision. Click to review.";
    } else if (status === "queued") {
      excerpt = isZh
        ? "消息已进入发送队列，将在当前任务完成后自动执行。"
        : "Queued and ready to execute once the active run finishes.";
    } else if (shape === "parallel") {
      excerpt = isZh
        ? "多路隔离工作树并行探索，点击进入查看或对比方案。"
        : "Parallel isolated worktree exploration. Click to inspect or compare.";
    } else if (shape === "discuss") {
      excerpt = isZh
        ? "多执行者只读讨论记录，点击查看各方观点与结论。"
        : "Multi-agent read-only discussion. Click to inspect arguments and consensus.";
    } else if (shape === "workflow") {
      excerpt = isZh
        ? "多步骤编排工作流会话，点击查看节点状态与产出。"
        : "Multi-step workflow session. Click to view node status and outputs.";
    } else {
      excerpt = isZh
        ? "点击继续该会话，或右键引用到当前对话上下文。"
        : "Click to resume this session, or right-click to reference in current chat.";
    }
  }

  return {
    shape,
    shapeLabel,
    shapeIcon,
    status,
    statusLabel,
    queueCount,
    shortTime,
    hoverTime,
    branch,
    excerpt,
    agents: agents.slice(0, 3),
    addCount,
    delCount,
    hasDiff,
    isUrgent: status === "waiting",
    isLive,
  };
}
