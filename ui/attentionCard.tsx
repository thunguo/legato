import {
  Button as ActionButton,
  Input,
  Kbd,
} from "nsh-longbridge";
import { View, Text, Scroll, signal, linkedSignal, computed, effect } from "nsh";
import { DiffView, TextView } from "nsh/base";
import { RunResumeAction } from "./runResume";
import { interruptionEpoch } from "./stores/runResume.ts";
import { AgentMark } from "./agentMark";
import { ThreadLedgerSummary } from "./threadLedger";
import { mergeGate } from "./mergeLogic.ts";
import { MergeGateActions, MergeLog, mergeTitle } from "./mergeVerification";
import { MetricPill, RiskBadge, type RiskLevel } from "./surfaces";
import type {
  AttentionDecisionAction,
  AttentionItem,
  AttentionKind,
  AttentionMessage,
  ExitPlanAction,
  FailoverOfferEvent,
} from "./generated/protocol.ts";
import { type Client, nameOf } from "./client";
import { tr } from "./i18n/index.ts";
import { actionLayout, codeMetrics, diffStyles, markdownOptions, markdownStyles, radii } from "./design";
import { Icon, theme as t, text, muted, row } from "./common";
import {
  v2AttentionAsk,
  v2AttentionGet,
  v2AttentionMarkRead,
  v2AttentionResolve,
  v2AttentionRetrySummary,
  v2AttentionRewriteCommand,
  v2BudgetOverride,
} from "./v2Bridge";

export function canAllowSimilar(item: AttentionItem): boolean {
  return item.kind === "permission" || (
    item.kind === "mcp_tool_approval" && item.options.some(option => option.id === "allow_similar")
  );
}

export function kindLabel(kind: AttentionKind): string {
  switch (kind) {
    case "permission":
      return tr("权限确认", "Permission");
    case "question":
      return tr("执行者提问", "Question");
    case "human_gate":
      return tr("工作流审批", "Workflow Gate");
    case "candidate_pick":
      return tr("候选方案", "Pick Candidate");
    case "failover_offer":
      return tr("接力确认", "Failover Offer");
    case "mcp_tool_approval":
      return tr("MCP 工具审批", "MCP Tool Approval");
    case "mcp_elicitation":
      return tr("MCP 信息补充", "MCP Elicitation");
    case "mcp_sampling":
      return tr("MCP 采样确认", "MCP Sampling");
    case "run_completed":
      return tr("任务完成", "Run Completed");
    case "run_interrupted":
      return tr("任务已中断", "Run Interrupted");
    case "run_failed":
      return tr("任务失败", "Run Failed");
    case "handoff_done":
      return tr("自动接力", "Auto Handoff");
  }
}

export function kindAccentColor(item: AttentionItem): string {
  if (!item.blocking) {
    if (item.kind === "run_interrupted" || item.kind === "run_failed" || item.summary_state === "failed") return t().warning;
    if (item.kind === "handoff_done") return t().primary;
    return t().success;
  }
  switch (item.kind) {
    case "question":
    case "mcp_elicitation":
    case "candidate_pick":
    case "failover_offer":
      return t().primary;
    default:
      return t().warning;
  }
}

function formatRelativeTime(ms: number): string {
  const diff = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (diff < 60) return tr("刚刚", "Just now");
  if (diff < 3600) {
    const m = Math.floor(diff / 60);
    return tr(`${m} 分钟前`, `${m}m ago`);
  }
  if (diff < 86400) {
    const h = Math.floor(diff / 3600);
    return tr(`${h} 小时前`, `${h}h ago`);
  }
  const d = Math.floor(diff / 86400);
  return tr(`${d} 天前`, `${d}d ago`);
}

interface ParsedEvidence {
  command?: string;
  toolName?: string;
  filePath?: string;
  patch?: string;
  changedFiles?: string[];
  failover?: FailoverOfferEvent;
  fromSlot?: string;
  toSlot?: string;
  failureKind?: string;
  error?: string;
  budgetIncidentId?: string;
  rawPretty: string;
}

export function attentionRiskTier(item: AttentionItem): {
  level: RiskLevel;
  label: string;
  icon: string;
  rollbackSafe: boolean;
} {
  if (!item.blocking) {
    if (item.kind === "run_interrupted") {
      return { level: "write", label: tr("已中断", "Interrupted"), icon: "circle_alert", rollbackSafe: false };
    }
    if (item.kind === "run_failed") {
      return { level: "write", label: tr("运行失败", "Failed"), icon: "circle_alert", rollbackSafe: false };
    }
    return { level: "safe", label: tr("已完成", "Done"), icon: "shield_check", rollbackSafe: false };
  }
  const ev = parseEvidence(item.evidence_json);
  const cmd = (ev.command || "").toLowerCase();
  const haystack = `${item.title} ${item.question} ${cmd}`.toLowerCase();
  const isDestructive =
    item.options.some((o) => o.high_impact) ||
    /\b(rm\s+-rf|rm\s+-r|git\s+push|git\s+reset\s+--hard|drop\s+table|sudo\s+|chmod\s+-r|--force)\b/.test(
      haystack,
    );
  if (isDestructive) {
    return { level: "high", label: tr("高风险操作", "High Risk"), icon: "circle_alert", rollbackSafe: false };
  }
  if (
    item.kind === "permission" ||
    item.kind === "mcp_tool_approval" ||
    item.kind === "mcp_sampling" ||
    (item.kind === "human_gate" && (Boolean(ev.command) || Boolean(ev.filePath)))
  ) {
    return {
      level: "write",
      label: ev.command ? tr("执行命令", "Shell Exec") : tr("文件 / 工具写入", "Write / Tool"),
      icon: ev.command ? "terminal" : "file_diff",
      rollbackSafe: !ev.command || !/\b(curl|wget|ssh|scp|git\s+push)\b/.test(cmd),
    };
  }
  return { level: "info", label: tr("需你决策", "Decision"), icon: "circle_help", rollbackSafe: false };
}

function parseEvidence(raw: string): ParsedEvidence {
  try {
    const obj = JSON.parse(raw || "{}") as Record<string, unknown>;
    const input =
      obj.input && typeof obj.input === "object"
        ? (obj.input as Record<string, unknown>)
        : undefined;
    const toolCall =
      obj.toolCall && typeof obj.toolCall === "object"
        ? (obj.toolCall as Record<string, unknown>)
        : undefined;
    const rawInput =
      toolCall?.rawInput && typeof toolCall.rawInput === "object"
        ? (toolCall.rawInput as Record<string, unknown>)
        : undefined;
    const command =
      typeof obj.command === "string"
        ? obj.command
        : typeof input?.command === "string"
          ? input.command
          : typeof rawInput?.command === "string"
            ? rawInput.command
            : typeof rawInput?.CommandLine === "string"
              ? rawInput.CommandLine
              : undefined;
    const toolName =
      typeof obj.display_name === "string"
        ? obj.display_name
        : typeof obj.tool_name === "string"
          ? obj.tool_name
          : typeof toolCall?.name === "string"
            ? toolCall.name
            : typeof toolCall?.title === "string"
              ? toolCall.title
              : undefined;
    const filePath =
      typeof obj.file_path === "string"
        ? obj.file_path
        : typeof input?.file_path === "string"
          ? input.file_path
          : typeof input?.path === "string"
            ? input.path
            : typeof obj.grantRoot === "string" && obj.grantRoot
              ? obj.grantRoot
              : typeof rawInput?.Path === "string"
                ? rawInput.Path
                : undefined;
    const changedFiles = Array.isArray(obj.changed_files)
      ? obj.changed_files.filter((x): x is string => typeof x === "string")
      : undefined;
    const patch =
      typeof obj.patch === "string"
        ? obj.patch
        : typeof obj.diff === "string"
          ? obj.diff
          : typeof input?.patch === "string"
            ? input.patch
            : undefined;
    const failover =
      obj.suggested_slot && obj.from_slot
        ? (obj as unknown as FailoverOfferEvent)
        : undefined;
    return {
      command,
      toolName,
      filePath,
      patch,
      changedFiles,
      failover,
      fromSlot: typeof obj.from_slot === "string" ? obj.from_slot : undefined,
      toSlot: typeof obj.to_slot === "string" ? obj.to_slot : undefined,
      failureKind: typeof obj.failure_kind === "string" ? obj.failure_kind : undefined,
      error: typeof obj.error === "string" ? obj.error : undefined,
      budgetIncidentId:
        typeof obj.budget_incident_id === "string"
          ? obj.budget_incident_id
          : typeof obj.incident_id === "string"
            ? obj.incident_id
            : undefined,
      rawPretty: JSON.stringify(obj, null, 2),
    };
  } catch {
    return { rawPretty: raw || "{}" };
  }
}

