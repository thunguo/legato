import { Button as ActionButton, Input } from "nsh-longbridge";
import { View, Text, Scroll, computed, effect, linkedSignal, signal } from "nsh";
import type {
  ContextReceiptDetail,
  DiscussionRoom,
  MemoryPreviewInjectionResult,
  PermissionMode,
  Run,
  SessionGoalConfig,
  SubRunDelegateMode,
  SubRunDelegateRecord,
  ThreadLedger,
  WorktreeLeaseRecord,
} from "./generated/protocol.ts";
import { actionLayout, radii } from "./design";
import { AgentMark } from "./agentMark";
import { Empty, Icon, muted, row, tabular, text, theme as t } from "./common";
import { MetricPill } from "./surfaces";
import { LedgerDetails } from "./threadLedger";
import { tr } from "./i18n/index.ts";
import { nameOf, type Client } from "./client";
import {
  v2ActiveWorkspaceId,
  v2DiscussionsForThread,
  v2LatestLedgerForThread,
  v2MemoryPreviewInjection,
  v2PatchesForRun,
  v2RunNodesForRun,
  v2RunSubrunCancel,
  v2RunSubruns,
  v2RunSubrunSteer,
  v2RunsForThread,
  v2SessionGoalForThread,
  v2SessionNumForThread,
  v2SubrunsForThread,
  v2ThreadContextReceipt,
  v2ThreadGoalGet,
  v2ThreadGoalSet,
  v2ThreadGoalStop,
  v2ThreadLedgerGet,
  v2ThreadSummarizeContinue,
  v2ThreadUuidForSession,
  v2WorkspaceForPath,
  v2WorktreeLeasesForThread,
} from "./v2Bridge";

function subrunModeLabel(mode: SubRunDelegateMode): string {
  switch (mode) {
    case "review":
      return tr("审查", "Review");
    case "plan":
      return tr("规划", "Plan");
    default:
      return tr("委派", "Delegate");
  }
}

function ceilingLabel(mode: PermissionMode): string {
  switch (mode) {
    case "read_only":
      return tr("只读", "Read");
    case "smart":
      return tr("智能风控", "Smart");
    case "auto":
      return tr("自动", "Auto");
    default:
      return tr("询问", "Ask");
  }
}

function subrunStatusLabel(status: SubRunDelegateRecord["status"]): string {
  switch (status) {
    case "running":
      return tr("运行中", "Running");
    case "queued":
      return tr("排队中", "Queued");
    case "waiting_user":
      return tr("待确认", "Waiting");
    case "succeeded":
      return tr("已完成", "Done");
    case "failed":
      return tr("失败", "Failed");
    case "cancelled":
      return tr("已取消", "Cancelled");
  }
}

function goalStatusLabel(status: SessionGoalConfig["status"]): string {
  switch (status) {
    case "active":
      return tr("自主推进中", "Active");
    case "done":
      return tr("已达成", "Completed");
    case "blocked":
      return tr("需要介入", "Blocked");
    case "paused":
      return tr("已暂停", "Paused");
    case "cancelled":
      return tr("已停止", "Stopped");
  }
}

function openAnchor(c: Client, path: string, line?: number | null) {
  const root = c.cwd();
  if (!root || !path) return;
  c.locate(root, path, line && line > 0 ? line : 1);
}

/**
 * Antigravity-inspired Session Overview Panel powered by Legato's Layer 1 `ThreadLedger`.
 * Surfaces the live thread goal, settled decisions, guardrails/pitfalls, verified code anchors,
 * and a unified 1-click Artifact Directory across Discuss rooms, Compare candidates, Workflows, and Files.
 */
