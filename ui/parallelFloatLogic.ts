import type {
  Patch,
  Run,
  RunActivityEvent,
  RunNode,
  WorktreeLeaseRecord,
} from "./generated/protocol.ts";

export type ParallelNodeState = "running" | "waiting" | "done" | "error";

export interface ClassifiedToolCall {
  id: string;
  icon: "book_open" | "square_pen" | "terminal" | "search" | "folder" | "file_diff" | "layers";
  verb: string;
  target: string;
  isFile: boolean;
  delta: string;
  exitCode: number | null;
  active: boolean;
  shielded: boolean;
}

export interface ParallelNodeSummary {
  doingTitle: string;
  doingDetail: string;
  willDo: string;
  fromSmallModel: boolean;
}

/**
 * Calibrated compact macOS floating utility specs (Apple HIG 260–320pt utility scale,
 * matching 90%-zoom desktop visual density on 1220×790 default windows).
 */
export const PARALLEL_FLOAT_DEFAULTS = {
  width: 302,
  wideWidth: 322,
  gap: 6,
  radius: 11,
  alphaHex: "e8", // ~91%
  toolMaxHeight: 96,
  railGap: 12,
  composerClearance: 116,
  avoidanceMinChatWidth: 880,
} as const;

export function resolveActiveCompareRun(
  runs: readonly Run[],
  preferredRunId = "",
): Run | undefined {
  const compares = runs.filter((r) => r.shape === "compare");
  if (!compares.length) return undefined;
  if (preferredRunId) {
    const picked = compares.find((r) => r.id === preferredRunId);
    if (picked) return picked;
  }
  const active = [...compares]
    .reverse()
    .find(
      (r) =>
        r.status === "running" ||
        r.status === "queued" ||
        r.status === "waiting_approval",
    );
  return active ?? compares[compares.length - 1];
}

export function deriveNodeState(
  node: Pick<RunNode, "status" | "exit_code" | "error_code">,
  hasPendingAttention = false,
): ParallelNodeState {
  if (hasPendingAttention || node.status === "waiting_approval") return "waiting";
  if (
    node.status === "failed" ||
    node.status === "cancelled" ||
    Boolean(node.error_code) ||
    (node.exit_code !== null && node.exit_code !== 0)
  ) {
    return "error";
  }
  if (node.status === "succeeded" || node.status === "skipped") return "done";
  return "running";
}

export function deriveNodeProgress(
  node: Pick<RunNode, "status" | "output_md">,
  activities: readonly RunActivityEvent[],
  lease?: Pick<WorktreeLeaseRecord, "verify_status">,
): number {
  if (node.status === "succeeded" || node.status === "skipped") return 1;
  if (node.status === "failed" || node.status === "cancelled") {
    return Math.min(0.85, Math.max(0.28, 0.25 + activities.length * 0.08));
  }
  if (node.status === "waiting_approval") {
    return Math.min(0.82, Math.max(0.42, 0.35 + activities.length * 0.07));
  }
  if (lease?.verify_status === "running") return 0.86;
  const activityScore = Math.min(0.55, activities.length * 0.08);
  const outputScore = Math.min(0.25, (node.output_md.length / 1800) * 0.25);
  return Math.max(0.14, Math.min(0.92, 0.14 + activityScore + outputScore));
}

export function patchDiffTotals(patch?: Patch): {
  files: number;
  add: number;
  del: number;
} {
  if (!patch) return { files: 0, add: 0, del: 0 };
  let add = 0;
  let del = 0;
  for (const f of patch.files_changed) {
    add += f.additions;
    del += f.deletions;
  }
  return { files: patch.files_changed.length, add, del };
}

export function worktreeBranchLabel(
  worktreePath?: string | null,
  nodeKey?: string,
): string {
  if (worktreePath) {
    const clean = worktreePath.replace(/[\\/]+$/, "");
    const tail = clean.split(/[\\/]/).filter(Boolean).pop();
    if (tail) return tail.startsWith("wt/") ? tail : `wt/${tail}`;
  }
  return nodeKey ? `wt/${nodeKey}` : "worktree";
}