function askStatusLabel(m: AttentionMessage): string {
  if (m.status === "answered") return tr("已回答", "Answered");
  if (m.status === "failed") return tr("回答失败", "Failed");
  if (m.mode === "queued") return tr("排队等待恢复", "Queued");
  return tr("旁路回答中…", "Answering…");
}

function deliveryStatusText(item: AttentionItem): {
  tone: "muted" | "warning" | "success" | "danger";
  label: string;
} | null {
  if (item.status === "expired") {
    return {
      tone: "muted",
      label: tr(
        `已过期 · ${item.expire_reason || "原执行进程已结束"}`,
        `Expired · ${item.expire_reason || "Target process ended"}`,
      ),
    };
  }
  if (item.status === "needs_redo") {
    return {
      tone: "warning",
      label: tr(
        `需要重新确认 · ${item.expire_reason || "底层条件已变化"}`,
        `Needs confirmation · ${item.expire_reason || "Underlying context changed"}`,
      ),
    };
  }
  if (item.status === "awaiting_delivery" || item.delivery_state === "queued") {
    return {
      tone: "warning",
      label: tr("决定已保存，正在送达执行者…", "Decision saved, delivering to agent…"),
    };
  }
  if (item.delivery_state === "failed") {
    return {
      tone: "danger",
      label: tr(
        `投递失败 · ${item.delivery_error || "目标执行进程不可达"}`,
        `Delivery failed · ${item.delivery_error || "Target process unreachable"}`,
      ),
    };
  }
  if (item.status === "resolved") {
    const noteReceipt =
      item.decision?.note_delivery === "queued_as_next_message"
        ? tr(
            ` · 补充说明已作为下一条消息发送给 ${nameOf(item.agent_id || "claude")}`,
            ` · Note queued as next message for ${nameOf(item.agent_id || "claude")}`,
          )
        : item.decision?.note_delivery === "inline_with_response"
          ? tr(" · 补充说明已随决定一并送回", " · Note delivered inline")
          : "";
    return {
      tone: "success",
      label: tr("已处理并送达执行者", "Resolved and delivered") + noteReceipt,
    };
  }
  return null;
}

export interface AttentionDetailProps {
  c: Client;
  item: AttentionItem;
  wide?: boolean;
  onResolved?: (summary: string) => void;
}

/**
 * Native macOS 27 Golden Gate full-pane detail canvas for any unified Attention Bus item:
 * - Centered comfortable reading column (maxWidth 680) on strict 4pt rhythm
 * - Scrollable reading context on top + anchored Decision Dock at bottom for blocking items
 * - Zero nested cards, zero decorative left bars, real Menlo monospace evidence sheets
 */
