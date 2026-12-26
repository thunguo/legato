export type OpKind = "analyzed" | "edited" | "ran" | "mcp" | "skill" | "git" | "tool";

export type ClassifiedOp = {
  kind: OpKind;
  verb: string;
  target: string;
  isFile: boolean;
  add: number;
  del: number;
  exitCode: number | null;
  sandboxed: boolean;
};

export type OperationLike = {
  kind: string;
  result: "active" | "unknown" | "failed" | "success" | "retried";
  data: {
    label: string;
    via?: string;
    path?: string;
    body?: string;
    tail?: string;
  };
};

export const shellPattern =
  /^(?:运行\s+)?(?:(?:[a-z]:)?[^\s"']*[\\/])?(?:zsh|bash|sh|fish|pwsh|powershell|cmd)(?:\.exe)?(?:\s|$)/i;

export function operationName(label: string, via?: string): string {
  if (via === "Codex 原生" || shellPattern.test(label) || /^运行\s/.test(label)) return "运行命令";
  if (/^(?:原生\s*)?(?:Read\b|读取|只读参考)/i.test(label)) return "读取文件";
  if (/^(?:原生\s*)?(?:搜索|列出|Grep\b|Glob\b)/i.test(label)) return "查找文件";
  if (/^(?:原生\s*)?(?:Edit\b|Write\b|写入|修改|新建目录|移动|补丁)/i.test(label)) return "修改文件";
  if (/^Git · /.test(label)) return "Git 操作";
  if (/^MCP · /.test(label)) return "调用 MCP 工具";
  return "工具调用";
}

// Detail rows identify the executable only. Never include paths, arguments or script bodies.
export function executable(label: string): string | undefined {
  const command = label
    .replace(/^运行\s+/, "")
    .replace(/^(?:[^\s"']*[\\/])?(?:bash|zsh|sh|fish)\s+-[ilf]*c\s+["']?/i, "");
  return /^(?:[^\s"']*[\\/])?([a-z][a-z0-9_.+-]{0,31})(?=$|[\s"';|&])/i.exec(command)?.[1];
}

export function shortTitle(label: string, via?: string): string {
  const name = operationName(label, via);
  if (name === "运行命令") {
    const program = executable(label);
    return program ? "运行 " + program : name;
  }
  if (!label || label.length > 72 || /[\r\n]/.test(label)) return name;
  return label;
}

export function burstSummary(items: { label: string; via?: string }[]): string {
  const names = new Set(items.map((item) => operationName(item.label, item.via)));
  const phrase = [
    names.has("读取文件") || names.has("查找文件") ? "已读取文件" : "",
    names.has("运行命令") ? "运行了命令" : "",
    names.has("修改文件") ? "已修改文件" : "",
    names.has("Git 操作") ? "执行了 Git" : "",
    names.has("调用 MCP 工具") || names.has("工具调用") ? "使用了工具" : "",
  ]
    .filter(Boolean)
    .join("");
  return phrase || "已使用工具";
}

function countDiffLines(body?: string): { add: number; del: number } {
  if (!body) return { add: 0, del: 0 };
  let add = 0;
  let del = 0;
  for (const line of body.split("\n")) {
    if (line.startsWith("+") && !line.startsWith("+++")) add++;
    else if (line.startsWith("-") && !line.startsWith("---")) del++;
  }
  return { add, del };
}

function parseOpExitCode(body?: string, failed?: boolean): number | null {
  if (body) {
    const m = body.match(/exit(?:ed)?(?:\s+with)?(?:\s+code)?\s+(-?\d+)/i);
    if (m) {
      const n = Number(m[1]);
      if (Number.isFinite(n) && n !== 0) return n;
    }
  }
  return failed ? 1 : null;
}

export function classifyOperation(op: OperationLike): ClassifiedOp {
  const label = (op.data.label || "").trim();
  const via = op.data.via;
  const path = (op.data.path || "").trim();
  const failed = op.result === "failed";
  const active = op.result === "active";
  const exitCode = parseOpExitCode(op.data.body || op.data.tail, failed);

  if (/^MCP\s*·\s*/i.test(label)) {
    return {
      kind: "mcp",
      verb: "MCP",
      target: label.replace(/^MCP\s*·\s*/i, "").trim() || label,
      isFile: false,
      add: 0,
      del: 0,
      exitCode,
      sandboxed: false,
    };
  }
  if (/^(?:Skill\s*·\s*|\$)/i.test(label)) {
    return {
      kind: "skill",
      verb: "Skill",
      target: label.replace(/^(?:Skill\s*·\s*|\$)/i, "").trim() || label,
      isFile: false,
      add: 0,
      del: 0,
      exitCode,
      sandboxed: false,
    };
  }
  if (/^Git\s*·\s*/i.test(label) || /^(?:运行\s+)?git\s+/i.test(label)) {
    return {
      kind: "git",
      verb: "Git",
      target: label.replace(/^(?:Git\s*·\s*|运行\s+)/i, "").trim() || label,
      isFile: false,
      add: 0,
      del: 0,
      exitCode,
      sandboxed: false,
    };
  }
  if (op.kind === "diff" || operationName(label, via) === "修改文件") {
    const { add, del } = countDiffLines(op.data.body);
    return {
      kind: "edited",
      verb: active ? "Editing" : "Edited",
      target:
        path ||
        label.replace(/^(?:原生\s*)?(?:Edit|Write|写入|修改|补丁)\s*/i, "").trim() ||
        label,
      isFile: true,
      add,
      del,
      exitCode,
      sandboxed: false,
    };
  }
  const opName = operationName(label, via);
  if (opName === "读取文件" || opName === "查找文件") {
    return {
      kind: "analyzed",
      verb: active ? "Analyzing" : "Analyzed",
      target:
        path ||
        label.replace(/^(?:原生\s*)?(?:Read|读取|只读参考|搜索|列出|Grep|Glob)\s*/i, "").trim() ||
        label,
      isFile: true,
      add: 0,
      del: 0,
      exitCode,
      sandboxed: false,
    };
  }
  if (opName === "运行命令") {
    const exe = executable(label);
    return {
      kind: "ran",
      verb: active ? "Running" : "Ran",
      target: exe || shortTitle(label, via),
      isFile: false,
      add: 0,
      del: 0,
      exitCode,
      sandboxed: !failed,
    };
  }
  return {
    kind: "tool",
    verb: active ? "Running" : "Tool",
    target: path || shortTitle(label, via),
    isFile: Boolean(path),
    add: 0,
    del: 0,
    exitCode,
    sandboxed: false,
  };
}

/**
 * Semantic phase headline for grouped tool calls (Codex / Antigravity style):
 * replaces robotic operation counts with a concise human-readable intent sentence.
 */
export function formatBurstHeadline(
  ops: OperationLike[],
  running = false,
  en = false,
): string {
  const t = (zh: string, english: string) => (en ? english : zh);
  if (!ops.length) return t("执行工具", "Tool calls");
  const classified = ops.map(classifyOperation);
  if (running) {
    const activeIdx = ops.findIndex((o) => o.result === "active");
    const cur = classified[activeIdx >= 0 ? activeIdx : classified.length - 1]!;
    const shortTarget = cur.target.split("/").pop() || cur.target;
    if (cur.kind === "analyzed") return t(`正在检查 ${shortTarget}`, `Analyzing ${shortTarget}`);
    if (cur.kind === "edited") return t(`正在编辑 ${shortTarget}`, `Editing ${shortTarget}`);
    if (cur.kind === "ran") return t("正在运行命令", "Running command");
    if (cur.kind === "mcp") return t(`正在调用 ${shortTarget}`, `Calling ${shortTarget}`);
    if (cur.kind === "git") return t("正在执行 Git 操作", "Running Git");
    return t("正在执行工具", "Running tools");
  }
  const analyzed = classified.filter((c) => c.kind === "analyzed");
  const edited = classified.filter((c) => c.kind === "edited");
  const ran = classified.filter((c) => c.kind === "ran");
  const mcp = classified.filter((c) => c.kind === "mcp");
  const git = classified.filter((c) => c.kind === "git");
  const skill = classified.filter((c) => c.kind === "skill");

  const parts: string[] = [];
  if (mcp.length)
    parts.push(t(`调用 ${mcp[0]!.target.split("·")[0]?.trim() || "MCP"}`, "called MCP"));
  if (skill.length) parts.push(t("加载技能规范", "loaded skill"));
  if (analyzed.length === 1) {
    const f = analyzed[0]!.target.split("/").pop() || analyzed[0]!.target;
    parts.push(t(`检查 ${f}`, `analyzed ${f}`));
  } else if (analyzed.length > 1) {
    parts.push(t(`核对 ${analyzed.length} 个文件`, `analyzed ${analyzed.length} files`));
  }
  if (git.length) parts.push(t("核对 Git 差异", "checked git diff"));
  if (edited.length === 1) {
    const f = edited[0]!.target.split("/").pop() || edited[0]!.target;
    parts.push(t(`编辑 ${f}`, `edited ${f}`));
  } else if (edited.length > 1) {
    parts.push(t(`修改 ${edited.length} 个文件`, `edited ${edited.length} files`));
  }
  if (ran.length === 1) {
    const cmd = ran[0]!.target.split(/\s+/).slice(0, 2).join(" ");
    parts.push(t(`运行 ${cmd}`, `ran ${cmd}`));
  } else if (ran.length > 1) {
    parts.push(t(`运行 ${ran.length} 条命令`, `ran ${ran.length} commands`));
  }
  if (!parts.length) return burstSummary(ops.map((o) => ({ label: o.data.label, via: o.data.via })));
  return t("已", "") + parts.slice(0, 3).join(t("、", ", "));
}

const errorLinePattern =
  /(?:FAILED|panicked at|SQLite Error|Error\b|ERR!|Exception|Traceback|Exited\s+[1-9]|exit status [1-9]|AssertionError|TypeError|SyntaxError)/;

export function splitOutputErrorLines(raw: string): { text: string; isError: boolean }[] {
  return raw.split(/\r?\n/).map((line) => ({
    text: line,
    isError: errorLinePattern.test(line),
  }));
}

export type V2ActivityLike = {
  id: string;
  node_id: string;
  kind:
    | "thinking_delta"
    | "tool_started"
    | "tool_output_delta"
    | "tool_finished"
    | "file_changed"
    | "sandbox_auto_allowed";
  label: string;
  detail?: string | null;
  path?: string | null;
  command?: string | null;
  status?: string | null;
  duration_ms?: number | null;
  additions?: number | null;
  deletions?: number | null;
  created_at: number;
};

export type ThinkingTraceSummary = {
  text: string;
  seconds: number;
  hasThinking: boolean;
  thinkingNow: boolean;
};

export function extractThinkingTrace(
  events: readonly V2ActivityLike[],
  active = false,
): ThinkingTraceSummary {
  const bursts: string[] = [];
  let currentBurst = "";
  let minTs = Number.POSITIVE_INFINITY;
  let maxTs = 0;
  let maxDurMs = 0;
  let sawThinking = false;
  for (const ev of events) {
    if (ev.kind === "thinking_delta") {
      sawThinking = true;
      if (ev.detail) currentBurst += ev.detail;
      if (ev.created_at > 0) {
        if (ev.created_at < minTs) minTs = ev.created_at;
        if (ev.created_at > maxTs) maxTs = ev.created_at;
      }
      if (ev.duration_ms && ev.duration_ms > maxDurMs) maxDurMs = ev.duration_ms;
    } else if (currentBurst.trim()) {
      bursts.push(currentBurst.trim());
      currentBurst = "";
    }
  }
  if (currentBurst.trim()) bursts.push(currentBurst.trim());
  if (!sawThinking) {
    return { text: "", seconds: 0, hasThinking: false, thinkingNow: false };
  }
  const spanMs = Math.max(maxDurMs, maxTs > minTs ? maxTs - minTs : 0);
  const seconds = spanMs >= 1000 ? Math.max(1, Math.round(spanMs / 1000)) : 0;
  const last = events[events.length - 1];
  const thinkingNow = active && last?.kind === "thinking_delta";
  return {
    text: bursts.join("\n\n").trim(),
    seconds,
    hasThinking: true,
    thinkingNow,
  };
}

export type TimelineToolKind =
  | "analyzed"
  | "edited"
  | "ran"
  | "mcp"
  | "skill"
  | "git"
  | "subagent"
  | "tool";

export type TimelineToolRow = {
  id: string;
  kind: TimelineToolKind;
  verb: string;
  target: string;
  fullPath: string;
  add: number;
  del: number;
  failed: boolean;
  exitCode: number | null;
  active: boolean;
  sandboxed: boolean;
  durationLabel: string;
  command: string;
  detail: string;
};

function compactV2Path(raw?: string | null): string {
  const cleaned = (raw ?? "").trim();
  if (!cleaned || cleaned === "." || cleaned === "./") return "";
  const parts = cleaned.replace(/\\/g, "/").split("/").filter(Boolean);
  if (parts.length <= 3) return parts.join("/");
  return parts.slice(-3).join("/");
}

function formatDurationMs(ms?: number | null): string {
  if (!ms || ms <= 0) return "";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)}s`;
  const m = Math.floor(ms / 60_000);
  const s = Math.round((ms % 60_000) / 1000);
  return `${m}m ${s}s`;
}

function singleLineCommandTarget(raw: string): string {
  const firstLine =
    raw
      .split(/\r?\n/)
      .map((s) => s.trim())
      .find(Boolean) || raw.trim();
  return firstLine.length > 92 ? `${firstLine.slice(0, 90)}…` : firstLine;
}

export function classifyV2Activity(
  ev: V2ActivityLike,
  terminal = false,
): TimelineToolRow {
  const label = (ev.label || "").trim();
  const labelLower = label.toLowerCase();
  const command = (ev.command || "").trim();
  const detail = (ev.detail || "").trim();
  const rawPath = (ev.path || "").trim();
  const fullPath = rawPath && rawPath !== "." && rawPath !== "./" ? rawPath : "";
  const path = compactV2Path(ev.path);
  const looksLikeFile =
    Boolean(path) ||
    (!command &&
      !/\s/.test(label) &&
      /\.[a-z0-9]{1,8}$/i.test(label));
  const lower = `${label} ${command} ${detail}`.toLowerCase();
  const active =
    !terminal &&
    (ev.kind === "tool_started" ||
      ev.status === "running" ||
      ev.status === "in_progress");
  const statusFailed = ev.status === "failed" || ev.status === "error";
  const exitMatch = `${ev.status ?? ""} ${detail}`.match(
    /exit(?:ed)?(?:\s+with)?(?:\s+code)?\s+(-?\d+)/i,
  );
  const parsedExit = exitMatch ? Number(exitMatch[1]) : null;
  const exitCode =
    parsedExit !== null && Number.isFinite(parsedExit) && parsedExit !== 0
      ? parsedExit
      : statusFailed
        ? 1
        : null;
  const failed = statusFailed || exitCode !== null;
  const add = ev.additions ?? 0;
  const del = ev.deletions ?? 0;
  const durationLabel = formatDurationMs(ev.duration_ms);

  if (/^mcp__|^mcp\s*·/i.test(label) || /\bmcp\b/.test(labelLower)) {
    const cleanTarget = label
      .replace(/^mcp__/i, "")
      .replace(/__/g, "/")
      .replace(/^mcp\s*·\s*/i, "")
      .trim();
    return {
      id: ev.id,
      kind: "mcp",
      verb: "MCP",
      target: cleanTarget || label,
      fullPath,
      add: 0,
      del: 0,
      failed,
      exitCode,
      active,
      sandboxed: false,
      durationLabel,
      command,
      detail,
    };
  }
  if (/^(?:skill\s*·|\$)/i.test(label) || labelLower === "skill") {
    return {
      id: ev.id,
      kind: "skill",
      verb: "Skill",
      target:
        detail ||
        label.replace(/^(?:skill\s*·\s*|\$)/i, "").trim() ||
        label,
      fullPath,
      add: 0,
      del: 0,
      failed,
      exitCode,
      active,
      sandboxed: false,
      durationLabel,
      command,
      detail,
    };
  }
  if (
    /^git\s*·/i.test(label) ||
    /^git\s+/i.test(command) ||
    /^(?:运行\s+)?git\s+/i.test(label)
  ) {
    return {
      id: ev.id,
      kind: "git",
      verb: "Git",
      target: singleLineCommandTarget(
        command ||
          label.replace(/^(?:git\s*·\s*|运行\s+)/i, "").trim() ||
          label,
      ),
      fullPath,
      add: 0,
      del: 0,
      failed,
      exitCode,
      active,
      sandboxed: false,
      durationLabel,
      command,
      detail,
    };
  }
  if (
    ev.kind === "file_changed" ||
    /\b(edit|write|multiedit|patch|update_file|create_file|apply_patch)\b|编辑|写入|修改/.test(
      labelLower,
    )
  ) {
    return {
      id: ev.id,
      kind: "edited",
      verb: active ? "Editing" : "Edited",
      target:
        path ||
        label.replace(/^(?:Modified|Edit|Write|写入|修改)\s+/i, "").trim() ||
        label,
      fullPath,
      add,
      del,
      failed,
      exitCode,
      active,
      sandboxed: false,
      durationLabel,
      command,
      detail,
    };
  }
  // Check pure file/read paths BEFORE shell keyword heuristics so filenames like `Cargo.toml`
  // or `node.ts` are never misclassified as `Ran Cargo.toml`.
  if (
    looksLikeFile &&
    !command &&
    ev.kind !== "sandbox_auto_allowed" &&
    !/^(?:bash|sh|zsh|shell|terminal|command|exec|run)$/i.test(labelLower)
  ) {
    return {
      id: ev.id,
      kind: "analyzed",
      verb: active ? "Analyzing" : "Analyzed",
      target: path || label,
      fullPath,
      add: 0,
      del: 0,
      failed,
      exitCode,
      active,
      sandboxed: false,
      durationLabel,
      command,
      detail,
    };
  }
  if (
    Boolean(command) ||
    ev.kind === "sandbox_auto_allowed" ||
    /^(?:bash|sh|zsh|shell|terminal|command|exec|run)$/i.test(labelLower) ||
    /\b(bash|shell|cargo|npm|pnpm|pytest|node|python3?|rg|ls|find|curl)\b/.test(
      lower,
    )
  ) {
    return {
      id: ev.id,
      kind: "ran",
      verb: active ? "Running" : "Ran",
      target: singleLineCommandTarget(command || label),
      fullPath,
      add: 0,
      del: 0,
      failed,
      exitCode,
      active,
      sandboxed: !failed && !active,
      durationLabel,
      command,
      detail,
    };
  }
  if (
    /^(?:task|agent|subagent|delegate|dispatch|explore)$/i.test(labelLower) ||
    detail.toLowerCase() === "subagent"
  ) {
    return {
      id: ev.id,
      kind: "subagent",
      verb: "Subagent",
      target:
        /^(?:task|agent|subagent)$/i.test(labelLower)
          ? "delegated task"
          : label,
      fullPath,
      add: 0,
      del: 0,
      failed,
      exitCode,
      active,
      sandboxed: false,
      durationLabel,
      command,
      detail,
    };
  }
  if (
    Boolean(path) ||
    /\b(read|view|open|analyze|inspect|glob|grep|search|list|ls|tree|find)\b|读取|查看|搜索|查找|列出|目录/.test(
      labelLower,
    )
  ) {
    const cleanTarget =
      path ||
      (detail && detail.length <= 72 ? detail : "") ||
      (/^(?:glob|grep|search|list|read)$/i.test(labelLower)
        ? "workspace"
        : label);
    return {
      id: ev.id,
      kind: "analyzed",
      verb: active ? "Analyzing" : "Analyzed",
      target: cleanTarget,
      fullPath,
      add: 0,
      del: 0,
      failed,
      exitCode,
      active,
      sandboxed: false,
      durationLabel,
      command,
      detail,
    };
  }
  return {
    id: ev.id,
    kind: "tool",
    verb: active ? "Running" : "Tool",
    target: path || command || label || "tool",
    fullPath,
    add,
    del,
    failed,
    exitCode,
    active,
    sandboxed: false,
    durationLabel,
    command,
    detail,
  };
}

export function formatV2BurstHeadline(
  rows: readonly TimelineToolRow[],
  active = false,
  en = false,
): string {
  const t = (zh: string, english: string) => (en ? english : zh);
  if (!rows.length) return t("执行工具", "Tool calls");
  if (active) {
    const cur =
      [...rows].reverse().find((r) => r.active) ?? rows[rows.length - 1]!;
    const shortTarget = cur.target.split("/").pop() || cur.target;
    if (cur.kind === "analyzed")
      return t(`正在检查 ${shortTarget}`, `Analyzing ${shortTarget}`);
    if (cur.kind === "edited")
      return t(`正在编辑 ${shortTarget}`, `Editing ${shortTarget}`);
    if (cur.kind === "ran") return t("正在运行命令", "Running command");
    if (cur.kind === "mcp")
      return t(`正在调用 ${shortTarget}`, `Calling ${shortTarget}`);
    if (cur.kind === "skill")
      return t(`正在加载 ${shortTarget}`, `Loading ${shortTarget}`);
    if (cur.kind === "git") return t("正在执行 Git 操作", "Running Git");
    if (cur.kind === "subagent") return t("正在执行子任务", "Running subagent");
    return t("正在执行工具", "Running tools");
  }
  const analyzed = rows.filter((r) => r.kind === "analyzed");
  const edited = rows.filter((r) => r.kind === "edited");
  const ran = rows.filter((r) => r.kind === "ran");
  const mcp = rows.filter((r) => r.kind === "mcp");
  const skill = rows.filter((r) => r.kind === "skill");
  const git = rows.filter((r) => r.kind === "git");
  const subagent = rows.filter((r) => r.kind === "subagent");

  const parts: string[] = [];
  if (mcp.length) {
    const server = mcp[0]!.target.split(/[/:·]/)[0]?.trim() || "MCP";
    parts.push(t(`调用 ${server}`, `called ${server}`));
  }
  if (skill.length) parts.push(t("加载技能规范", "loaded skill"));
  if (analyzed.length === 1) {
    const f = analyzed[0]!.target.split("/").pop() || analyzed[0]!.target;
    parts.push(t(`检查 ${f}`, `analyzed ${f}`));
  } else if (analyzed.length > 1) {
    parts.push(t(`核对 ${analyzed.length} 个文件`, `analyzed ${analyzed.length} files`));
  }
  if (git.length) parts.push(t("核对 Git 差异", "checked git diff"));
  if (edited.length === 1) {
    const f = edited[0]!.target.split("/").pop() || edited[0]!.target;
    parts.push(t(`编辑 ${f}`, `edited ${f}`));
  } else if (edited.length > 1) {
    parts.push(t(`修改 ${edited.length} 个文件`, `edited ${edited.length} files`));
  }
  if (ran.length === 1) {
    const cmd = ran[0]!.target.split(/\s+/).slice(0, 2).join(" ");
    parts.push(t(`运行 ${cmd}`, `ran ${cmd}`));
  } else if (ran.length > 1) {
    parts.push(t(`运行 ${ran.length} 条命令`, `ran ${ran.length} commands`));
  }
  if (subagent.length) {
    parts.push(t(`调度 ${subagent.length} 个子任务`, `ran ${subagent.length} subagent(s)`));
  }
  if (!parts.length) {
    return t(`已完成 ${rows.length} 项操作`, `Completed ${rows.length} step(s)`);
  }
  return t("已", "") + parts.slice(0, 3).join(t("、", ", "));
}