export function formatElapsed(
  startedAt: number | null,
  finishedAt: number | null,
  nowMs: number,
): string {
  if (!startedAt) return "00:00";
  const end = finishedAt && finishedAt >= startedAt ? finishedAt : nowMs;
  const sec = Math.max(0, Math.floor((end - startedAt) / 1000));
  const mm = String(Math.floor(sec / 60)).padStart(2, "0");
  const ss = String(sec % 60).padStart(2, "0");
  return `${mm}:${ss}`;
}

function cleanLine(raw: string): string {
  return raw
    .replace(/^#+\s*/, "")
    .replace(/^[-*]\s+/, "")
    .replace(/[`*_~]/g, "")
    .replace(/\s+/g, " ")
    .trim();
}

function firstMeaningfulLines(markdown: string): string[] {
  const out: string[] = [];
  let inFence = false;
  for (const raw of markdown.split("\n")) {
    const trimmed = raw.trim();
    if (trimmed.startsWith("```")) {
      inFence = !inFence;
      continue;
    }
    if (inFence || !trimmed || /^[-|:=]+$/.test(trimmed)) continue;
    const cleaned = cleanLine(trimmed);
    if (cleaned.length >= 4) out.push(cleaned);
    if (out.length >= 3) break;
  }
  return out;
}

export function deriveNodeSummary(
  node: Pick<RunNode, "status" | "label" | "output_md" | "error_code">,
  streamText: string,
  activities: readonly RunActivityEvent[],
  lease?: Pick<WorktreeLeaseRecord, "strategy_summary" | "verify_status" | "verify_command">,
  patch?: Pick<Patch, "summary" | "files_changed">,
  pendingPrompt?: string,
  en = false,
  runErrorDetail?: string | null,
): ParallelNodeSummary {
  const strategy = lease?.strategy_summary?.trim() || "";
  const patchSum = patch?.summary?.trim() || "";
  const textSource = streamText.trim() || node.output_md.trim();
  const lines = firstMeaningfulLines(textSource);
  const latestAct = activities.length ? activities[activities.length - 1] : undefined;
  const isError =
    node.status === "failed" ||
    node.status === "cancelled" ||
    Boolean(node.error_code);

  let doingTitle = "";
  let doingDetail = "";
  let willDo = "";
  let fromSmallModel = false;

  if (isError && !textSource && !patchSum) {
    const code = node.error_code?.trim();
    doingTitle = code
      ? en
        ? `Execution failed (${code})`
        : `执行中断 · ${code}`
      : en
        ? "Execution failed"
        : "执行失败";
    doingDetail =
      runErrorDetail?.trim() ||
      latestAct?.detail?.trim() ||
      (en
        ? "Check agent auth or open a Git project workspace before parallel compare."
        : "请检查执行者连接状态，或先选择一个 Git 项目后再发起并行比较。");
  } else if (strategy) {
    fromSmallModel = true;
    const parts = strategy.split(/[。；\n]/).map((s) => s.trim()).filter(Boolean);
    doingTitle = parts[0] || strategy;
    doingDetail =
      pendingPrompt ||
      parts.slice(1).join("；") ||
      patchSum ||
      lines[0] ||
      (latestAct ? `${latestAct.label}${latestAct.path ? ` · ${latestAct.path}` : ""}` : "");
  } else if (patchSum) {
    doingTitle = patchSum;
    doingDetail =
      pendingPrompt ||
      lines[0] ||
      (patch?.files_changed.length
        ? en
          ? `Modified ${patch.files_changed.length} file(s) in isolated worktree.`
          : `已在隔离工作树修改 ${patch.files_changed.length} 个文件。`
        : "");
  } else if (lines.length) {
    doingTitle = lines[0];
    doingDetail = pendingPrompt || lines[1] || (latestAct ? latestAct.label : "");
  } else if (latestAct) {
    doingTitle = latestAct.label;
    doingDetail =
      pendingPrompt ||
      latestAct.detail ||
      latestAct.command ||
      latestAct.path ||
      "";
  } else {
    doingTitle = en
      ? node.status === "pending"
        ? "Queued in isolated worktree"
        : "Analyzing task and codebase"
      : node.status === "pending"
        ? "等待分配隔离工作树"
        : "正在分析任务与代码上下文";
    doingDetail =
      pendingPrompt ||
      (en
        ? "Waiting for first tool call or streaming output…"
        : "等待首个工具调用或流式输出…");
  }

  if (pendingPrompt) {
    willDo = en
      ? "Resume execution immediately after your decision"
      : "待你确认后继续执行剩余验证步骤";
  } else if (node.status === "failed" || node.error_code) {
    willDo = en
      ? "Ready for targeted retry or error inspection"
      : "可查看错误详情或原地触发修复重试";
  } else if (node.status === "succeeded") {
    willDo = en
      ? "Ready to review Diff and adopt into main branch"
      : "等待你审阅 Diff 并一键采纳合并至主分支";
  } else if (lease?.verify_status === "running") {
    willDo = en
      ? `Finish verification${lease.verify_command ? ` (${lease.verify_command})` : ""} and summarize diff`
      : `完成验货检查${lease.verify_command ? `（${lease.verify_command}）` : ""}并汇总差异对比`;
  } else {
    willDo = en
      ? "Run verification checks and prepare candidate diff"
      : "完成改动后自动验货并整理对比结论";
  }

  return {
    doingTitle: doingTitle.slice(0, 96),
    doingDetail:
      doingDetail ||
      (en ? "Working in isolated worktree" : "正在独立工作树中推进实现"),
    willDo,
    fromSmallModel,
  };
}

function parseExitCode(ev: RunActivityEvent): number | null {
  const hay = `${ev.status ?? ""} ${ev.detail ?? ""} ${ev.label ?? ""}`;
  const m = hay.match(/exit(?:ed)?(?:\s+with)?(?:\s+code)?\s+(-?\d+)/i);
  if (m) {
    const n = Number(m[1]);
    if (Number.isFinite(n) && n !== 0) return n;
  }
  if (ev.status === "failed" || ev.status === "error") return 1;
  return null;
}

function isToolRowEvent(ev: RunActivityEvent): boolean {
  return (
    ev.kind === "tool_started" ||
    ev.kind === "tool_finished" ||
    ev.kind === "file_changed" ||
    ev.kind === "sandbox_auto_allowed"
  );
}

const GENERIC_TOOL_LABELS = new Set([
  "",
  "tool",
  "tool completed",
  "bash",
  "shell",
  "exec",
  "execute",
  "run",
  "read",
  "write",
  "edit",
  "glob",
  "grep",
  "search",
  "task",
]);

const SHELL_TOOL_LABELS = new Set([
  "bash",
  "shell",
  "exec",
  "execute",
  "terminal",
  "run_command",
]);

const SUBAGENT_TOOL_LABELS = new Set(["task", "agent", "subagent"]);

function isGenericLabel(label?: string | null): boolean {
  return GENERIC_TOOL_LABELS.has((label ?? "").trim().toLowerCase());
}

/**
 * OpenCode ACP sends placeholder `"."` as `locations[0].path` on repo-root shell commands.
 * Treat `"."` / `"./"` as absent so commands never render as `"已列出 ."` or `"已读取 ."`.
 */
function cleanToolPath(raw?: string | null): string {
  const s = (raw ?? "").trim();
  if (!s || s === "." || s === "./") return "";
  return s;
}

/**
 * Compact long absolute paths (e.g. `/Users/foo/dev/legato/ui/shortcuts.ts` -> `ui/shortcuts.ts`)
 * so narrow 312px floating cards display the real filename instead of `/Users/foo/dev/...`.
 */
function compactDisplayPath(raw: string): string {
  const normalized = raw.replace(/\\/g, "/").replace(/\/+$/, "");
  if (!normalized.startsWith("/") && !/^[A-Za-z]:\//.test(normalized)) {
    return normalized;
  }
  const parts = normalized.split("/").filter(Boolean);
  if (parts.length <= 2) return normalized;
  return parts.slice(-2).join("/");
}

function looksLikeShellCommand(raw: string): boolean {
  const s = raw.trim();
  if (!s) return false;
  if (/[|;&`]|2>\s*\/dev\/null|\$\(/.test(s)) return true;
  return /^(ls|cat|mkdir|cd|find|head|tail|rg|grep|git|cargo|npm|pnpm|yarn|bun|node|python3?|pytest|echo|sed|awk|curl|rm|cp|mv|chmod|touch|wc|sort|uniq|xargs|make|nsh|sh|zsh|bash)\b/i.test(
    s,
  );
}

function mergeStartedAndFinished(
  started: RunActivityEvent,
  finished: RunActivityEvent,
): RunActivityEvent {
  const startedLower = (started.label ?? "").trim().toLowerCase();
  const finishedLower = (finished.label ?? "").trim().toLowerCase();
  const finishedHasRealLabel =
    finishedLower !== "" &&
    finishedLower !== "tool" &&
    finishedLower !== "tool completed";

  const useFinishedLabel =
    (finishedHasRealLabel && !isGenericLabel(finished.label)) ||
    (finishedHasRealLabel && isGenericLabel(started.label));
  const label = useFinishedLabel
    ? finished.label || started.label
    : started.label || finished.label;

  // Preserve shell identity when OpenCode ACP starts with `label: "bash"` and finishes
  // with the actual shell command in `label` (with `command: null`).
  const inferredCommand =
    finished.command ||
    started.command ||
    (SHELL_TOOL_LABELS.has(startedLower) && finishedHasRealLabel
      ? finished.label
      : null);

  // Preserve subagent/task identity when OpenCode spawns a `task` tool whose finished
  // title is a human task name (e.g. "方案A 极简键盘计算器").
  const inferredDetail =
    finished.detail ||
    started.detail ||
    (SUBAGENT_TOOL_LABELS.has(startedLower) ? "subagent" : null);

  const mergedPath =
    cleanToolPath(finished.path) || cleanToolPath(started.path) || null;

  return {
    ...started,
    ...finished,
    label,
    detail: inferredDetail,
    path: mergedPath,
    command: inferredCommand,
    additions: finished.additions ?? started.additions,
    deletions: finished.deletions ?? started.deletions,
  };
}

/**
 * Filter and pair raw durable `RunActivityEvent` streams into clean display rows.
 *
 * IMPORTANT: Different harnesses emit asymmetric start/finish payloads:
 * - Claude Code emits rich tool names on `tool_started`, an extra `file_changed` right after
 *   `Write`/`Edit`, and generic `"Tool completed"` on `tool_finished`.
 * - OpenCode ACP emits generic `"bash"`/`"glob"`/`"task"` (often with `path: "."`) on
 *   `tool_started` and the real command/task title or `"tool"` on `tool_finished`.
 * Keep FIFO per-node pairing + richer-label/command retention here so historical replayed events
 * and live streams render cleanly without duplicates, `"已列出 ."`, or blank labels.
 */
export function visibleToolActivities(
  activities: readonly RunActivityEvent[],
): RunActivityEvent[] {
  const out: RunActivityEvent[] = [];
  const openStartedIndices: number[] = [];

  for (const ev of activities) {
    if (!isToolRowEvent(ev)) continue;

    if (ev.kind === "tool_started") {
      openStartedIndices.push(out.length);
      out.push(ev);
      continue;
    }

    if (ev.kind === "file_changed") {
      // Claude emits `Write`/`Edit` tool_started + immediately `file_changed` for the same path.
      // Merge diff counts into that pending/previous edit row instead of rendering duplicate lines.
      const evPath = cleanToolPath(ev.path);
      const prev = out.length ? out[out.length - 1] : undefined;
      if (
        prev &&
        prev.node_id === ev.node_id &&
        evPath &&
        cleanToolPath(prev.path) === evPath &&
        /\b(edit|write|multiedit|patch)\b/i.test(prev.label)
      ) {
        out[out.length - 1] = {
          ...prev,
          additions: ev.additions ?? prev.additions,
          deletions: ev.deletions ?? prev.deletions,
        };
        continue;
      }
      out.push(ev);
      continue;
    }

    if (ev.kind === "tool_finished") {
      // Match earliest open tool_started from the same node (handles Claude's "Tool completed"
      // and OpenCode's parallel bash/glob/task started->finished sequences cleanly).
      const matchPos = openStartedIndices.findIndex(
        (idx) => out[idx]!.node_id === ev.node_id,
      );
      if (matchPos !== -1) {
        const targetIdx = openStartedIndices.splice(matchPos, 1)[0]!;
        out[targetIdx] = mergeStartedAndFinished(out[targetIdx]!, ev);
        continue;
      }
      if (
        isGenericLabel(ev.label) &&
        !cleanToolPath(ev.path) &&
        !ev.command &&
        !ev.detail
      ) {
        continue;
      }
    }

    out.push(ev);
  }
  return out;
}

export function classifyToolCall(
  ev: RunActivityEvent,
  en = false,
  terminal = false,
): ClassifiedToolCall {
  const kind = ev.kind;
  const labelTrim = (ev.label ?? "").trim();
  const labelLower = labelTrim.toLowerCase();
  const cleanPath = cleanToolPath(ev.path);
  const displayPath = cleanPath ? compactDisplayPath(cleanPath) : "";
  const lower = `${labelTrim} ${ev.command ?? ""} ${ev.detail ?? ""}`.toLowerCase();
  const active =
    !terminal &&
    (kind === "tool_started" ||
      ev.status === "running" ||
      ev.status === "in_progress");
  const exitCode = parseExitCode(ev);
  const add = ev.additions ?? 0;
  const del = ev.deletions ?? 0;
  const delta = add > 0 || del > 0 ? `+${add} -${del}` : "";

  if (
    kind === "file_changed" ||
    /\b(edit|write|multiedit|patch|update_file|create_file|apply_patch)\b|编辑|写入|修改/.test(
      labelLower,
    )
  ) {
    return {
      id: ev.id,
      icon: "square_pen",
      verb: active ? (en ? "Editing" : "正在编辑") : en ? "Edited" : "已编辑",
      target: displayPath || labelTrim,
      isFile: true,
      delta,
      exitCode,
      active,
      shielded: false,
    };
  }
  if (
    Boolean(ev.command) ||
    kind === "sandbox_auto_allowed" ||
    SHELL_TOOL_LABELS.has(labelLower) ||
    looksLikeShellCommand(labelTrim) ||
    /\b(run|exec|bash|shell|cargo|npm|pnpm|pytest|git|test|check)\b|运行|命令|验证/.test(
      lower,
    )
  ) {
    const secs =
      ev.duration_ms && ev.duration_ms >= 1000
        ? Math.round(ev.duration_ms / 1000)
        : 0;
    const verb = active
      ? en
        ? "Running"
        : "正在运行"
      : secs > 0
        ? en
          ? `Ran (${secs}s)`
          : `已在 ${secs}s 内运行`
        : en
          ? "Ran"
          : "已运行";
    return {
      id: ev.id,
      icon: "terminal",
      verb,
      target: ev.command || labelTrim,
      isFile: false,
      delta: "",
      exitCode,
      active,
      shielded: true,
    };
  }
  if (
    SUBAGENT_TOOL_LABELS.has(labelLower) ||
    (ev.detail ?? "").toLowerCase() === "subagent"
  ) {
    return {
      id: ev.id,
      icon: "layers",
      verb: active ? (en ? "Subagent" : "子任务中") : en ? "Subagent" : "子任务",
      target: SUBAGENT_TOOL_LABELS.has(labelLower)
        ? en
          ? "delegated task"
          : "并行子任务"
        : labelTrim,
      isFile: false,
      delta: "",
      exitCode,
      active,
      shielded: false,
    };
  }
  if (/\b(search|grep|rg|find|glob)\b|搜索|查找/.test(lower)) {
    const searchTarget =
      (ev.detail && ev.detail !== "subagent" ? ev.detail : "") ||
      displayPath ||
      (labelLower === "glob" || labelLower === "grep" || labelLower === "search"
        ? en
          ? "workspace files"
          : "工作区文件"
        : labelTrim);
    return {
      id: ev.id,
      icon: "search",
      verb: active ? (en ? "Searching" : "正在搜索") : en ? "Searched" : "已搜索",
      target: searchTarget,
      isFile: false,
      delta: "",
      exitCode,
      active,
      shielded: false,
    };
  }
  if (
    Boolean(displayPath) ||
    /\b(read|view|open|analyze|inspect)\b|读取|查看|分析/.test(lower)
  ) {
    return {
      id: ev.id,
      icon: "book_open",
      verb: active ? (en ? "Reading" : "正在读取") : en ? "Read" : "已读取",
      target: displayPath || labelTrim,
      isFile: true,
      delta: "",
      exitCode,
      active,
      shielded: false,
    };
  }
  if (/\b(list|ls|dir|tree)\b|列出|目录/.test(lower)) {
    return {
      id: ev.id,
      icon: "folder",
      verb: active ? (en ? "Listing" : "正在列出") : en ? "Listed" : "已列出",
      target: displayPath || labelTrim,
      isFile: false,
      delta: "",
      exitCode,
      active,
      shielded: false,
    };
  }
  return {
    id: ev.id,
    icon: "file_diff",
    verb: active ? (en ? "Running" : "执行中") : en ? "Tool" : "已调用",
    target: displayPath || ev.command || labelTrim,
    isFile: Boolean(displayPath),
    delta,
    exitCode,
    active,
    shielded: false,
  };
}

export function formatToolSummary(
  activities: readonly RunActivityEvent[],
  en = false,
): string {
  const rows = visibleToolActivities(activities);
  if (!rows.length) {
    return en ? "Waiting for tool calls…" : "等待工具调用…";
  }
  let reads = 0;
  let edits = 0;
  let cmds = 0;
  let searches = 0;
  let failed = 0;
  for (const ev of rows) {
    const tc = classifyToolCall(ev, en);
    if (tc.icon === "book_open") reads++;
    else if (tc.icon === "square_pen") edits++;
    else if (tc.icon === "terminal") cmds++;
    else if (tc.icon === "search") searches++;
    if (tc.exitCode !== null) failed++;
  }
  const parts: string[] = [];
  if (reads) parts.push(en ? `Read ${reads}` : `已读取 ${reads} 个文件`);
  if (edits) parts.push(en ? `Edited ${edits}` : `已编辑 ${edits} 个文件`);
  if (searches) parts.push(en ? `Searched ${searches}` : `已搜索 ${searches} 次`);
  if (cmds) parts.push(en ? `Ran ${cmds} cmd` : `已运行 ${cmds} 条命令`);
  if (failed) parts.push(en ? `${failed} failed` : `${failed} 项失败`);
  if (!parts.length) {
    return en
      ? `${rows.length} tool call(s)`
      : `已记录 ${rows.length} 项操作`;
  }
  return parts.join(" · ");
}
