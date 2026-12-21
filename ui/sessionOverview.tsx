import { Button as ActionButton } from "nsh-longbridge";
import { View, Text, Scroll, computed, effect } from "nsh";
import type {
  DiscussionRoom,
  Run,
  ThreadLedger,
  WorktreeLeaseRecord,
} from "./generated/protocol.ts";
import { actionLayout, radii } from "./design";
import { AgentMark } from "./agentMark";
import { Empty, Icon, muted, row, text, theme as t } from "./common";
import { tr } from "./i18n/index.ts";
import { nameOf, type Client } from "./client";
import {
  v2DiscussionsForThread,
  v2LatestLedgerForThread,
  v2PatchesForRun,
  v2RunNodesForRun,
  v2RunsForThread,
  v2ThreadLedgerGet,
  v2ThreadUuidForSession,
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
  const touchedFiles = computed<string[]>(() => {
    const set = new Set<string>();
    for (const d of ledger()?.changes_digest ?? []) {
      const f = d.split(/\s+/)[0]?.trim();
      if (f) set.add(f);
    }
    for (const r of runs()) {
      for (const pt of v2PatchesForRun(r.id)) {
        for (const fc of pt.files_changed) {
          if (fc.path) set.add(fc.path);
        }
      }
    }
    return [...set];
  });

  // Hydrate latest ledger from daemon whenever switching threads.
  effect(() => {
    const tid = threadUuid();
    if (!tid) return;
    void v2ThreadLedgerGet(tid)
      .then(() => c.flowRevision.update((n) => n + 1))
      .catch(() => {});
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
          icon="layers"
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
                <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().muted }}>
                  ledger · rev {l().rev}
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
                <Each of={ledger()!.decisions.slice(-6)} key={(d) => d.id}>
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
              </View>
            </If>

            <If when={(ledger()?.constraints.length ?? 0) > 0}>
              <View style={{ gap: 7 }}>
                <Each of={ledger()!.constraints.slice(-6)} key={(ct) => ct.id}>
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
                {(file, idx) => (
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
                    <Text style={muted(11.5)}>{tr("打开", "Open")}</Text>
                    <Icon name="chevron_right" size={12} color={t().muted} />
                  </ActionButton>
                )}
              </Each>
            </View>
          </View>
        </If>
      </Scroll>
    </If>
  );
}