export function SessionOverviewPanel(p: { c: Client }) {
  const { c } = p;

  const threadUuid = computed(() => v2ThreadUuidForSession(c.sid()) || "");
  const ledger = computed<ThreadLedger | undefined>(() => {
    c.flowRevision();
    const tid = threadUuid();
    return tid ? v2LatestLedgerForThread(tid) : undefined;
  });
  const rooms = computed<DiscussionRoom[]>(() => {
    c.flowRevision();
    const tid = threadUuid();
    return tid ? v2DiscussionsForThread(tid) : [];
  });
  const runs = computed<Run[]>(() => {
    c.flowRevision();
    const tid = threadUuid();
    return tid ? v2RunsForThread(tid) : [];
  });
  const leases = computed<WorktreeLeaseRecord[]>(() => {
    c.flowRevision();
    const tid = threadUuid();
    return tid ? v2WorktreeLeasesForThread(tid) : [];
  });
  const subruns = computed<SubRunDelegateRecord[]>(() => {
    c.flowRevision();
    const tid = threadUuid();
    return tid ? v2SubrunsForThread(tid) : [];
  });
  const sessionGoal = computed<SessionGoalConfig | null>(() => {
    c.flowRevision();
    const tid = threadUuid();
    return tid ? v2SessionGoalForThread(tid) : null;
  });

  const compareRuns = computed(() => runs().filter((r) => r.shape === "compare"));
  const workflowRuns = computed(() => runs().filter((r) => r.shape === "dag"));
  const touchedFileStats = computed<Map<string, { add: number; del: number }>>(() => {
    const map = new Map<string, { add: number; del: number }>();
    for (const r of runs()) {
      for (const pt of v2PatchesForRun(r.id)) {
        for (const fc of pt.files_changed) {
          if (!fc.path) continue;
          const prev = map.get(fc.path) ?? { add: 0, del: 0 };
          map.set(fc.path, {
            add: prev.add + (fc.additions || 0),
            del: prev.del + (fc.deletions || 0),
          });
        }
      }
    }
    return map;
  });

  const touchedFiles = computed<string[]>(() => {
    const set = new Set<string>();
    for (const d of ledger()?.changes_digest ?? []) {
      const f = d.split(/\s+/)[0]?.trim();
      if (f) set.add(f);
    }
    for (const p of touchedFileStats().keys()) set.add(p);
    return [...set];
  });

  const showAllDecisions = linkedSignal<boolean>(() => {
    threadUuid();
    return false;
  });
  const showAllConstraints = linkedSignal<boolean>(() => {
    threadUuid();
    return false;
  });
  const showInjection = signal(false);
  const injection = signal<MemoryPreviewInjectionResult | null>(null);
  const injectionBusy = signal(false);
  const showReceipt = signal(false);
  const contextReceipt = signal<ContextReceiptDetail | null>(null);
  const receiptBusy = signal(false);
  const summarizeBusy = signal(false);
  const showGoalForm = signal(false);
  const goalDraft = signal("");
  const goalMaxTurns = signal("6");
  const goalBusy = signal(false);
  const steerTargetId = signal("");
  const steerDraft = signal("");
  const subrunBusyId = signal("");

  async function saveSessionGoal() {
    const tid = threadUuid();
    const textVal = goalDraft().trim();
    if (!tid || !textVal || goalBusy()) return;
    goalBusy.set(true);
    try {
      const parsedTurns = Math.max(1, Math.min(50, Number.parseInt(goalMaxTurns().trim() || "6", 10) || 6));
      await v2ThreadGoalSet({
        thread_id: tid,
        goal_md: textVal,
        max_turns: parsedTurns,
      });
      goalDraft.set("");
      showGoalForm.set(false);
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      goalBusy.set(false);
    }
  }

  async function stopSessionGoal() {
    const tid = threadUuid();
    if (!tid || goalBusy()) return;
    goalBusy.set(true);
    try {
      await v2ThreadGoalStop(tid);
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      goalBusy.set(false);
    }
  }

  async function sendSubrunSteer(subrunId: string) {
    const instruction = steerDraft().trim();
    if (!instruction || subrunBusyId()) return;
    subrunBusyId.set(subrunId);
    try {
      await v2RunSubrunSteer({ subrun_id: subrunId, prompt: instruction });
      steerDraft.set("");
      steerTargetId.set("");
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      subrunBusyId.set("");
    }
  }

  async function cancelSubrun(subrunId: string) {
    if (subrunBusyId()) return;
    subrunBusyId.set(subrunId);
    try {
      await v2RunSubrunCancel({ subrun_id: subrunId });
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      subrunBusyId.set("");
    }
  }

  async function loadContextReceipt() {
    const tid = threadUuid();
    if (!tid || receiptBusy()) return;
    receiptBusy.set(true);
    try {
      const rec = await v2ThreadContextReceipt(tid);
      contextReceipt.set(rec);
    } catch {
      contextReceipt.set(null);
    } finally {
      receiptBusy.set(false);
    }
  }

  async function handleSummarizeContinue() {
    const tid = threadUuid();
    if (!tid || summarizeBusy()) return;
    summarizeBusy.set(true);
    try {
      const res = await v2ThreadSummarizeContinue({
        thread_id: tid,
        target_agent_id: c.target() === "auto" ? null : c.target(),
      });
      c.flowRevision.update((n) => n + 1);
      const nextSid = v2SessionNumForThread(res.new_thread.id);
      c.switchTo(nextSid);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      summarizeBusy.set(false);
    }
  }

  async function loadInjectionPreview() {
    if (injectionBusy()) return;
    injectionBusy.set(true);
    try {
      const wsId = v2WorkspaceForPath(c.cwd())?.id ?? v2ActiveWorkspaceId();
      const res = await v2MemoryPreviewInjection({
        thread_id: threadUuid() || null,
        workspace_id: wsId,
        agent_id: c.target() === "auto" ? null : c.target(),
        prompt: c.draft().trim() || undefined,
      });
      injection.set(res);
    } catch {
      injection.set(null);
    } finally {
      injectionBusy.set(false);
    }
  }

  // Hydrate latest ledger + soft injection preview + auditable context receipt whenever switching threads.
  effect(() => {
    const tid = threadUuid();
    if (!tid) return;
    queueMicrotask(() => {
      void v2ThreadLedgerGet(tid)
        .then(() => c.flowRevision.update((n) => n + 1))
        .catch(() => {});
      void v2RunSubruns({ thread_id: tid })
        .then(() => c.flowRevision.update((n) => n + 1))
        .catch(() => {});
      void v2ThreadGoalGet(tid)
        .then(() => c.flowRevision.update((n) => n + 1))
        .catch(() => {});
      void loadInjectionPreview();
      void loadContextReceipt();
    });
  });

  const goalText = computed(() => {
    const g = ledger()?.goal_md?.trim();
    if (g) return g;
    return c.current()?.title || c.current()?.turns[0]?.prompt || "";
  });

  const hasContent = computed(
    () =>
      !!goalText() ||
      !!ledger()?.blocked_reason?.trim() ||
      !!ledger()?.acceptance_criteria?.some((s) => s.trim()) ||
      !!sessionGoal() ||
      subruns().length > 0 ||
      rooms().length > 0 ||
      compareRuns().length > 0 ||
      workflowRuns().length > 0 ||
      touchedFiles().length > 0,
  );

  return (
    <If
      when={threadUuid() && hasContent()}
      else={
        <Empty
          icon="compass"
          title={tr("尚无会话脉络", "No session overview yet")}
          detail={tr(
            "发起对话、讨论、对比或工作流后，这里会自动沉淀目标、已拍板决议与全部产物索引。",
            "Start a chat, discussion, compare, or workflow to track goals, decisions, and artifacts here.",
          )}
        />
      }
    >
      <Scroll
        testID="session-overview-panel"
        style={{ flex: 1, minHeight: 0 }}
        contentStyle={{ paddingHorizontal: 16, paddingVertical: 14, gap: 18 }}
      >
        {/* 1. Current Goal & Ledger Rev */}
        <View style={{ gap: 6 }}>
          <View style={{ ...row, gap: 8, alignItems: "center" }}>
            <Text style={muted(11.5, 600)}>{tr("当前目标", "CURRENT GOAL")}</Text>
            <View style={{ flex: 1 }} />
            <If when={ledger()}>
              {(l) => (
                <Text style={muted(11.5)}>
                  {tr(`已同步 · 第 ${l().rev} 版`, `Synced · Rev ${l().rev}`)}
                </Text>
              )}
            </If>
            <ActionButton
              variant="ghost"
              size="xs"
              testID="overview-summarize-continue"
              disabled={summarizeBusy()}
              onPress={() => void handleSummarizeContinue()}
              style={[actionLayout.row, { ...row, gap: 4, height: 24, paddingHorizontal: 6 }]}
            >
              <Icon name="sparkles" size={11.5} color={t().primary} />
              <Text style={text(11.5, 540, t().primary)}>
                {summarizeBusy() ? tr("压缩中…", "Summarizing…") : tr("摘要并延续", "Summarize & Continue")}
              </Text>
            </ActionButton>
          </View>
          <Text style={{ ...text(13.5, 520, t().ink), lineHeight: 21 }}>
            {goalText()}
          </Text>
          <LedgerDetails ledger={ledger()} id="overview-ledger" />
        </View>

        {/* 1b. Session Goal Patrol & Bounded Autonomy */}
        <View
          testID="session-goal-section"
          style={{
            gap: 8,
            paddingTop: 14,
            borderTopWidth: 1,
            borderColor: t().line,
          }}
        >
          <View style={{ ...row, gap: 8, alignItems: "center" }}>
            <Text style={muted(11.5, 600)}>{tr("自主推进目标", "SESSION GOAL")}</Text>
            <View style={{ flex: 1 }} />
            <If when={sessionGoal() && sessionGoal()!.status === "active"}>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="session-goal-stop-btn"
                disabled={goalBusy()}
                onPress={() => void stopSessionGoal()}
                style={[actionLayout.row, { ...row, gap: 4, height: 24, paddingHorizontal: 6 }]}
              >
                <Text style={text(11.5, 520, t().danger)}>{tr("停止目标", "Stop Goal")}</Text>
              </ActionButton>
            </If>
            <If when={!sessionGoal() || sessionGoal()!.status !== "active"}>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="session-goal-open-btn"
                onPress={() => showGoalForm.set(!showGoalForm())}
                style={[actionLayout.row, { ...row, gap: 4, height: 24, paddingHorizontal: 6 }]}
              >
                <Icon name={showGoalForm() ? "chevron_down" : "plus"} size={11.5} color={t().primary} />
                <Text style={text(11.5, 520, t().primary)}>
                  {showGoalForm() ? tr("收起", "Close") : tr("设定目标", "Set Goal")}
                </Text>
              </ActionButton>
            </If>
          </View>

          <If when={sessionGoal()}>
            {(g) => (
              <View style={{ gap: 5 }}>
                <View style={{ ...row, gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                  <View
                    style={{
                      width: 6,
                      height: 6,
                      borderRadius: radii.round,
                      backgroundColor:
                        g().status === "active"
                          ? t().primary
                          : g().status === "done"
                            ? t().success
                            : g().status === "blocked"
                              ? t().warning
                              : t().muted,
                    }}
                  />
                  <Text
                    style={text(
                      12,
                      560,
                      g().status === "active"
                        ? t().primary
                        : g().status === "done"
                          ? t().success
                          : g().status === "blocked"
                            ? t().warning
                            : t().muted,
                    )}
                  >
                    {goalStatusLabel(g().status)}
                  </Text>
                  <Text style={{ ...muted(11.5), ...tabular }}>
                    {tr(
                      `轮次 ${g().turns_used}/${g().max_turns} · 静默巡检 ${g().silence_check_secs}s`,
                      `Turns ${g().turns_used}/${g().max_turns} · Check ${g().silence_check_secs}s`,
                    )}
                  </Text>
                </View>
                <Text style={{ ...text(12.5, 480, t().ink), lineHeight: 19 }}>
                  {g().goal_md}
                </Text>
                <If when={g().last_verdict}>
                  <Text style={{ ...muted(11.5), lineHeight: 17 }}>
                    {tr("最近巡检：", "Last verdict: ")}
                    {g().last_verdict!}
                  </Text>
                </If>
              </View>
            )}
          </If>

          <If when={showGoalForm()}>
            <View style={{ gap: 8, paddingTop: 4 }}>
              <Input
                size="md"
                testID="session-goal-input"
                accessibilityLabel={tr("目标描述", "Session goal")}
                placeholder={tr("例如：跑通全量集成测试并修复所有回归", "e.g. Pass full integration suite and fix regressions")}
                value={goalDraft()}
                onChange={({ value }) => goalDraft.set(value)}
                onSubmit={() => void saveSessionGoal()}
              />
              <View style={{ ...row, gap: 8, alignItems: "center" }}>
                <Text style={muted(12)}>{tr("最大自主轮次", "Max turns")}</Text>
                <View style={{ width: 68 }}>
                  <Input
                    size="md"
                    testID="session-goal-max-turns"
                    accessibilityLabel={tr("最大轮次", "Max turns")}
                    value={goalMaxTurns()}
                    onChange={({ value }) => goalMaxTurns.set(value)}
                  />
                </View>
                <View style={{ flex: 1 }} />
                <ActionButton
                  variant="default"
                  size="sm"
                  testID="session-goal-save-btn"
                  disabled={goalBusy() || !goalDraft().trim()}
                  loading={goalBusy()}
                  onPress={() => void saveSessionGoal()}
                >
                  {tr("开启巡检", "Start Goal")}
                </ActionButton>
              </View>
            </View>
          </If>
        </View>

        {/* 1c. Live Sub-Agent Roster (Cross-Harness Delegation with Monotonic Permission Attenuation) */}
        <If when={subruns().length > 0}>
          <View
            testID="subagent-roster-section"
            style={{
              gap: 8,
              paddingTop: 14,
              borderTopWidth: 1,
              borderColor: t().line,
            }}
          >
            <View style={{ ...row, gap: 8, alignItems: "center" }}>
              <Text style={muted(11.5, 600)}>
                {tr(`并行子代理 (${subruns().length})`, `SUB-AGENTS (${subruns().length})`)}
              </Text>
              <View style={{ flex: 1 }} />
              <Text style={muted(11)}>
                {tr("权限单调收紧 · 独立引导/取消", "Attenuated · Steer or cancel individually")}
              </Text>
            </View>
            <View style={{ borderTopWidth: 1, borderColor: t().line }}>
              <Each of={subruns()} key={(sr) => sr.id}>
                {(sr) => {
                  const active = () => sr().status === "running" || sr().status === "queued";
                  const steering = () => steerTargetId() === sr().id;
                  return (
                    <View
                      testID={"subrun-row-" + sr().id}
                      style={{
                        gap: 6,
                        paddingVertical: 10,
                        borderBottomWidth: 1,
                        borderColor: t().line,
                      }}
                    >
                      <View style={{ ...row, gap: 7, alignItems: "center" }}>
                        <AgentMark id={sr().agent_id} size={15} />
                        <Text style={{ ...text(12.5, 560, t().ink), flex: 1, numberOfLines: 1 }}>
                          {nameOf(sr().agent_id)}
                        </Text>
                        <Text style={muted(11)}>
                          {subrunModeLabel(sr().mode)} · L{sr().depth} · {ceilingLabel(sr().permission_ceiling)}
                        </Text>
                        <View
                          style={{
                            width: 6,
                            height: 6,
                            borderRadius: radii.round,
                            backgroundColor:
                              sr().status === "running"
                                ? t().primary
                                : sr().status === "succeeded"
                                  ? t().success
                                  : sr().status === "failed"
                                    ? t().danger
                                    : t().muted,
                          }}
                        />
                        <Text
                          style={text(
                            11.5,
                            520,
                            sr().status === "running"
                              ? t().primary
                              : sr().status === "succeeded"
                                ? t().success
                                : sr().status === "failed"
                                  ? t().danger
                                  : t().muted,
                          )}
                        >
                          {subrunStatusLabel(sr().status)}
                        </Text>
                      </View>
                      <Text style={{ ...muted(12), lineHeight: 17, numberOfLines: 2 }}>
                        {sr().output_preview.trim() || sr().prompt}
                      </Text>
                      <If when={active()}>
                        <View style={{ ...row, gap: 6, alignItems: "center" }}>
                          <ActionButton
                            variant="ghost"
                            size="xs"
                            testID={"subrun-steer-toggle-" + sr().id}
                            onPress={() => {
                              steerTargetId.set(steering() ? "" : sr().id);
                              steerDraft.set("");
                            }}
                            style={[actionLayout.row, { ...row, gap: 4, height: 24, paddingHorizontal: 6 }]}
                          >
                            <Icon name="corner_down_right" size={11.5} color={t().primary} />
                            <Text style={text(11.5, 520, t().primary)}>
                              {steering() ? tr("取消引导", "Close") : tr("定向引导", "Steer")}
                            </Text>
                          </ActionButton>
                          <ActionButton
                            variant="ghost"
                            size="xs"
                            testID={"subrun-cancel-" + sr().id}
                            disabled={subrunBusyId() === sr().id}
                            onPress={() => void cancelSubrun(sr().id)}
                            style={[actionLayout.row, { ...row, gap: 4, height: 24, paddingHorizontal: 6 }]}
                          >
                            <Text style={text(11.5, 500, t().danger)}>{tr("终止子代理", "Cancel")}</Text>
                          </ActionButton>
                        </View>
                      </If>
                      <If when={steering()}>
                        <View style={{ ...row, gap: 6, alignItems: "center", paddingTop: 2 }}>
                          <View style={{ flex: 1 }}>
                            <Input
                              size="md"
                              testID={"subrun-steer-input-" + sr().id}
                              accessibilityLabel={tr("引导子代理", "Steer sub-agent")}
                              placeholder={tr("输入定向纠偏指令…", "Send steering guidance…")}
                              value={steerDraft()}
                              onChange={({ value }) => steerDraft.set(value)}
                              onSubmit={() => void sendSubrunSteer(sr().id)}
                            />
                          </View>
                          <ActionButton
                            variant="default"
                            size="sm"
                            testID={"subrun-steer-send-" + sr().id}
                            disabled={subrunBusyId() === sr().id || !steerDraft().trim()}
                            onPress={() => void sendSubrunSteer(sr().id)}
                          >
                            {tr("发送", "Send")}
                          </ActionButton>
                        </View>
                      </If>
                    </View>
                  );
                }}
              </Each>
            </View>
          </View>
        </If>

        {/* 2. Settled Decisions & Constraints / Pitfalls */}
        <If
          when={
            (ledger()?.decisions.length ?? 0) > 0 ||
            (ledger()?.constraints.length ?? 0) > 0 ||
            (ledger()?.verified_anchors.length ?? 0) > 0
          }
        >
          <View
            style={{
              gap: 10,
              paddingTop: 14,
              borderTopWidth: 1,
              borderColor: t().line,
            }}
          >
            <Text style={muted(11.5, 600)}>
              {tr("已拍板决议与避坑约束", "DECISIONS & GUARDRAILS")}
            </Text>

            <If when={(ledger()?.decisions.length ?? 0) > 0}>
              <View style={{ gap: 7 }}>
                <Each of={showAllDecisions() ? ledger()!.decisions : ledger()!.decisions.slice(-6)} key={(d) => d.id}>
                  {(dec) => (
                    <View style={{ ...row, gap: 8, alignItems: "flex-start" }}>
                      <View
                        style={{
                          width: 6,
                          height: 6,
                          marginTop: 7,
                          borderRadius: radii.round,
                          backgroundColor: t().success,
                        }}
                      />
                      <View style={{ flex: 1, gap: 2 }}>
                        <Text style={{ ...text(12.5, 480, t().ink), lineHeight: 19 }}>
                          {dec().title}
                        </Text>
                        <If when={dec().rationale}>
                          <Text style={{ ...muted(11.5), lineHeight: 17 }}>
                            {dec().rationale}
                          </Text>
                        </If>
                      </View>
                    </View>
                  )}
                </Each>
                <If when={ledger()!.decisions.length > 6}>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    onPress={() => showAllDecisions.update((v) => !v)}
                    style={[actionLayout.row, { alignSelf: "flex-start", paddingHorizontal: 4 }]}
                  >
                    <Text style={text(11.5, 520, t().primary)}>
                      {showAllDecisions()
                        ? tr("收起早期决议", "Show fewer decisions")
                        : tr(`展开全部 ${ledger()!.decisions.length} 条决议`, `Show all ${ledger()!.decisions.length} decisions`)}
                    </Text>
                  </ActionButton>
                </If>
              </View>
            </If>

            <If when={(ledger()?.constraints.length ?? 0) > 0}>
              <View style={{ gap: 7 }}>
                <Each of={showAllConstraints() ? ledger()!.constraints : ledger()!.constraints.slice(-6)} key={(ct) => ct.id}>
                  {(ct) => (
                    <View style={{ ...row, gap: 8, alignItems: "flex-start" }}>
                      <View
                        style={{
                          width: 6,
                          height: 6,
                          marginTop: 7,
                          borderRadius: radii.round,
                          backgroundColor: ct().negative_lesson ? t().warning : t().primary,
                        }}
                      />
                      <Text style={{ ...text(12.5, 440, t().copy), flex: 1, lineHeight: 19 }}>
                        {ct().negative_lesson ? tr("避坑：", "Pitfall: ") : ""}
                        {ct().rule}
                      </Text>
                    </View>
                  )}
                </Each>
                <If when={ledger()!.constraints.length > 6}>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    onPress={() => showAllConstraints.update((v) => !v)}
                    style={[actionLayout.row, { alignSelf: "flex-start", paddingHorizontal: 4 }]}
                  >
                    <Text style={text(11.5, 520, t().primary)}>
                      {showAllConstraints()
                        ? tr("收起早期约束", "Show fewer guardrails")
                        : tr(`展开全部 ${ledger()!.constraints.length} 条约束`, `Show all ${ledger()!.constraints.length} guardrails`)}
                    </Text>
                  </ActionButton>
                </If>
              </View>
            </If>

            <If when={(ledger()?.verified_anchors.length ?? 0) > 0}>
              <View style={{ ...row, gap: 6, flexWrap: "wrap", paddingTop: 2 }}>
                <Each of={ledger()!.verified_anchors.slice(0, 6)} key={(a) => `${a.path}:${a.line ?? 0}`}>
                  {(a) => (
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      onPress={() => openAnchor(c, a().path, a().line)}
                      style={[
                        actionLayout.row,
                        {
                          ...row,
                          gap: 4,
                          paddingHorizontal: 7,
                          paddingVertical: 2,
                          borderRadius: radii.tag,
                          backgroundColor: t().fill,
                        },
                      ]}
                    >
                      <Icon name="files" size={11} color={t().primary} />
                      <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().primary }}>
                        {a().path}
                        {a().line ? `:${a().line}` : ""}
                      </Text>
                    </ActionButton>
                  )}
                </Each>
              </View>
            </If>
          </View>
        </If>

        {/* 3. Unified Four-Shape Artifact Directory */}
        <If when={rooms().length > 0 || compareRuns().length > 0 || workflowRuns().length > 0}>
          <View
            style={{
              gap: 8,
              paddingTop: 14,
              borderTopWidth: 1,
              borderColor: t().line,
            }}
          >
            <Text style={muted(11.5, 600)}>
              {tr("本会话产物索引", "SESSION ARTIFACTS")}
            </Text>

            <View
              style={{
                borderRadius: radii.field,
                borderWidth: 1,
                borderColor: t().line,
                overflow: "hidden",
              }}
            >
              <Each of={rooms()} key={(rm) => rm.id}>
                {(rm, idx) => (
                  <ActionButton
                    variant="ghost"
                    size="sm"
                    testID={"overview-room-" + rm().id}
                    onPress={() => c.openDiscussionRoom(rm().id)}
                    style={[
                      actionLayout.row,
                      {
                        ...row,
                        gap: 9,
                        paddingHorizontal: 11,
                        paddingVertical: 9,
                        borderRadius: 0,
                        borderTopWidth: idx() > 0 ? 1 : 0,
                        borderColor: t().line,
                      },
                    ]}
                    hoverStyle={{ backgroundColor: t().fill }}
                  >
                    <View style={{ ...row, gap: 2 }}>
                      <Each of={rm().participants.slice(0, 2)} key={(a) => a}>
                        {(aid) => <AgentMark id={aid()} size={13} />}
                      </Each>
                    </View>
                    <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                      <Text style={{ ...text(12.5, 520), numberOfLines: 1 }}>
                        {rm().topic}
                      </Text>
                      <Text style={muted(11.5)}>
                        {tr("多模型讨论", "Discussion")} ·{" "}
                        {rm().status === "awaiting_decision"
                          ? tr("待你拍板", "Needs decision")
                          : rm().status === "running"
                            ? tr("进行中", "Running")
                            : tr("已达成结论", "Settled")}
                      </Text>
                    </View>
                    <View
                      style={{
                        width: 6,
                        height: 6,
                        borderRadius: radii.round,
                        backgroundColor:
                          rm().status === "awaiting_decision"
                            ? t().warning
                            : rm().status === "running"
                              ? t().primary
                              : t().success,
                      }}
                    />
                    <Icon name="chevron_right" size={12} color={t().muted} />
                  </ActionButton>
                )}
              </Each>

              <Each of={compareRuns()} key={(r) => r.id}>
                {(r, idx) => {
                  const rLeases = () => leases().filter((l) => l.run_id === r().id);
                  const pending = () =>
                    rLeases().filter((l) => l.status === "awaiting_decision").length;
                  const nodeCount = () => v2RunNodesForRun(r().id).length;
                  return (
                    <ActionButton
                      variant="ghost"
                      size="sm"
                      testID={"overview-compare-" + r().id}
                      onPress={() => c.openComparePanel(r().id)}
                      style={[
                        actionLayout.row,
                        {
                          ...row,
                          gap: 9,
                          paddingHorizontal: 11,
                          paddingVertical: 9,
                          borderRadius: 0,
                          borderTopWidth: rooms().length > 0 || idx() > 0 ? 1 : 0,
                          borderColor: t().line,
                        },
                      ]}
                      hoverStyle={{ backgroundColor: t().fill }}
                    >
                      <Icon name="file_diff" size={14} color={t().primary} />
                      <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                        <Text style={{ ...text(12.5, 520), numberOfLines: 1 }}>
                          {r().prompt}
                        </Text>
                        <Text style={muted(11.5)}>
                          {tr(`方案对比 · ${nodeCount()} 份候选`, `Compare · ${nodeCount()} candidates`)}
                          {pending() > 0
                            ? ` · ${tr(`${pending()} 份待决策`, `${pending()} pending`)}`
                            : ` · ${tr("已收尾", "Resolved")}`}
                        </Text>
                      </View>
                      <If when={pending() > 0}>
                        <View
                          style={{
                            width: 6,
                            height: 6,
                            borderRadius: radii.round,
                            backgroundColor: t().primary,
                          }}
                        />
                      </If>
                      <Icon name="chevron_right" size={12} color={t().muted} />
                    </ActionButton>
                  );
                }}
              </Each>

              <Each of={workflowRuns()} key={(r) => r.id}>
                {(r, idx) => {
                  const rNodes = () => v2RunNodesForRun(r().id);
                  const done = () => rNodes().filter((n) => n.status === "succeeded").length;
                  return (
                    <ActionButton
                      variant="ghost"
                      size="sm"
                      testID={"overview-workflow-" + r().id}
                      onPress={() => c.openWorkflowRun(r().id)}
                      style={[
                        actionLayout.row,
                        {
                          ...row,
                          gap: 9,
                          paddingHorizontal: 11,
                          paddingVertical: 9,
                          borderRadius: 0,
                          borderTopWidth:
                            rooms().length > 0 || compareRuns().length > 0 || idx() > 0 ? 1 : 0,
                          borderColor: t().line,
                        },
                      ]}
                      hoverStyle={{ backgroundColor: t().fill }}
                    >
                      <Icon name="workflow" size={14} color={t().success} />
                      <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                        <Text style={{ ...text(12.5, 520), numberOfLines: 1 }}>
                          {r().prompt}
                        </Text>
                        <Text style={muted(11.5)}>
                          {tr(
                            `多步工作流 · ${done()}/${rNodes().length} 步完成`,
                            `Workflow · ${done()}/${rNodes().length} steps`,
                          )}
                        </Text>
                      </View>
                      <Icon name="chevron_right" size={12} color={t().muted} />
                    </ActionButton>
                  );
                }}
              </Each>
            </View>
          </View>
        </If>

        {/* 4. Touched Files */}
        <If when={touchedFiles().length > 0}>
          <View
            style={{
              gap: 8,
              paddingTop: 14,
              borderTopWidth: 1,
              borderColor: t().line,
            }}
          >
            <Text style={muted(11.5, 600)}>
              {tr(`涉及文件（${touchedFiles().length}）`, `TOUCHED FILES (${touchedFiles().length})`)}
            </Text>
            <View
              style={{
                borderRadius: radii.field,
                borderWidth: 1,
                borderColor: t().line,
                overflow: "hidden",
              }}
            >
              <Each of={touchedFiles()} key={(f) => f}>
                {(file, idx) => {
                  const st = () => touchedFileStats().get(file());
                  return (
                  <ActionButton
                    variant="ghost"
                    size="sm"
                    onPress={() => openAnchor(c, file())}
                    style={[
                      actionLayout.row,
                      {
                        ...row,
                        width: "100%",
                        gap: 8,
                        paddingHorizontal: 11,
                        paddingVertical: 8,
                        borderRadius: 0,
                        borderTopWidth: idx() > 0 ? 1 : 0,
                        borderColor: t().line,
                      },
                    ]}
                    hoverStyle={{ backgroundColor: t().fill }}
                  >
                    <Icon name="files" size={12.5} color={t().muted} />
                    <View style={{ flex: 1, minWidth: 0 }}>
                      <Text style={{ fontFamily: "Menlo", fontSize: 12, color: t().copy, numberOfLines: 1 }}>
                        {file()}
                      </Text>
                    </View>
                    <If when={(st()?.add ?? 0) > 0}>
                      <Text style={{ ...text(11, 560, t().success), fontFamily: "Menlo", ...tabular }}>+{st()!.add}</Text>
                    </If>
                    <If when={(st()?.del ?? 0) > 0}>
                      <Text style={{ ...text(11, 560, t().danger), fontFamily: "Menlo", ...tabular }}>−{st()!.del}</Text>
                    </If>
                    <Icon name="chevron_right" size={12} color={t().muted} />
                  </ActionButton>
                  );
                }}
              </Each>
            </View>
          </View>
        </If>
        {/* 5. Collapsible Turn Memory & Rule Injection Preview */}
        <View
          style={{
            gap: 8,
            paddingTop: 14,
            borderTopWidth: 1,
            borderColor: t().line,
          }}
        >
          <ActionButton
            variant="ghost"
            size="xs"
            testID="overview-toggle-injection"
            onPress={() => {
              const next = !showInjection();
              showInjection.set(next);
              if (next) void loadInjectionPreview();
            }}
            style={[actionLayout.row, { ...row, gap: 6, paddingHorizontal: 2, height: 26 }]}
          >
            <Icon name="book_open" size={13} color={t().muted} />
            <Text style={{ ...muted(11.5, 600), flex: 1 }}>
              {tr("本轮规则与记忆注入预览", "TURN MEMORY & RULES INJECTION")}
            </Text>
            <If when={injection() && (injection()!.rules.length > 0 || injection()!.memories.length > 0)}>
              <MetricPill
                label={tr(
                  `${injection()!.rules.length} 规则 · ${injection()!.memories.length} 记忆`,
                  `${injection()!.rules.length} rules · ${injection()!.memories.length} mem`,
                )}
                tone="neutral"
              />
            </If>
            <Icon name={showInjection() ? "chevron_up" : "chevron_down"} size={12} color={t().muted} />
          </ActionButton>

          <If when={showInjection()}>
            <View
              style={{
                gap: 8,
                padding: 11,
                borderRadius: radii.field,
                borderWidth: 1,
                borderColor: t().line,
                backgroundColor: t().fill,
              }}
            >
              <If when={injectionBusy()} else={
                <If when={injection()} else={
                  <Text style={muted(12)}>{tr("暂无待注入的规则或记忆。", "No rules or memories scheduled for injection.")}</Text>
                }>
                  {(inj) => (
                    <View style={{ gap: 6 }}>
                      <View style={{ ...row, gap: 8, alignItems: "center" }}>
                        <Text style={{ ...muted(11.5), flex: 1 }}>
                          {tr(
                            `${inj().rules.length} 条规则 (~${inj().rules_tokens_est} tok) · ${inj().memories.length} 条记忆 (~${inj().memories_tokens_est} tok)`,
                            `${inj().rules.length} rules (~${inj().rules_tokens_est} tok) · ${inj().memories.length} memories (~${inj().memories_tokens_est} tok)`,
                          )}
                        </Text>
                        <ActionButton
                          variant="ghost"
                          size="xs"
                          onPress={() => c.go("memory")}
                          style={[actionLayout.row, { paddingHorizontal: 4 }]}
                        >
                          <Text style={text(11.5, 520, t().primary)}>{tr("管理", "Manage")}</Text>
                        </ActionButton>
                      </View>
                      <Each of={[...inj().rules, ...inj().memories].slice(0, 6)} key={(m) => m.id}>
                        {(m) => (
                          <View style={{ ...row, gap: 6, alignItems: "flex-start" }}>
                            <Text style={{ ...muted(11, 560), width: 32 }}>
                              {m().kind === "rule" ? tr("规则", "Rule") : tr("记忆", "Mem")}
                            </Text>
                            <Text style={{ ...text(12, 440, t().copy), flex: 1, numberOfLines: 2 }}>
                              {m().content_md}
                            </Text>
                          </View>
                        )}
                      </Each>
                    </View>
                  )}
                </If>
              }>
                <Text style={muted(12)}>{tr("正在计算本轮注入列表…", "Calculating turn injection…")}</Text>
              </If>
            </View>
          </If>
        </View>

        {/* 6. Auditable Context Receipt Inspector (Exact Last-Run Injected Context) */}
        <View
          style={{
            gap: 8,
            paddingTop: 14,
            borderTopWidth: 1,
            borderColor: t().line,
          }}
        >
          <ActionButton
            variant="ghost"
            size="xs"
            testID="overview-toggle-receipt"
            onPress={() => {
              const next = !showReceipt();
              showReceipt.set(next);
              if (next) void loadContextReceipt();
            }}
            style={[actionLayout.row, { ...row, gap: 6, paddingHorizontal: 2, height: 26 }]}
          >
            <Icon name="shield_check" size={13} color={t().muted} />
            <Text style={{ ...muted(11.5, 600), flex: 1 }}>
              {tr("上次实际注入审计回执", "AUDITED CONTEXT RECEIPT")}
            </Text>
            <If when={contextReceipt()}>
              {(rec) => (
                <MetricPill
                  label={tr(
                    `${rec().included_count}/${rec().total_count} · ~${rec().prompt_tokens_est} tok`,
                    `${rec().included_count}/${rec().total_count} · ~${rec().prompt_tokens_est} tok`,
                  )}
                  tone={rec().truncated_count > 0 ? "warning" : "neutral"}
                />
              )}
            </If>
            <Icon name={showReceipt() ? "chevron_up" : "chevron_down"} size={12} color={t().muted} />
          </ActionButton>

          <If when={showReceipt()}>
            <View
              testID="context-receipt-drawer"
              style={{
                gap: 8,
                padding: 11,
                borderRadius: radii.field,
                borderWidth: 1,
                borderColor: t().line,
                backgroundColor: t().fill,
              }}
            >
              <If
                when={!receiptBusy()}
                else={<Text style={muted(12)}>{tr("正在读取审计回执…", "Loading context receipt…")}</Text>}
              >
                <If
                  when={contextReceipt()}
                  else={
                    <Text style={muted(12)}>
                      {tr("尚无执行回执，发送一轮任务后可在此逐字审计注入给执行者的上下文。", "No audited receipt yet — send a turn to inspect exact injected context.")}
                    </Text>
                  }
                >
                  {(rec) => (
                    <View style={{ gap: 8 }}>
                      <View style={{ ...row, gap: 6, flexWrap: "wrap", alignItems: "center" }}>
                        <MetricPill label={`${nameOf(rec().agent_id)} · ${rec().mode}`} tone="primary" />
                        <MetricPill
                          label={tr(
                            `纳入 ${rec().included_count}/${rec().total_count}`,
                            `Included ${rec().included_count}/${rec().total_count}`,
                          )}
                          tone="neutral"
                        />
                        <If when={rec().truncated_count > 0}>
                          <MetricPill
                            label={tr(`截断 ${rec().truncated_count} 项`, `${rec().truncated_count} truncated`)}
                            tone="warning"
                          />
                        </If>
                      </View>
                      <If when={rec().activated_skills.length > 0 || rec().prioritized_mcps.length > 0}>
                        <View style={{ ...row, gap: 5, flexWrap: "wrap" }}>
                          <Each of={rec().activated_skills} key={(s) => "sk-" + s}>
                            {(sk) => <MetricPill label={`$${sk()}`} tone="success" mono />}
                          </Each>
                          <Each of={rec().prioritized_mcps} key={(m) => "mcp-" + m}>
                            {(mp) => <MetricPill label={`@mcp:${mp()}`} tone="primary" mono />}
                          </Each>
                        </View>
                      </If>
                      <If when={rec().injected_markdown.trim()}>
                        <Scroll style={{ maxHeight: 200 }} contentStyle={{ padding: 8, borderRadius: radii.inner, backgroundColor: t().raised, borderWidth: 1, borderColor: t().line }}>
                          <Text style={{ fontFamily: "Menlo", fontSize: 11, lineHeight: 16, color: t().copy }}>
                            {rec().injected_markdown.slice(0, 4000)}
                          </Text>
                        </Scroll>
                      </If>
                    </View>
                  )}
                </If>
              </If>
            </View>
          </If>
        </View>
      </Scroll>
    </If>
  );
}
