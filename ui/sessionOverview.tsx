import { Button as ActionButton } from "nsh-longbridge";
import { View, Text, Scroll, computed, effect, linkedSignal, signal } from "nsh";
import type {
  DiscussionRoom,
  MemoryPreviewInjectionResult,
  Run,
  ThreadLedger,
  WorktreeLeaseRecord,
} from "./generated/protocol.ts";
import { actionLayout, radii } from "./design";
import { AgentMark } from "./agentMark";
import { Empty, Icon, muted, row, tabular, text, theme as t } from "./common";
import { MetricPill } from "./surfaces";
import { tr } from "./i18n/index.ts";
import { nameOf, type Client } from "./client";
import {
  v2ActiveWorkspaceId,
  v2DiscussionsForThread,
  v2LatestLedgerForThread,
  v2MemoryPreviewInjection,
  v2PatchesForRun,
  v2RunNodesForRun,
  v2RunsForThread,
  v2ThreadLedgerGet,
  v2ThreadUuidForSession,
  v2WorkspaceForPath,
  v2WorktreeLeasesForThread,
} from "./v2Bridge";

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

  // Hydrate latest ledger + soft injection preview counts whenever switching threads.
  effect(() => {
    const tid = threadUuid();
    if (!tid) return;
    queueMicrotask(() => {
      void v2ThreadLedgerGet(tid)
        .then(() => c.flowRevision.update((n) => n + 1))
        .catch(() => {});
      void loadInjectionPreview();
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
          </View>
          <Text style={{ ...text(13.5, 520, t().ink), lineHeight: 21 }}>
            {goalText()}
          </Text>
        </View>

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
      </Scroll>
    </If>
  );
}