export function AttentionDetail(p: AttentionDetailProps) {
  const item = () => p.item;
  const wide = () => p.wide ?? true;
  const itemId = computed(() => item().id);
  const evidenceJson = computed(() => item().evidence_json);
  const evidence = computed(() => parseEvidence(evidenceJson()));
  const gate = computed(() => mergeGate(item()));

  const showRawEvidence = signal(false);
  const expandPrompt = signal(false);
  const showNoteField = signal(false);
  const selectedOption = signal("");
  const exitPlanAction = linkedSignal<ExitPlanAction>(() => {
    itemId();
    return "approve_switch_smart";
  });
  const answerText = signal("");
  const noteText = signal("");
  const editingCmd = linkedSignal<boolean>(() => {
    itemId();
    return false;
  });
  const cmdOverrideDraft = linkedSignal<string>(() => {
    itemId();
    return evidence().command ?? "";
  });
  const rewriteBusy = signal(false);
  const rewriteNote = linkedSignal<string>(() => {
    itemId();
    return "";
  });
  const askDraft = signal("");
  const busy = signal(false);
  const askBusy = signal(false);
  const retryBusy = signal(false);
  const conflictNotice = signal(false);
  const localError = signal("");

  async function handleRewriteCommand() {
    const rawCmd = (cmdOverrideDraft().trim() || evidence().command || "").trim();
    if (!rawCmd || rewriteBusy()) return;
    rewriteBusy.set(true);
    localError.set("");
    try {
      const res = await v2AttentionRewriteCommand({
        item_id: item().id,
        original_command: rawCmd,
        instruction: tr(
          "改写为更安全、作用域受限或干跑（dry-run）的等效命令",
          "Rewrite as a safer, scoped, or dry-run equivalent command",
        ),
      });
      cmdOverrideDraft.set(res.rewritten_command);
      editingCmd.set(true);
      rewriteNote.set(res.rationale);
    } catch (err) {
      localError.set(err instanceof Error ? err.message : String(err));
    } finally {
      rewriteBusy.set(false);
    }
  }

  // Auto-mark unread activity items as read on view without mutating local signals in-effect.
  effect(() => {
    const current = item();
    if (!current.blocking && current.read_at == null) {
      void v2AttentionMarkRead([current.id]).catch(() => {});
    }
  });

  const canAct = () =>
    item().blocking && (item().status === "pending" || item().status === "needs_redo");

  async function submitDecision(
    action: AttentionDecisionAction,
    opts?: { chosenNodeId?: string; optionIds?: string[] },
  ) {
    if (busy() || !canAct()) return;
    busy.set(true);
    localError.set("");
    conflictNotice.set(false);
    try {
      const current = item();
      const optionIds =
        opts?.optionIds ?? (selectedOption() ? [selectedOption()] : []);
      const origCmd = (evidence().command ?? "").trim();
      const draftCmd = cmdOverrideDraft().trim();
      const command_override =
        (action === "allow" || action === "allow_similar") &&
        draftCmd &&
        draftCmd !== origCmd
          ? draftCmd
          : undefined;
      const res = await v2AttentionResolve({
        item_id: current.id,
        expected_version: current.version,
        action,
        selected_option_ids: optionIds,
        answer_text: gate() ? undefined : answerText().trim() || undefined,
        note: gate() ? undefined : noteText().trim() || undefined,
        command_override: gate() ? undefined : command_override,
        exit_plan_action:
          current.kind === "human_gate" && !gate() && action === "allow"
            ? exitPlanAction()
            : undefined,
        chosen_node_id:
          opts?.chosenNodeId ??
          (action === "choose_candidate" ? selectedOption() || undefined : undefined),
      });
      if (res.conflict) {
        // Never wipe user's unsent draft on optimistic version conflict.
        conflictNotice.set(true);
        return;
      }
      noteText.set("");
      answerText.set("");
      const actionLabel = gate()
        ? action === "allow" ? tr("已请求强制合入", "Force merge requested")
          : action === "answer" ? tr("已请求 AI 修复", "AI repair requested") : tr("已取消合入", "Merge canceled")
        : action === "allow"
          ? tr("已允许", "Allowed")
          : action === "allow_similar"
            ? tr("已同类放行", "Allowed similar")
            : action === "deny" || action === "decline_failover"
              ? tr("已拒绝", "Denied")
              : action === "accept_failover"
                ? tr("已交接接力", "Failover accepted")
                : action === "choose_candidate"
                  ? tr("已采纳候选方案", "Candidate adopted")
                  : tr("已提交回答", "Answer submitted");
      const extraNote =
        res.item.decision?.note_delivery === "queued_as_next_message"
          ? tr(
              `（补充说明已作为下一条消息发送给 ${nameOf(current.agent_id || "claude")}）`,
              `(Note sent as next message to ${nameOf(current.agent_id || "claude")})`,
            )
          : "";
      p.onResolved?.(`${actionLabel} · ${gate() ? mergeTitle() : current.title}${extraNote}`);
    } catch (err) {
      localError.set(err instanceof Error ? err.message : String(err));
    } finally {
      busy.set(false);
    }
  }

  async function handleBudgetOverrideAndAllow() {
    const incId = evidence().budgetIncidentId;
    if (!incId || busy()) return;
    busy.set(true);
    localError.set("");
    try {
      await v2BudgetOverride({ incident_id: incId, extra_cents: 500 });
    } catch (err) {
      localError.set(err instanceof Error ? err.message : String(err));
      busy.set(false);
      return;
    }
    busy.set(false);
    await submitDecision("allow");
  }

  async function submitFollowupAsk() {
    const q = askDraft().trim();
    if (!q || askBusy()) return;
    askBusy.set(true);
    localError.set("");
    conflictNotice.set(false);
    try {
      const current = item();
      const res = await v2AttentionAsk({
        item_id: current.id,
        expected_version: current.version,
        question: q,
      });
      if (res.conflict) {
        conflictNotice.set(true);
        return;
      }
      askDraft.set("");
    } catch (err) {
      localError.set(err instanceof Error ? err.message : String(err));
    } finally {
      askBusy.set(false);
    }
  }

  async function handleRetrySummary() {
    if (retryBusy()) return;
    retryBusy.set(true);
    localError.set("");
    try {
      await v2AttentionRetrySummary(item().id);
    } catch (err) {
      localError.set(err instanceof Error ? err.message : String(err));
    } finally {
      retryBusy.set(false);
    }
  }

  async function refreshLatest() {
    conflictNotice.set(false);
    await v2AttentionGet(item().id).catch(() => {});
    await p.c.refresh(true);
  }

  const delivery = computed(() => deliveryStatusText(item()));
  const longPrompt = () => item().original_input.length > 180;
  const isPermissionKind = () =>
    item().kind === "permission" ||
    (item().kind === "human_gate" && !gate()) ||
    item().kind === "mcp_tool_approval" ||
    item().kind === "mcp_sampling";
  const isQuestionKind = () =>
    item().kind === "question" || item().kind === "mcp_elicitation";

  const heroTitle = () => {
    if (gate()) return mergeTitle();
    const it = item();
    if (it.kind === "run_interrupted") return it.thread_title || tr("继续任务", "Resume Run");
    if (!it.blocking && it.summary_state === "ready" && it.summary?.headline) {
      return it.summary.headline;
    }
    if (!it.blocking && it.summary_state === "failed") {
      return it.thread_title || it.title;
    }
    return it.title;
  };

  const slotSubtitle = () => {
    const it = item();
    const who = it.slot_label || (it.agent_id ? nameOf(it.agent_id) : "");
    if (!it.blocking && it.summary_state === "ready" && (it.summary?.generated_by_slot || it.summary?.generated_by_agent)) {
      const gen = it.summary.generated_by_slot || nameOf(it.summary.generated_by_agent || "");
      return tr(`由 ${gen} 生成摘要 · ${formatRelativeTime(it.updated_at)}`, `Summarized by ${gen} · ${formatRelativeTime(it.updated_at)}`);
    }
    return [who, formatRelativeTime(it.updated_at)].filter(Boolean).join(" · ");
  };

  const hasEvidence = () =>
    Boolean(
      evidence().command ||
        evidence().filePath ||
        evidence().patch ||
        evidence().toolName ||
        evidence().failover ||
        evidence().rawPretty !== "{}",
    );
  const risk = computed(() => attentionRiskTier(item()));

  const showQuestionLine = () => {
    const q = item().question.trim();
    return Boolean(q) && q !== item().title.trim();
  };

  return (
    <View
      testID={"attention-detail-" + item().id}
      style={{ flex: 1, minHeight: 0, flexDirection: "column" }}
    >
      {/* Upper Scrollable Reading Canvas */}
      <Scroll
        style={{ flex: 1 }}
        contentStyle={{
          paddingHorizontal: wide() ? 32 : 16,
          paddingTop: 22,
          paddingBottom: 36,
        }}
      >
        <View style={{ width: "100%", maxWidth: 680, alignSelf: "center", gap: 20 }}>
          {/* 1. Clean 3-row Semantic Header: Breadcrumb -> Hero Title -> Status & Slot */}
          <View style={{ gap: 8 }}>
            <View style={{ ...row, gap: 8, alignItems: "center" }}>
              <If
                when={item().agent_id}
                else={<Icon name="inbox" size={14} color={t().ink} />}
              >
                <AgentMark id={item().agent_id!} size={16} />
              </If>
              <Text style={{ ...muted(12.5, 400), flex: 1, numberOfLines: 1 }}>
                {[item().workspace_name, item().thread_title].filter(Boolean).join(" / ")}
              </Text>
              <ActionButton
                variant="ghost"
                size="sm"
                testID="attention-jump-source"
                accessibilityLabel={tr("回到原会话", "Jump to session")}
                onPress={() => p.c.openAttentionSource(item())}
                style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 8, height: 28 }]}
              >
                <Text style={text(12.5, 500, t().primary)}>
                  {tr("回到原会话", "Open Session")}
                </Text>
                <Icon name="arrow_right" size={13} color={t().primary} />
              </ActionButton>
            </View>

            <View style={{ gap: 6 }}>
              <Text
                style={{
                  ...text(20, 600),
                  lineHeight: 27,
                  letterSpacing: -0.3,
                }}
              >
                {heroTitle()}
              </Text>
              <View style={{ ...row, gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                <If when={item().blocking}>
                  <RiskBadge level={risk().level} label={risk().label} icon={risk().icon} />
                </If>
                <View style={{ ...row, gap: 6, alignItems: "center" }}>
                  <View
                    style={{
                      width: 6,
                      height: 6,
                      borderRadius: radii.round,
                      backgroundColor: kindAccentColor(item()),
                    }}
                  />
                  <Text style={text(12, 500, kindAccentColor(item()))}>
                    {kindLabel(item().kind)}
                  </Text>
                </View>
                <If when={item().kind !== "run_interrupted" && (item().axis_state === "limit_reached" || item().axis_state === "unknown")}>
                  <MetricPill
                    tone={item().axis_state === "limit_reached" ? "warning" : "neutral"}
                    label={
                      item().axis_state === "limit_reached"
                        ? tr("触发额度上限", "Limit Reached")
                        : tr("状态未知", "Unknown State")
                    }
                  />
                </If>
                <If when={risk().rollbackSafe && canAct()}>
                  <MetricPill
                    icon="shield_check"
                    tone="success"
                    label={tr("已开启快照 · 随时可回滚", "Snapshot on · Reversible")}
                  />
                </If>
                <If when={slotSubtitle()}>
                  <Text style={muted(12, 400)}>·</Text>
                  <Text style={muted(12, 400)}>{slotSubtitle()}</Text>
                </If>
              </View>
            </View>
          </View>

          <ThreadLedgerSummary c={p.c} threadId={item().thread_id} id={"attention-ledger-" + item().id} />

          {/* Status / Conflict / Error notices */}
          <If when={conflictNotice()}>
            <View
              role="alert"
              style={{
                ...row,
                gap: 12,
                paddingHorizontal: 14,
                paddingVertical: 10,
                borderRadius: radii.field,
                backgroundColor: t().fill,
                borderWidth: 1,
                borderColor: t().warning + "66",
              }}
            >
              <Icon name="circle_alert" size={15} color={t().warning} />
              <Text style={{ ...text(13, 500, t().warning), flex: 1, lineHeight: 19 }}>
                {tr(
                  "该请求已在别处更新，你的草稿已保留。刷新后再决定。",
                  "Updated elsewhere. Your draft is preserved—refresh to see the latest state.",
                )}
              </Text>
              <ActionButton variant="outline" size="xs" onPress={() => void refreshLatest()}>
                {tr("刷新状态", "Refresh")}
              </ActionButton>
            </View>
          </If>

          <If when={delivery()}>
            {(d) => (
              <View
                style={{
                  ...row,
                  gap: 8,
                  paddingHorizontal: 12,
                  paddingVertical: 8,
                  borderRadius: radii.field,
                  backgroundColor: t().fill,
                }}
              >
                <Icon
                  name={
                    d().tone === "success"
                      ? "check"
                      : d().tone === "danger" || d().tone === "warning"
                        ? "circle_alert"
                        : "clock_3"
                  }
                  size={14}
                  color={
                    d().tone === "success"
                      ? t().success
                      : d().tone === "danger"
                        ? t().danger
                        : d().tone === "warning"
                          ? t().warning
                          : t().muted
                  }
                />
                <Text
                  style={{
                    ...text(
                      12.5,
                      500,
                      d().tone === "success"
                        ? t().success
                        : d().tone === "danger"
                          ? t().danger
                          : d().tone === "warning"
                            ? t().warning
                            : t().muted,
                    ),
                    flex: 1,
                  }}
                >
                  {d().label}
                </Text>
              </View>
            )}
          </If>

          <If when={localError()}>
            <View role="alert" style={{ ...row, gap: 8 }}>
              <Icon name="circle_alert" size={14} color={t().danger} />
              <Text style={{ ...text(12.5, 500, t().danger), flex: 1 }}>{localError()}</Text>
            </View>
          </If>

          {/* 2. Original User Input — whisper-soft borderless context block */}
          <If when={item().original_input.trim()}>
            <View
              style={{
                gap: 5,
                paddingHorizontal: 14,
                paddingVertical: 11,
                borderRadius: radii.field,
                backgroundColor: t().fill,
              }}
            >
              <View style={{ ...row, gap: 6, alignItems: "center" }}>
                <Icon name="corner_down_right" size={12} color={t().muted} />
                <Text style={{ ...muted(11.5, 500), flex: 1 }}>
                  {tr("原始任务", "Original Request")}
                </Text>
                <If when={longPrompt()}>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    onPress={() => expandPrompt.update((v) => !v)}
                    style={[actionLayout.row, { paddingHorizontal: 4, height: 22 }]}
                  >
                    <Text style={text(11.5, 500, t().primary)}>
                      {expandPrompt() ? tr("收起", "Less") : tr("展开", "More")}
                    </Text>
                  </ActionButton>
                </If>
              </View>
              <Text
                style={{
                  ...text(13, 400, t().copy),
                  lineHeight: 20,
                  numberOfLines: longPrompt() && !expandPrompt() ? 3 : undefined,
                }}
              >
                {item().original_input}
              </Text>
            </View>
          </If>

          {/* ACTIVITY LANE: Model-generated structured summary (ZERO rule-concat fallback) */}
          <If when={!item().blocking}>
            <View style={{ gap: 20 }}>
              <If when={item().kind === "run_interrupted" && item().run_id}>
                <RunResumeAction c={p.c} runId={item().run_id!} threadId={item().thread_id} epoch={interruptionEpoch(item())} inbox />
              </If>
              <If when={item().kind === "handoff_done"}>
                <View style={{ gap: 8 }}>
                  <Text style={{ ...text(14, 400, t().ink), lineHeight: 22 }}>
                    {item().question}
                  </Text>
                  <If when={evidence().fromSlot && evidence().toSlot}>
                    <View
                      style={{
                        ...row,
                        gap: 8,
                        paddingHorizontal: 12,
                        paddingVertical: 10,
                        borderRadius: radii.field,
                        backgroundColor: t().fill,
                      }}
                    >
                      <Icon name="git_branch" size={14} color={t().primary} />
                      <Text style={text(13, 500, t().ink)}>
                        {`${evidence().fromSlot} → ${evidence().toSlot}`}
                      </Text>
                      <If when={evidence().failureKind}>
                        <Text style={muted(12, 400)}>{`· ${evidence().failureKind}`}</Text>
                      </If>
                    </View>
                  </If>
                </View>
              </If>

              <If when={item().kind === "run_completed" || item().kind === "run_failed"}>
                <View style={{ gap: 16 }}>
                  <If when={item().summary_state === "summarizing"}>
                    <View
                      style={{
                        ...row,
                        gap: 10,
                        paddingHorizontal: 14,
                        paddingVertical: 12,
                        borderRadius: radii.field,
                        backgroundColor: t().fill,
                      }}
                    >
                      <Icon name="activity" size={15} color={t().primary} />
                      <Text style={muted(13, 400)}>
                        {tr(
                          "正在由会话执行者生成结构化结果摘要…",
                          "Generating structured summary via session agent…",
                        )}
                      </Text>
                    </View>
                  </If>

                  <If when={item().summary_state === "ready" && item().summary}>
                    <View style={{ gap: 16 }}>
                      <Text style={{ ...text(14, 400, t().ink), lineHeight: 23 }}>
                        {item().summary!.summary}
                      </Text>

                      <If when={item().summary!.next_steps.length > 0}>
                        <View
                          style={{
                            gap: 10,
                            paddingTop: 16,
                            borderTopWidth: 1,
                            borderColor: t().line,
                          }}
                        >
                          <Text style={text(12, 500, t().muted)}>
                            {tr("建议下一步", "Suggested Next Steps")}
                          </Text>
                          <View style={{ gap: 7 }}>
                            <Each of={item().summary!.next_steps}>
                              {(step) => (
                                <View style={{ ...row, gap: 8, alignItems: "flex-start" }}>
                                  <View style={{ marginTop: 4 }}>
                                    <Icon name="chevron_right" size={13} color={t().primary} />
                                  </View>
                                  <Text style={{ ...text(13, 400, t().copy), flex: 1, lineHeight: 20 }}>
                                    {step()}
                                  </Text>
                                </View>
                              )}
                            </Each>
                          </View>
                        </View>
                      </If>
                    </View>
                  </If>

                  <If when={item().summary_state === "failed"}>
                    <View
                      style={{
                        gap: 10,
                        padding: 16,
                        borderRadius: radii.sheet,
                        backgroundColor: t().fill,
                        borderWidth: 1,
                        borderColor: t().line,
                      }}
                    >
                      <View style={{ ...row, gap: 10, alignItems: "center" }}>
                        <Icon name="circle_alert" size={16} color={t().warning} />
                        <Text style={{ ...text(13.5, 600, t().ink), flex: 1 }}>
                          {tr("摘要生成失败", "Summary generation failed")}
                        </Text>
                        <ActionButton
                          variant="outline"
                          size="sm"
                          testID="attention-retry-summary"
                          disabled={retryBusy()}
                          onPress={() => void handleRetrySummary()}
                          style={{ backgroundColor: t().raised }}
                        >
                          {retryBusy() ? tr("重试中…", "Retrying…") : tr("重试生成摘要", "Retry Summary")}
                        </ActionButton>
                      </View>
                      <If when={item().summary_error}>
                        <Text style={{ ...muted(12.5, 400), lineHeight: 19 }}>
                          {item().summary_error!}
                        </Text>
                      </If>
                    </View>
                  </If>

                  <If when={(evidence().changedFiles?.length ?? 0) > 0}>
                    <View
                      style={{
                        gap: 8,
                        paddingTop: 16,
                        borderTopWidth: 1,
                        borderColor: t().line,
                      }}
                    >
                      <Text style={text(12, 500, t().muted)}>
                        {tr("变更文件", "Changed Files")}
                      </Text>
                      <View
                        style={{
                          gap: 6,
                          paddingHorizontal: 12,
                          paddingVertical: 10,
                          borderRadius: radii.field,
                          backgroundColor: t().fill,
                        }}
                      >
                        <Each of={evidence().changedFiles || []}>
                          {(file) => (
                            <View style={{ ...row, gap: 8, alignItems: "center" }}>
                              <Icon name="file_diff" size={13} color={t().muted} />
                              <Text style={{ ...text(12, 400, t().copy), fontFamily: "Menlo", lineHeight: 18 }}>
                                {file()}
                              </Text>
                            </View>
                          )}
                        </Each>
                      </View>
                    </View>
                  </If>
                </View>
              </If>
            </View>
          </If>

          {/* ACTIONABLE LANE: 3. Decision & Consequence -> 4. Evidence -> 5. Controls -> 6. Follow-Up */}
          <If when={item().blocking}>
            <View style={{ gap: 20 }}>
              {/* 3. What needs deciding & calm impact callout */}
              <If when={gate()}>{g => <MergeLog id="merge-gate-log" log={g().log} workflow />}</If>
              <If when={!gate() && (showQuestionLine() || item().consequence.trim())}>
                <View style={{ gap: 6 }}>
                  <If when={showQuestionLine()}>
                    <If
                      when={/[`*_]/.test(item().question)}
                      else={
                        <Text style={{ ...text(14.5, 500, t().ink), lineHeight: 22 }}>
                          {item().question}
                        </Text>
                      }
                    >
                      <TextView
                        markdown={item().question}
                        selectable
                        links="report"
                        options={markdownOptions()}
                        styles={markdownStyles(true)}
                      />
                    </If>
                  </If>
                  <If when={item().consequence.trim()}>
                    <View style={{ ...row, gap: 7, alignItems: "flex-start" }}>
                      <View style={{ marginTop: 3 }}>
                        <Icon
                          name="circle_alert"
                          size={13.5}
                          color={isQuestionKind() ? t().muted : t().warning}
                        />
                      </View>
                      <Text style={{ ...muted(13, 400), flex: 1, lineHeight: 20 }}>
                        {item().consequence}
                      </Text>
                    </View>
                  </If>
                </View>
              </If>

              {/* 4. Structured Evidence Sheet (crisp Menlo Regular 400) */}
              <If when={!gate() && hasEvidence()}>
                <View
                  style={{
                    borderRadius: radii.sheet,
                    borderWidth: 1,
                    borderColor: t().line,
                    overflow: "hidden",
                    backgroundColor: t().raised,
                  }}
                >
                  {/* Unified evidence header bar */}
                  <View
                    style={{
                      ...row,
                      gap: 8,
                      paddingHorizontal: 12,
                      paddingVertical: 8,
                      backgroundColor: t().fill,
                      borderBottomWidth: evidence().command || evidence().failover || showRawEvidence() ? 1 : 0,
                      borderColor: t().line,
                    }}
                  >
                    <Icon
                      name={evidence().filePath && !evidence().command?.startsWith("cargo") ? "file_diff" : "terminal"}
                      size={13}
                      color={t().muted}
                    />
                    <If when={evidence().toolName}>
                      <Text style={text(12, 600, t().ink)}>{evidence().toolName!}</Text>
                    </If>
                    <Text
                      style={{
                        ...muted(12, 400),
                        fontFamily: "Menlo",
                        flex: 1,
                        numberOfLines: 1,
                      }}
                    >
                      {evidence().filePath || ""}
                    </Text>
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      onPress={() => showRawEvidence.update((v) => !v)}
                      style={[actionLayout.row, { ...row, gap: 3, paddingHorizontal: 6, height: 22 }]}
                    >
                      <Text style={muted(11.5, 500)}>
                        {showRawEvidence()
                          ? tr("收起载荷", "Hide JSON")
                          : tr("原始载荷", "Raw JSON")}
                      </Text>
                      <Icon
                        name={showRawEvidence() ? "chevron_up" : "chevron_down"}
                        size={11}
                        color={t().muted}
                      />
                    </ActionButton>
                  </View>

                  <If when={evidence().command}>
                    <View style={{ paddingHorizontal: 14, paddingVertical: 11, gap: 8 }}>
                      <If
                        when={editingCmd() && canAct()}
                        else={
                          <Text
                            style={{
                              ...text(12.5, 400, t().ink),
                              fontFamily: "Menlo",
                              lineHeight: 19,
                            }}
                          >
                            {cmdOverrideDraft() || evidence().command!}
                          </Text>
                        }
                      >
                        <Input
                          size="md"
                          cleanable={false}
                          testID="attention-command-override-input"
                          accessibilityLabel={tr("修改后执行命令", "Edited command override")}
                          value={cmdOverrideDraft()}
                          autoCorrect={false}
                          class="font-mono"
                          onChange={(e) => cmdOverrideDraft.set(e.value)}
                        />
                      </If>
                      <If when={canAct()}>
                        <View style={{ ...row, gap: 6, flexWrap: "wrap", alignItems: "center" }}>
                          <ActionButton
                            variant="ghost"
                            size="xs"
                            testID="attention-edit-command-btn"
                            onPress={() => editingCmd.update((v) => !v)}
                            style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6, height: 24 }]}
                          >
                            <Icon name="square_pen" size={11.5} color={t().muted} />
                            <Text style={muted(11.5, 500)}>
                              {editingCmd() ? tr("完成编辑", "Done Editing") : tr("行内微调命令", "Edit Command")}
                            </Text>
                          </ActionButton>
                          <ActionButton
                            variant="ghost"
                            size="xs"
                            testID="attention-rewrite-command-btn"
                            disabled={rewriteBusy()}
                            onPress={() => void handleRewriteCommand()}
                            style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6, height: 24 }]}
                          >
                            <Icon name="sparkles" size={11.5} color={t().primary} />
                            <Text style={text(11.5, 520, t().primary)}>
                              {rewriteBusy() ? tr("安全改写中…", "Rewriting…") : tr("安全改写建议", "Safe Rewrite")}
                            </Text>
                          </ActionButton>
                          <If when={cmdOverrideDraft().trim() !== (evidence().command ?? "").trim()}>
                            <Text style={text(11, 520, t().primary)}>
                              {tr("· 将以修改后的命令放行", "· Will run edited command")}
                            </Text>
                          </If>
                        </View>
                      </If>
                      <If when={rewriteNote()}>
                        <Text style={{ ...muted(11.5), lineHeight: 17 }}>{rewriteNote()}</Text>
                      </If>
                    </View>
                  </If>

                  <If when={evidence().patch}>
                    <View
                      style={{
                        maxHeight: 220,
                        borderTopWidth: evidence().command ? 1 : 0,
                        borderColor: t().line,
                      }}
                    >
                      <DiffView
                        {...codeMetrics}
                        styles={diffStyles()}
                        patch={evidence().patch!}
                        language={evidence().filePath || "diff"}
                        layout="unified"
                        lineNumbers
                        softWrap
                        style={{ height: 180 }}
                      />
                    </View>
                  </If>

                  <If when={evidence().failover}>
                    {(fo) => (
                      <View style={{ gap: 4, paddingHorizontal: 14, paddingVertical: 12 }}>
                        <Text style={text(13, 500)}>
                          {`${fo().from_slot.label || fo().from_slot.agent_id} → ${fo().suggested_slot.label || fo().suggested_slot.agent_id}`}
                        </Text>
                        <Text style={muted(12, 400)}>
                          {tr(
                            `已修改文件：${fo().changed_files_count} · 原因：${fo().reason}`,
                            `Changed files: ${fo().changed_files_count} · Reason: ${fo().reason}`,
                          )}
                        </Text>
                      </View>
                    )}
                  </If>

                  <If when={showRawEvidence()}>
                    <View
                      style={{
                        paddingHorizontal: 14,
                        paddingVertical: 10,
                        borderTopWidth: evidence().command || evidence().failover ? 1 : 0,
                        borderColor: t().line,
                        backgroundColor: t().fill,
                      }}
                    >
                      <Text style={{ ...muted(11.5, 400), fontFamily: "Menlo", lineHeight: 18 }}>
                        {evidence().rawPretty}
                      </Text>
                    </View>
                  </If>
                </View>
              </If>

              {/* 5. Per-kind interactive controls (tactile radio rows + compact custom input) */}
              <If when={canAct() && ((isQuestionKind() || item().kind === "candidate_pick") && item().options.length > 0 || isQuestionKind())}>
                <View style={{ gap: 8 }}>
                  <If when={(isQuestionKind() || item().kind === "candidate_pick") && item().options.length > 0}>
                    <View style={{ gap: 6 }}>
                      <Each of={item().options} key={(o) => o.id}>
                        {(opt) => {
                          const picked = () => selectedOption() === opt().id;
                          return (
                            <ActionButton
                              variant="ghost"
                              size="sm"
                              selected={picked()}
                              accessibilityLabel={opt().label}
                              onPress={() => selectedOption.set(opt().id)}
                              style={[
                                actionLayout.stack,
                                {
                                  paddingHorizontal: 13,
                                  paddingVertical: 9,
                                  borderRadius: radii.field,
                                  borderWidth: 1,
                                  borderColor: picked() ? t().primary : t().line,
                                  backgroundColor: picked() ? t().faint : t().raised,
                                },
                              ]}
                            >
                              <View style={{ ...row, gap: 10, width: "100%", alignItems: "flex-start" }}>
                                <View
                                  style={{
                                    width: 15,
                                    height: 15,
                                    marginTop: 2,
                                    borderRadius: radii.round,
                                    borderWidth: picked() ? 4.5 : 1.5,
                                    borderColor: picked() ? t().primary : t().muted,
                                    backgroundColor: t().paper,
                                  }}
                                />
                                <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                                  <Text style={text(13, picked() ? 600 : 500, t().ink)}>
                                    {opt().label}
                                  </Text>
                                  <If when={opt().description}>
                                    <Text style={{ ...muted(12, 400), lineHeight: 17 }}>
                                      {opt().description!}
                                    </Text>
                                  </If>
                                </View>
                              </View>
                            </ActionButton>
                          );
                        }}
                      </Each>
                    </View>
                  </If>

                  <If when={isQuestionKind()}>
                    <Input
                      testID="attention-answer-input"
                      accessibilityLabel={tr("输入回答", "Your answer")}
                      placeholder={tr(
                        "或直接输入自定义回答…",
                        "Or type a custom answer…",
                      )}
                      value={answerText()}
                      onChange={({ value }) => answerText.set(value)}
                      onSubmit={() => {
                        if (!busy() && (selectedOption() || answerText().trim())) {
                          void submitDecision("answer");
                        }
                      }}
                    />
                  </If>
                </View>
              </If>

              {/* 6. Follow-Up Thread (airy, conversational, zero nested cards) */}
              <View
                style={{
                  gap: 12,
                  paddingTop: 18,
                  borderTopWidth: 1,
                  borderColor: t().line,
                }}
              >
                <View style={{ ...row, justifyContent: "space-between", alignItems: "center", gap: 8 }}>
                  <Text style={text(12.5, 600, t().ink)}>
                    {tr("追问原执行者", "Follow-Up")}
                    {item().messages.length > 0 ? ` · ${item().messages.length}` : ""}
                  </Text>
                  <Text style={muted(11.5, 400)}>
                    {tr(
                      "只读旁路不改文件 · 消耗当前槽位 1 次调用",
                      "Read-only bypass · uses 1 turn on this slot",
                    )}
                  </Text>
                </View>

                <If when={item().messages.length > 0}>
                  <View style={{ gap: 10 }}>
                    <Each of={item().messages} key={(m) => m.id}>
                      {(msg) => (
                        <View style={{ gap: 6 }}>
                          <View style={{ ...row, gap: 8, alignItems: "center" }}>
                            <View
                              style={{
                                paddingHorizontal: 6,
                                paddingVertical: 2,
                                borderRadius: radii.small,
                                backgroundColor: t().faint,
                              }}
                            >
                              <Text style={text(11, 500, t().primary)}>{tr("追问", "Q")}</Text>
                            </View>
                            <Text style={{ ...text(13, 500, t().ink), flex: 1, lineHeight: 19 }}>
                              {msg().question}
                            </Text>
                            <Text
                              style={text(
                                11.5,
                                500,
                                msg().status === "answered"
                                  ? t().success
                                  : msg().status === "failed"
                                    ? t().danger
                                    : t().primary,
                              )}
                            >
                              {askStatusLabel(msg())}
                            </Text>
                          </View>
                          <If when={msg().answer_md}>
                            <View
                              style={{
                                paddingHorizontal: 14,
                                paddingVertical: 10,
                                borderRadius: radii.field,
                                backgroundColor: t().fill,
                              }}
                            >
                              <TextView
                                markdown={msg().answer_md!}
                                selectable
                                links="report"
                                options={markdownOptions()}
                                styles={markdownStyles(true)}
                              />
                            </View>
                          </If>
                        </View>
                      )}
                    </Each>
                  </View>
                </If>

                <If when={canAct()}>
                  <View style={{ ...row, gap: 8, alignItems: "center" }}>
                    <View style={{ flex: 1, minWidth: 0 }}>
                      <Input
                        testID="attention-ask-input"
                        accessibilityLabel={tr("追问输入框", "Follow-up question")}
                        placeholder={tr(
                          "拿不准影响范围？追问原执行者（不打断挂起中的原进程）…",
                          "Unsure about impact? Ask this agent without interrupting the paused run…",
                        )}
                        value={askDraft()}
                        onChange={({ value }) => askDraft.set(value)}
                        onSubmit={() => {
                          if (!askBusy() && askDraft().trim()) void submitFollowupAsk();
                        }}
                      />
                    </View>
                    <ActionButton
                      variant="secondary"
                      size="md"
                      testID="attention-ask-submit"
                      disabled={askBusy() || !askDraft().trim()}
                      onPress={() => void submitFollowupAsk()}
                    >
                      {askBusy() ? tr("追问中…", "Asking…") : tr("追问", "Ask")}
                    </ActionButton>
                  </View>
                </If>
              </View>
            </View>
          </If>
        </View>
      </Scroll>

      {/* 7 & 8. Anchored Bottom Decision Dock — always reachable, zero scroll hunting */}
      <If when={canAct()}>
        <View
          style={{
            borderTopWidth: 1,
            borderColor: t().line,
            backgroundColor: t().paper,
            paddingHorizontal: wide() ? 32 : 16,
            paddingVertical: 13,
          }}
        >
          <View style={{ width: "100%", maxWidth: 680, alignSelf: "center", gap: 10 }}>
            <If when={!gate() && (!isQuestionKind() || showNoteField() || Boolean(noteText().trim()))}>
              <Input
                testID="attention-note-input"
                accessibilityLabel={tr("补充说明", "Supplementary note")}
                placeholder={tr(
                  "补充说明（可选）— 协议支持则随决定送回，否则自动作为下一条消息发送",
                  "Supplementary note (optional) — sent inline if supported, else queued as next message",
                )}
                value={noteText()}
                onChange={({ value }) => noteText.set(value)}
              />
            </If>

            <View style={{ ...row, gap: 8, alignItems: "center", flexWrap: "wrap" }}>
              <If when={gate()}>
                <MergeGateActions id="merge-gate" item={item()} busy={busy()}
                  decide={(action, optionIds) => void submitDecision(action, { optionIds })} />
              </If>
              <If when={isPermissionKind()}>
                <If when={item().kind === "human_gate"}>
                  <View
                    testID="attention-exit-plan-modes"
                    style={{ ...row, gap: 6, width: "100%", flexWrap: "wrap", marginBottom: 4, alignItems: "center" }}
                  >
                    <Text style={muted(11.5, 520)}>{tr("批准后权限：", "Mode after approval:")}</Text>
                    <Each
                      of={[
                        { id: "approve_keep_mode" as ExitPlanAction, label: tr("保持原模式", "Keep Mode") },
                        { id: "approve_switch_smart" as ExitPlanAction, label: tr("切智能风控", "Switch Smart") },
                        { id: "approve_switch_auto" as ExitPlanAction, label: tr("切自动执行", "Switch Auto") },
                      ]}
                      key={(m) => m.id}
                    >
                      {(m) => {
                        const on = () => exitPlanAction() === m().id;
                        return (
                          <ActionButton
                            variant={on() ? "secondary" : "ghost"}
                            size="xs"
                            testID={"exit-plan-mode-" + m().id}
                            onPress={() => exitPlanAction.set(m().id)}
                            style={[
                              actionLayout.row,
                              {
                                paddingHorizontal: 8,
                                height: 24,
                                borderRadius: radii.tag,
                                borderWidth: 1,
                                borderColor: on() ? t().primaryBorder : t().line,
                              },
                            ]}
                          >
                            <Text style={text(11.5, on() ? 600 : 480, on() ? t().primary : t().muted)}>
                              {m().label}
                            </Text>
                          </ActionButton>
                        );
                      }}
                    </Each>
                  </View>
                </If>
                <If when={evidence().budgetIncidentId}>
                  <ActionButton
                    variant="default"
                    size="md"
                    testID="attention-budget-override"
                    disabled={busy()}
                    onPress={() => void handleBudgetOverrideAndAllow()}
                  >
                    {tr("+$5.00 提额并放行", "+$5.00 Override & Continue")}
                  </ActionButton>
                </If>
                <ActionButton
                  variant={evidence().budgetIncidentId ? "secondary" : "default"}
                  size="md"
                  testID="attention-allow"
                  disabled={busy()}
                  onPress={() => void submitDecision("allow")}
                >
                  {item().kind === "human_gate"
                    ? tr("批准继续", "Approve & Continue")
                    : tr("允许本次", "Allow Once")}
                </ActionButton>
                <If when={canAllowSimilar(item())}>
                  <ActionButton
                    variant="secondary"
                    size="md"
                    testID="attention-allow-similar"
                    disabled={busy()}
                    onPress={() => void submitDecision("allow_similar")}
                  >
                    {tr("本会话同类放行", "Allow Similar")}
                  </ActionButton>
                </If>
                <ActionButton
                  variant="outline"
                  size="md"
                  testID="attention-deny"
                  disabled={busy()}
                  onPress={() => void submitDecision("deny")}
                  style={{ borderColor: t().danger + "55" }}
                >
                  <Text style={text(13, 500, t().danger)}>{tr("拒绝", "Deny")}</Text>
                </ActionButton>
              </If>

              <If when={isQuestionKind()}>
                <ActionButton
                  variant="default"
                  size="md"
                  testID="attention-submit-answer"
                  disabled={busy() || (!selectedOption() && !answerText().trim())}
                  onPress={() => void submitDecision("answer")}
                >
                  {tr("提交回答", "Submit Answer")}
                </ActionButton>
                <ActionButton
                  variant="outline"
                  size="md"
                  testID="attention-deny"
                  disabled={busy()}
                  onPress={() => void submitDecision("deny")}
                >
                  {tr("取消提问", "Cancel")}
                </ActionButton>
                <If when={!showNoteField() && !noteText().trim()}>
                  <ActionButton
                    variant="ghost"
                    size="sm"
                    onPress={() => showNoteField.set(true)}
                    style={[actionLayout.row, { marginLeft: "auto", paddingHorizontal: 6, height: 28 }]}
                  >
                    <Text style={muted(12, 500)}>
                      {tr("+ 添加补充说明", "+ Add Note")}
                    </Text>
                  </ActionButton>
                </If>
              </If>

              <If when={item().kind === "candidate_pick"}>
                <ActionButton
                  variant="default"
                  size="md"
                  testID="attention-choose-candidate"
                  disabled={busy() || !selectedOption()}
                  onPress={() =>
                    void submitDecision("choose_candidate", {
                      chosenNodeId: selectedOption(),
                    })
                  }
                >
                  {tr("采纳所选方案", "Adopt Selected Candidate")}
                </ActionButton>
                <ActionButton
                  variant="outline"
                  size="md"
                  testID="attention-deny"
                  disabled={busy()}
                  onPress={() => void submitDecision("deny")}
                >
                  {tr("暂不采纳", "Dismiss")}
                </ActionButton>
              </If>

              <If when={item().kind === "failover_offer"}>
                <ActionButton
                  variant="default"
                  size="md"
                  testID="attention-accept-failover"
                  disabled={busy()}
                  onPress={() => void submitDecision("accept_failover")}
                >
                  {tr("一键带 Diff 接力继续", "Hand Off & Continue")}
                </ActionButton>
                <ActionButton
                  variant="outline"
                  size="md"
                  testID="attention-decline-failover"
                  disabled={busy()}
                  onPress={() => void submitDecision("decline_failover")}
                >
                  {tr("暂不接力", "Decline")}
                </ActionButton>
              </If>

              <If when={wide() && isPermissionKind()}>
                <View style={{ ...row, gap: 10, marginLeft: "auto", alignItems: "center" }}>
                  <View style={{ ...row, gap: 3, alignItems: "center" }}>
                    <Kbd>J</Kbd><Kbd>K</Kbd>
                    <Text style={muted(11)}>{tr("切换", "Nav")}</Text>
                  </View>
                  <View style={{ ...row, gap: 3, alignItems: "center" }}>
                    <Kbd>⌘↵</Kbd>
                    <Text style={muted(11)}>{tr("允许", "Allow")}</Text>
                  </View>
                  <View style={{ ...row, gap: 3, alignItems: "center" }}>
                    <Kbd>R</Kbd>
                    <Text style={muted(11)}>{tr("拒绝", "Deny")}</Text>
                  </View>
                </View>
              </If>
            </View>
          </View>
        </View>
      </If>
    </View>
  );
}

/**
 * Synced in-thread card for an active blocking AttentionItem inside `ui/chat.tsx`.
 * Calm hairline container matching Golden Gate restraint — never clashes with highlight washes.
 */
export function InlineAttentionCard(p: { c: Client; item: AttentionItem }) {
  const item = () => p.item;
  const evidence = computed(() => parseEvidence(item().evidence_json));
  const gate = computed(() => mergeGate(item()));
  const busy = signal(false);
  const answerText = signal("");
  const selectedOption = signal("");
  const errMsg = signal("");

  async function act(action: AttentionDecisionAction, chosenNodeId?: string, optionIds?: string[]) {
    if (busy()) return;
    busy.set(true);
    errMsg.set("");
    try {
      const res = await v2AttentionResolve({
        item_id: item().id,
        expected_version: item().version,
        action,
        selected_option_ids: optionIds ?? (selectedOption() ? [selectedOption()] : undefined),
        answer_text: gate() ? undefined : answerText().trim() || undefined,
        chosen_node_id: chosenNodeId,
      });
      if (res.conflict) {
        errMsg.set(tr("已在收件箱处理", "Already resolved in Inbox"));
      }
    } catch (e) {
      errMsg.set(e instanceof Error ? e.message : String(e));
    } finally {
      busy.set(false);
    }
  }

  return (
    <View
      testID={"inline-attention-" + item().id}
      style={{
        padding: 14,
        gap: 10,
        borderRadius: radii.sheet,
        borderWidth: 1,
        borderColor: t().line,
        backgroundColor: t().raised,
      }}
    >
      <View style={{ ...row, gap: 8, alignItems: "center" }}>
        <View
          style={{
            width: 7,
            height: 7,
            borderRadius: radii.round,
            backgroundColor: kindAccentColor(item()),
          }}
        />
        <Text style={text(12, 600, kindAccentColor(item()))}>{kindLabel(item().kind)}</Text>
        <Text style={{ ...text(13.5, 600, t().ink), flex: 1, numberOfLines: 1 }}>
          {gate() ? mergeTitle() : item().title}
        </Text>
        <ActionButton
          variant="ghost"
          size="xs"
          onPress={() => p.c.openInbox({ itemId: item().id })}
          style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6, height: 24 }]}
        >
          <Text style={text(12, 500, t().primary)}>
            {tr("在收件箱处理", "Open in Inbox")}
          </Text>
          <Icon name="arrow_right" size={12} color={t().primary} />
        </ActionButton>
      </View>

      <If when={gate()}>{g => <MergeLog id="merge-inline-log" log={g().log} workflow />}</If>
      <If when={!gate() && item().question.trim() && item().question.trim() !== item().title.trim()}>
        <If
          when={/[`*_]/.test(item().question)}
          else={<Text style={{ ...text(13, 400, t().copy), lineHeight: 20 }}>{item().question}</Text>}
        >
          <TextView
            markdown={item().question}
            selectable
            links="report"
            options={markdownOptions()}
            styles={markdownStyles(true)}
          />
        </If>
      </If>

      <If when={!gate() && item().consequence.trim()}>
        <View style={{ ...row, gap: 6, alignItems: "center" }}>
          <Icon name="circle_alert" size={13} color={t().warning} />
          <Text style={{ ...muted(12, 400), flex: 1, lineHeight: 18 }}>
            {item().consequence}
          </Text>
        </View>
      </If>

      <If when={evidence().command || evidence().filePath || evidence().toolName}>
        <View
          testID={"inline-evidence-" + item().id}
          style={{
            gap: 4,
            paddingHorizontal: 11,
            paddingVertical: 8,
            borderRadius: radii.field,
            borderWidth: 1,
            borderColor: t().line,
            backgroundColor: t().fill,
          }}
        >
          <If when={evidence().toolName || evidence().filePath}>
            <View style={{ ...row, gap: 6, alignItems: "center" }}>
              <Icon
                name={evidence().filePath && !evidence().command ? "files" : "terminal"}
                size={12}
                color={t().muted}
              />
              <If when={evidence().toolName}>
                <Text style={text(11.5, 600, t().ink)}>{evidence().toolName!}</Text>
              </If>
              <If when={evidence().filePath}>
                <Text style={{ fontFamily: "Menlo", fontSize: 11.5, color: t().muted, flex: 1, numberOfLines: 1 }}>
                  {evidence().filePath!}
                </Text>
              </If>
            </View>
          </If>
          <If when={evidence().command}>
            <Text style={{ fontFamily: "Menlo", fontSize: 12, lineHeight: 18, color: t().ink }}>
              $ {evidence().command!}
            </Text>
          </If>
        </View>
      </If>

      <If when={(item().kind === "question" || item().kind === "mcp_elicitation" || item().kind === "candidate_pick") && item().options.length > 0}>
        <View style={{ gap: 6 }}>
          <Each of={item().options} key={(o) => o.id}>
            {(opt) => {
              const picked = () => selectedOption() === opt().id;
              return (
                <ActionButton
                  variant="ghost"
                  size="sm"
                  selected={picked()}
                  onPress={() => selectedOption.set(opt().id)}
                  style={[
                    actionLayout.row,
                    {
                      ...row,
                      gap: 8,
                      paddingHorizontal: 10,
                      paddingVertical: 7,
                      borderRadius: radii.field,
                      borderWidth: 1,
                      borderColor: picked() ? t().primary : t().line,
                      backgroundColor: picked() ? t().faint : "transparent",
                    },
                  ]}
                >
                  <View
                    style={{
                      width: 14,
                      height: 14,
                      borderRadius: radii.round,
                      borderWidth: picked() ? 4 : 1.5,
                      borderColor: picked() ? t().primary : t().muted,
                    }}
                  />
                  <Text style={text(13, picked() ? 600 : 480, t().ink)}>{opt().label}</Text>
                </ActionButton>
              );
            }}
          </Each>
        </View>
      </If>

      <If when={item().kind === "question" || item().kind === "mcp_elicitation"}>
        <Input
          accessibilityLabel={tr("输入回答", "Answer")}
          placeholder={tr("输入回答…", "Type your answer…")}
          value={answerText()}
          onChange={({ value }) => answerText.set(value)}
        />
      </If>

      <If when={errMsg()}>
        <Text style={text(12, 500, t().warning)}>{errMsg()}</Text>
      </If>

      <View style={{ ...row, gap: 8, flexWrap: "wrap", paddingTop: 2 }}>
        <If when={gate()}>
          <MergeGateActions id="merge-inline" item={item()} busy={busy()}
            decide={(action, ids) => void act(action, undefined, ids)} />
        </If>
        <If when={item().kind === "permission" || (item().kind === "human_gate" && !gate()) || item().kind === "mcp_tool_approval" || item().kind === "mcp_sampling"}>
          <ActionButton variant="default" size="sm" disabled={busy()} onPress={() => void act("allow")}>
            {item().kind === "human_gate" ? tr("批准继续", "Approve") : tr("允许本次", "Allow")}
          </ActionButton>
          <If when={canAllowSimilar(item())}>
            <ActionButton testID={"inline-allow-similar-" + item().id} variant="secondary" size="sm" disabled={busy()} onPress={() => void act("allow_similar")}>
              {tr("同类放行", "Allow Similar")}
            </ActionButton>
          </If>
          <ActionButton
            variant="outline"
            size="sm"
            disabled={busy()}
            onPress={() => void act("deny")}
            style={{ borderColor: t().danger + "55" }}
          >
            <Text style={text(12.5, 500, t().danger)}>{tr("拒绝", "Deny")}</Text>
          </ActionButton>
        </If>

        <If when={item().kind === "question" || item().kind === "mcp_elicitation"}>
          <ActionButton
            variant="default"
            size="sm"
            disabled={busy() || (!selectedOption() && !answerText().trim())}
            onPress={() => void act("answer")}
          >
            {tr("提交回答", "Submit")}
          </ActionButton>
          <ActionButton variant="outline" size="sm" disabled={busy()} onPress={() => void act("deny")}>
            {tr("取消", "Cancel")}
          </ActionButton>
        </If>

        <If when={item().kind === "candidate_pick"}>
          <ActionButton
            variant="default"
            size="sm"
            disabled={busy() || !selectedOption()}
            onPress={() => void act("choose_candidate", selectedOption())}
          >
            {tr("采纳所选方案", "Adopt")}
          </ActionButton>
          <ActionButton variant="outline" size="sm" disabled={busy()} onPress={() => void act("deny")}>
            {tr("暂不采纳", "Dismiss")}
          </ActionButton>
        </If>

        <If when={item().kind === "failover_offer"}>
          <ActionButton variant="default" size="sm" disabled={busy()} onPress={() => void act("accept_failover")}>
            {tr("一键带 Diff 接力继续", "Hand Off & Continue")}
          </ActionButton>
          <ActionButton variant="outline" size="sm" disabled={busy()} onPress={() => void act("decline_failover")}>
            {tr("暂不接力", "Decline")}
          </ActionButton>
        </If>
      </View>
    </View>
  );
}
