import { Button as ActionButton, Checkbox, Spinner, Textarea } from "nsh-longbridge";
import { View, Text, Scroll, signal, computed, effect } from "nsh";
import { DiffView, TextView } from "nsh/base";
import type {
  Patch,
  PatchGetDiffResult,
  RunActivityEvent,
  RunNode,
  VerificationStatus,
  WorktreeLeaseRecord,
} from "./generated/protocol.ts";
import { actionLayout, codeMetrics, diffStyles, markdownOptions, markdownStyles, radii } from "./design";
import { AgentMark } from "./agentMark";
import { Empty, Icon, mono, muted, row, tabular, text, theme as t } from "./common";
import { Segments } from "./controls";
import { formField } from "./formControls";
import { locale, tr } from "./i18n/index.ts";
import { nameOf, type Client } from "./client";
import {
  classifyToolCall,
  deriveNodeState,
  formatToolSummary,
  visibleToolActivities,
  worktreeBranchLabel,
} from "./parallelFloatLogic";
import { PulseDots } from "./parallelFloatSwitch";
import { levelName, shortModel } from "./workbench";
import {
  v2NodeEffort,
  v2NodeStreamOutput,
  v2PatchDiff,
  v2PatchesForRun,
  v2RunActivitiesForRun,
  v2RunCrossDiscuss,
  v2RunDiscardCompare,
  v2RunFuse,
  v2RunNodesForRun,
  v2RunReverifyCompare,
  v2RunsForThread,
  v2ThreadUuidForSession,
  v2WorktreeLeasesForRun,
  v2WorktreeLeasesForThread,
} from "./v2Bridge";

function verifyStatusText(status: VerificationStatus): string {
  if (status === "passed") return tr("已通过", "Verified");
  if (status === "failed") return tr("未通过", "Failed");
  if (status === "running") return tr("验货中…", "Verifying…");
  return tr("待验货", "Pending");
}

function formatCandidateTitle(raw: string): string {
  return raw.replace(/^Candidate\s+/i, tr("方案 ", "Candidate "));
}

function patchTotals(patch?: Patch): { files: number; add: number; del: number } {
  if (!patch) return { files: 0, add: 0, del: 0 };
  let add = 0;
  let del = 0;
  for (const f of patch.files_changed) {
    add += f.additions;
    del += f.deletions;
  }
  return { files: patch.files_changed.length, add, del };
}

/**
 * Zero-nested-card Compare Verification List embedded in the main chat timeline (D8/D9).
 * Uses macOS Golden Gate hairline-divided rows inside ONE calm outer frame + unified Turn Header.
 */
export function CompareMatrixCard(p: { c: Client; runId: string }) {
  const { c } = p;
  const busy = signal(false);

  const nodes = computed<RunNode[]>(() => {
    c.flowRevision();
    return v2RunNodesForRun(p.runId);
  });
  const patches = computed<Patch[]>(() => {
    c.flowRevision();
    return v2PatchesForRun(p.runId);
  });
  const leases = computed<WorktreeLeaseRecord[]>(() => {
    c.flowRevision();
    return v2WorktreeLeasesForRun(p.runId);
  });
  const activities = computed<RunActivityEvent[]>(() => {
    c.flowRevision();
    return v2RunActivitiesForRun(p.runId);
  });

  const activeNodeId = computed(() => {
    const sel = c.focusedCompareNodes()[p.runId];
    if (sel && nodes().some((n) => n.id === sel)) return sel;
    const green = leases().find((l) => l.verify_status === "passed")?.node_id;
    return green || nodes()[0]?.id || "";
  });

  const activeNode = computed(() =>
    nodes().find((n) => n.id === activeNodeId()) ?? nodes()[0],
  );
  const activeNodeIndex = computed(() => {
    const id = activeNodeId();
    const idx = nodes().findIndex((n) => n.id === id);
    return idx >= 0 ? idx : 0;
  });
  const activeLease = computed(() =>
    leases().find((l) => l.node_id === activeNodeId()),
  );
  const activePatch = computed(() =>
    patches().find((pt) => pt.node_id === activeNodeId()),
  );
  const activeActs = computed(() =>
    visibleToolActivities(
      activities().filter((ev) => ev.node_id === activeNodeId()),
    ),
  );
  const currentRun = computed(() => {
    c.flowRevision();
    const tid = v2ThreadUuidForSession(c.sid());
    if (!tid) return undefined;
    return v2RunsForThread(tid).find((r) => r.id === p.runId);
  });
  const activeMarkdown = computed(() => {
    c.flowRevision();
    const n = activeNode();
    if (!n) return "";
    return (v2NodeStreamOutput(n.id) || n.output_md || "").trim();
  });

  const allCleaned = computed(
    () =>
      leases().length > 0 &&
      leases().every((l) => l.status === "cleaned" || l.status === "adopted"),
  );
  const isFocusedInPanel = computed(
    () => c.visiblePanel() && c.tab() === "diff" && c.activeCompareRunId() === p.runId,
  );
  const passedCount = computed(
    () => leases().filter((l) => l.verify_status === "passed").length,
  );

  async function adoptSelected() {
    const nid = activeNodeId();
    if (!nid || busy()) return;
    const patch = patches().find((pt) => pt.node_id === nid);
    busy.set(true);
    try {
      await v2RunFuse({
        source_run_id: p.runId,
        strategy: "adopt_candidate",
        adopt_node_id: nid,
        adopt_patch_id: patch?.id ?? null,
        apply_immediately: true,
      });
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function discardAll() {
    if (busy()) return;
    busy.set(true);
    try {
      await v2RunDiscardCompare({
        source_run_id: p.runId,
        reason: tr("用户在对比矩阵中放弃所有候选方案", "Discarded all candidates in compare matrix"),
      });
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function discussDiffs() {
    if (busy()) return;
    busy.set(true);
    try {
      const started = await v2RunCrossDiscuss({
        source_run_id: p.runId,
        focus_prompt: tr(
          "聚焦对比各候选方案的实现差异、边界风险与可融合点",
          "Focus on architectural differences, edge-case risks, and best fusion path",
        ),
        agents: [],
      });
      c.flowRevision.update((n) => n + 1);
      if (started?.run?.id) {
        c.refresh(true);
      }
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  return (
    <View testID={"compare-matrix-" + p.runId} style={{ gap: 12 }}>
      {/* Single Full-Width Active Candidate Header (Synced 1:1 with Right Floating Switch Bar) */}
      <If when={activeNode()}>
        {(node) => {
          const harnessId = () => node().agent_id || "claude";
          const effortRaw = () => v2NodeEffort(p.runId, node().id, activeNodeIndex());
          const modelEffort = () => {
            const m = node().model ? shortModel(node().model!) : "";
            const e = effortRaw() ? levelName(effortRaw()) : "";
            return [m, e].filter(Boolean).join(" · ");
          };
          const nodeState = () => deriveNodeState(node());
          const vStatus = (): VerificationStatus =>
            activeLease()?.verify_status ?? activePatch()?.verification_status ?? "pending";
          const statusColor = () =>
            nodeState() === "done"
              ? t().success
              : nodeState() === "error"
                ? t().danger
                : nodeState() === "waiting"
                  ? t().warning
                  : t().primary;
          const stats = () => patchTotals(activePatch());
          const branch = () =>
            worktreeBranchLabel(
              activeLease()?.worktree_path || node().worktree_path,
              node().node_key,
            );
          return (
            <View style={{ gap: 12 }}>
              <View style={{ ...row, gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                <AgentMark id={harnessId()} size={18} />
                <Text style={text(13.5, 620, t().ink)}>{nameOf(harnessId())}</Text>
                <If when={!!modelEffort()}>
                  <View
                    style={{
                      paddingHorizontal: 7,
                      height: 21,
                      borderRadius: 6,
                      backgroundColor: t().fill,
                      borderWidth: 1,
                      borderColor: t().line,
                      justifyContent: "center",
                    }}
                  >
                    <Text style={mono(11, 400, t().copy)}>{modelEffort()}</Text>
                  </View>
                </If>
                <View
                  style={{
                    ...row,
                    gap: 5,
                    paddingHorizontal: 7,
                    height: 21,
                    borderRadius: 6,
                    backgroundColor:
                      nodeState() === "done"
                        ? t().successSubtle
                        : nodeState() === "error"
                          ? t().dangerSubtle
                          : nodeState() === "waiting"
                            ? t().warningSubtle
                            : t().primarySubtle,
                  }}
                >
                  <If
                    when={nodeState() === "running"}
                    else={
                      <View
                        style={{
                          width: 5.5,
                          height: 5.5,
                          borderRadius: radii.round,
                          backgroundColor: statusColor(),
                        }}
                      />
                    }
                  >
                    <PulseDots color={statusColor()} size={2.8} />
                  </If>
                  <Text style={text(11, 560, statusColor())}>
                    {nodeState() === "running"
                      ? tr("进行中", "Running")
                      : nodeState() === "waiting"
                        ? tr("待确认", "Waiting")
                        : nodeState() === "error"
                          ? tr("有报错", "Failed")
                          : verifyStatusText(vStatus())}
                  </Text>
                </View>
                <View style={{ ...row, gap: 4 }}>
                  <Icon name="git_branch" size={11.5} color={t().muted} />
                  <Text style={mono(11, 400, t().muted)}>{branch()}</Text>
                </View>
                <View style={{ flex: 1 }} />
                <If when={stats().files > 0}>
                  <View style={{ ...row, gap: 4 }}>
                    <Text style={{ ...mono(11, 400, t().muted), ...tabular }}>
                      {stats().files}f
                    </Text>
                    <Text style={{ ...mono(11, 560, t().success), ...tabular }}>
                      +{stats().add}
                    </Text>
                    <Text style={{ ...mono(11, 560, t().danger), ...tabular }}>
                      −{stats().del}
                    </Text>
                  </View>
                </If>
                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID={"compare-open-detail-" + p.runId}
                  onPress={() => c.openComparePanel(p.runId)}
                  style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6 }]}
                >
                  <Text style={text(12, 540, t().primary)}>
                    {isFocusedInPanel()
                      ? tr("右侧查看中", "Viewing")
                      : tr("Diff 与混选", "Diff & Mix")}
                  </Text>
                  <Icon name="external_link" size={11.5} color={t().primary} />
                </ActionButton>
              </View>

              {/* Full-Width Un-squeezed Markdown Output (Code blocks & tables stay full reading width) */}
              <If
                when={!!activeMarkdown()}
                else={
                  <View
                    style={{
                      paddingHorizontal: 14,
                      paddingVertical: 11,
                      borderRadius: radii.sheet,
                      borderWidth: 1,
                      borderColor:
                        nodeState() === "error" ? t().dangerBorder : t().line,
                      backgroundColor:
                        nodeState() === "error" ? t().dangerSubtle : t().fill,
                      ...row,
                      gap: 8,
                    }}
                  >
                    <If
                      when={nodeState() === "running"}
                      else={
                        <Icon
                          name={nodeState() === "error" ? "circle_alert" : "check"}
                          size={13.5}
                          color={nodeState() === "error" ? t().danger : t().success}
                        />
                      }
                    >
                      <PulseDots color={t().primary} size={3.2} />
                    </If>
                    <Text
                      style={{
                        ...text(
                          12.5,
                          nodeState() === "error" ? 500 : 400,
                          nodeState() === "error" ? t().danger : t().muted,
                        ),
                        flex: 1,
                      }}
                    >
                      {nodeState() === "error"
                        ? currentRun()?.error_detail ||
                          (node().error_code
                            ? tr(
                                `执行中断 (${node().error_code})：请确认已选择 Git 项目且执行者连接正常。`,
                                `Execution halted (${node().error_code}): ensure a Git project is selected and the agent is ready.`,
                              )
                            : tr(
                                "执行失败：请检查执行者连接状态，或先选择一个 Git 项目后再发起并行比较。",
                                "Execution failed: check agent connection or select a Git project before parallel compare.",
                              ))
                        : activeLease()?.strategy_summary ||
                          activePatch()?.summary ||
                          tr(
                            `${nameOf(harnessId())} 正在隔离工作树中分析并生成方案…`,
                            `${nameOf(harnessId())} is working in an isolated worktree…`,
                          )}
                    </Text>
                  </View>
                }
              >
                <TextView
                  markdown={activeMarkdown()}
                  selectable
                  links="report"
                  options={markdownOptions(nodeState() === "running")}
                  codeBlockLanguageLabel
                  codeBlockScrollbar
                  tableScrollbar
                  styles={markdownStyles(false)}
                />
              </If>

              {/* Single-Surface Recessed Tool Calls Trace (Zero Left Vertical Rail, Muted Gray Dots) */}
              <If when={activeActs().length > 0}>
                <View
                  style={{
                    width: "100%",
                    borderRadius: radii.sheet,
                    backgroundColor: t().fill,
                    paddingHorizontal: 8,
                    paddingVertical: 6,
                    gap: 2,
                  }}
                >
                  <Text style={{ ...muted(11.5, 480), paddingHorizontal: 4, paddingBottom: 2 }}>
                    {formatToolSummary(activeActs(), locale() === "en-US")}
                  </Text>
                  <Each of={activeActs().slice(-8)} key={(ev) => ev.id}>
                    {(ev) => {
                      const terminal = () =>
                        nodeState() === "done" || nodeState() === "error";
                      const tc = () =>
                        classifyToolCall(ev(), locale() === "en-US", terminal());
                      return (
                        <View
                          testID={"compare-trace-" + ev().id}
                          style={{
                            ...row,
                            gap: 7,
                            paddingHorizontal: 6,
                            minHeight: 25,
                          }}
                        >
                          <If when={tc().active} else={
                            <Icon
                              name={tc().exitCode !== null ? "circle_alert" : tc().icon}
                              size={12.5}
                              color={tc().exitCode !== null ? t().danger : t().muted}
                            />
                          }>
                            <PulseDots color={t().muted} size={2.6} />
                          </If>
                          <Text style={text(11.5, tc().exitCode !== null ? 540 : 480, tc().exitCode !== null ? t().danger : t().muted)}>
                            {tc().verb}
                          </Text>
                          <Text
                            style={{
                              ...mono(11.2, 400, t().copy),
                              flex: 1,
                              numberOfLines: 1,
                            }}
                          >
                            {tc().target}
                          </Text>
                          <If when={!!tc().delta}>
                            <Text style={mono(10.5, 400, t().muted)}>{tc().delta}</Text>
                          </If>
                          <If when={!tc().active && tc().exitCode !== null}>
                            <Text style={text(10.8, 560, t().danger)}>
                              Exited {tc().exitCode}
                            </Text>
                          </If>
                        </View>
                      );
                    }}
                  </Each>
                </View>
              </If>
            </View>
          );
        }}
      </If>

      {/* Compact Candidate Switcher Fallback when Right Floating Dock is hidden or Inspector is open */}
      <If when={c.visiblePanel() || c.chatWidth() < 680}>
        <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
          <Each of={nodes()} key={(n) => n.id}>
            {(node) => {
              const isPicked = () => activeNodeId() === node().id;
              return (
                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID={"compare-cand-" + node().node_key}
                  onPress={() => c.selectCompareNode(p.runId, node().id)}
                  style={[
                    actionLayout.row,
                    {
                      ...row,
                      gap: 5,
                      height: 26,
                      paddingHorizontal: 9,
                      borderRadius: radii.round,
                      borderWidth: 1,
                      borderColor: isPicked() ? t().primaryBorder : t().line,
                      backgroundColor: isPicked() ? t().primarySubtle : t().fill,
                    },
                  ]}
                >
                  <AgentMark id={node().agent_id || "claude"} size={13} />
                  <Text style={text(11.5, isPicked() ? 600 : 480, isPicked() ? t().primary : t().copy)}>
                    {formatCandidateTitle(node().label)}
                  </Text>
                </ActionButton>
              );
            }}
          </Each>
        </View>
      </If>

      {/* Clean Single Footer Bar */}
      <If
        when={!allCleaned()}
        else={
          <Text style={muted(12)}>
            {tr("本轮对比已收尾，临时工作树已自动清理。", "Compare round resolved; temporary worktrees cleaned.")}
          </Text>
        }
      >
        <View style={{ ...row, gap: 8, flexWrap: "wrap", alignItems: "center" }}>
          <ActionButton
            variant="default"
            size="sm"
            testID={"compare-adopt-" + p.runId}
            disabled={busy() || !activeNodeId()}
            loading={busy()}
            onPress={() => void adoptSelected()}
          >
            {tr("采纳当前方案", "Adopt Current")}
          </ActionButton>
          <ActionButton
            variant="outline"
            size="sm"
            testID={"compare-fuse-" + p.runId}
            disabled={busy()}
            onPress={() => c.openComparePanel(p.runId, 2)}
          >
            {tr("智能融合", "Smart Fuse")}
          </ActionButton>
          <ActionButton
            variant="ghost"
            size="sm"
            testID={"compare-discuss-" + p.runId}
            disabled={busy()}
            onPress={() => void discussDiffs()}
          >
            {tr("讨论差异", "Discuss")}
          </ActionButton>
          <View style={{ flex: 1 }} />
          <ActionButton
            variant="ghost"
            size="sm"
            testID={"compare-discard-" + p.runId}
            disabled={busy()}
            onPress={() => void discardAll()}
          >
            <Text style={muted(12, 500)}>{tr("放弃", "Discard")}</Text>
          </ActionButton>
        </View>
      </If>
    </View>
  );
}

/**
 * Kept exported for backwards compatibility if referenced externally; primary UI now lives
 * in the session top bar (`ui/navigation.tsx`, Decision 3A).
 */
export function CompareLimboBar(p: { c: Client }) {
  const { c } = p;
  const pendingLeases = computed<WorktreeLeaseRecord[]>(() => {
    c.flowRevision();
    const tid = v2ThreadUuidForSession(c.sid());
    if (!tid) return [];
    return v2WorktreeLeasesForThread(tid).filter((l) => l.status === "awaiting_decision");
  });
  const latestCompareRunId = computed(() => pendingLeases()[0]?.run_id || "");

  return (
    <If when={pendingLeases().length > 0}>
      <ActionButton
        variant="ghost"
        size="xs"
        testID="compare-limbo-bar"
        onPress={() => c.openComparePanel(latestCompareRunId())}
        style={[
          actionLayout.row,
          {
            ...row,
            gap: 6,
            paddingHorizontal: 10,
            paddingVertical: 5,
            borderRadius: radii.round,
            backgroundColor: t().faint,
          },
        ]}
      >
        <View style={{ width: 6, height: 6, borderRadius: radii.round, backgroundColor: t().primary }} />
        <Text style={text(12, 520, t().primary)}>
          {tr(`${pendingLeases().length} 份待决策`, `${pendingLeases().length} pending`)}
        </Text>
      </ActionButton>
    </If>
  );
}

/**
 * Right-hand Compare Detail Panel (`ui/panel.tsx` `diff` tab when `activeCompareRunId` is set):
 * - Sub-tab 0: Unified / Split Diff + 1-click Re-verify (`run.reverify_compare`)
 * - Sub-tab 1: Surgical Hunk Mix (`FuseStrategy::MixByHunk`) — flat hairline-grouped files
 * - Sub-tab 2: Verification-Guided Semantic Fusion (`FuseStrategy::AgentSynthesize`)
 */
export function CompareDetailPanel(p: { c: Client; runId: string }) {
  const { c } = p;
  const subTab = signal(c.activeCompareSubTab());
  const splitMode = signal(false);
  const selectedPatchId = signal("");
  const diffCache = signal<Record<string, PatchGetDiffResult>>({});
  const selectedHunks = signal<Record<string, string[]>>({});
  const expandedHunks = signal<Record<string, boolean>>({});
  const chefAgent = signal<string>("");
  const fusionNote = signal("");
  const busy = signal(false);
  const statusMsg = signal("");

  effect(() => {
    subTab.set(c.activeCompareSubTab());
  });

  const nodes = computed(() => {
    c.flowRevision();
    return v2RunNodesForRun(p.runId);
  });
  const patches = computed(() => {
    c.flowRevision();
    return v2PatchesForRun(p.runId);
  });
  const leases = computed(() => {
    c.flowRevision();
    return v2WorktreeLeasesForRun(p.runId);
  });

  const activePatch = computed<Patch | undefined>(() => {
    const id = selectedPatchId();
    return patches().find((pt) => pt.id === id) ?? patches()[0];
  });

  effect(() => {
    const list = patches();
    for (const pt of list) {
      if (diffCache()[pt.id]) continue;
      void v2PatchDiff(pt.id)
        .then((res) => {
          diffCache.update((prev) => ({ ...prev, [pt.id]: res }));
        })
        .catch(() => {});
    }
  });

  const defaultChefId = computed(() => {
    const greenNode = leases().find((l) => l.verify_status === "passed")?.node_id;
    const matchNode = nodes().find((n) => n.id === greenNode) ?? nodes()[0];
    return chefAgent() || matchNode?.agent_id || c.target() || "claude";
  });

  function toggleHunk(patchId: string, hunkId: string, checked: boolean) {
    selectedHunks.update((prev) => {
      const cur = prev[patchId] ?? [];
      const next = checked
        ? [...new Set([...cur, hunkId])]
        : cur.filter((h) => h !== hunkId);
      return { ...prev, [patchId]: next };
    });
  }

  function seedRevisionComment(candidateTitle: string, filePath: string) {
    const label = formatCandidateTitle(candidateTitle);
    const prefix = tr(
      `关于「${label}」对 ${filePath} 的改动，请调整：`,
      `Regarding ${label} changes in ${filePath}, please adjust: `,
    );
    c.draft.set(prefix);
    statusMsg.set(
      tr(
        `已将 ${filePath} 填入底部输入框，可直接补充修改意见`,
        `Seeded ${filePath} into composer for targeted revision`,
      ),
    );
  }

  async function reverifyLease(leaseId: string) {
    if (busy()) return;
    busy.set(true);
    statusMsg.set("");
    try {
      const updated = await v2RunReverifyCompare({ lease_id: leaseId });
      statusMsg.set(
        updated.verify_status === "passed"
          ? tr("重新验货通过", "Re-verification passed")
          : tr("验货未通过，请查看日志", "Verification failed"),
      );
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function applyHunkMix() {
    const picks: { file_path: string; patch_id: string; hunk_ids: string[] }[] = [];
    const byPatch = selectedHunks();
    for (const [patchId, hids] of Object.entries(byPatch)) {
      if (!hids.length) continue;
      const diffData = diffCache()[patchId];
      const byFile = new Map<string, string[]>();
      for (const f of diffData?.files ?? []) {
        const matched = f.hunks
          .filter((h) => hids.includes(h.hunk_id))
          .map((h) => h.hunk_id);
        if (matched.length) byFile.set(f.path, matched);
      }
      for (const [file_path, hunk_ids] of byFile) {
        picks.push({ file_path, patch_id: patchId, hunk_ids });
      }
    }
    if (!picks.length) {
      c.error.set(tr("请至少勾选一个代码片段（Hunk）", "Select at least one hunk to mix"));
      return;
    }
    busy.set(true);
    statusMsg.set("");
    try {
      await v2RunFuse({
        source_run_id: p.runId,
        strategy: "mix_by_hunk",
        hunk_picks: picks,
        verify_before_apply: true,
        apply_immediately: true,
      });
      statusMsg.set(tr("Hunk 混选已验证并合入主工作区", "Hunk mix verified and applied"));
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function runVerifiedFusion(applyNow: boolean) {
    if (busy()) return;
    busy.set(true);
    statusMsg.set("");
    try {
      const res = await v2RunFuse({
        source_run_id: p.runId,
        strategy: "agent_synthesize",
        synthesizer: {
          agent_id: defaultChefId(),
          role_tag: "Fusion Chef",
        },
        instructions: fusionNote().trim() || null,
        verify_before_apply: true,
        apply_immediately: applyNow,
      });
      statusMsg.set(
        applyNow
          ? tr("语义融合已通过验货并合入主工作区", "Semantic fusion verified and applied")
          : tr(
              `已生成融合补丁（${res.patch?.files_changed.length ?? 0} 个文件）`,
              `Generated fused patch (${res.patch?.files_changed.length ?? 0} files)`,
            ),
      );
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  return (
    <View testID="compare-detail-panel" style={{ flex: 1, minHeight: 0 }}>
      <View
        style={{
          ...row,
          paddingHorizontal: 14,
          paddingVertical: 9,
          gap: 8,
          borderBottomWidth: 1,
          borderColor: t().line,
        }}
      >
        <View style={{ flex: 1, minWidth: 0 }}>
          <Segments
            id="compare-detail-tabs"
            label={tr("对比视图", "Compare view")}
            tabs
            compact
            options={[
              tr("候选 Diff", "Candidate Diff"),
              tr("Hunk 混选", "Hunk Mix"),
              tr("智能融合", "Smart Fuse"),
            ]}
            selected={subTab()}
            change={subTab.set}
          />
        </View>
        <If when={subTab() === 0}>
          <ActionButton
            variant="ghost"
            size="xs"
            onPress={() => splitMode.update((v) => !v)}
            style={[actionLayout.row, { paddingHorizontal: 6 }]}
          >
            <Text style={muted(12, 500)}>
              {splitMode() ? tr("单栏", "Unified") : tr("并排", "Split")}
            </Text>
          </ActionButton>
        </If>
      </View>

      <If when={statusMsg()}>
        <View
          style={{
            ...row,
            gap: 6,
            paddingHorizontal: 14,
            paddingVertical: 8,
            backgroundColor: t().faint,
            borderBottomWidth: 1,
            borderColor: t().line,
          }}
        >
          <Icon name="check" size={13} color={t().success} />
          <Text style={text(12, 500, t().ink)}>{statusMsg()}</Text>
        </View>
      </If>

      {/* Tab 0: Candidate Diff + Re-verify */}
      <If when={subTab() === 0}>
        <If
          when={activePatch()}
          else={
            <Empty
              icon="file_diff"
              title={tr("尚无代码补丁", "No candidate diffs yet")}
              detail={tr(
                "候选执行者修改文件后，这里会自动展示完整 Diff 与验货结果。",
                "Full candidate diffs and verification logs will appear here once files are modified.",
              )}
            />
          }
        >
          {(patch) => {
            const lease = () => leases().find((l) => l.node_id === patch().node_id);
            const rawDiff = () => diffCache()[patch().id]?.diff_text ?? "";
            return (
              <View style={{ flex: 1, minHeight: 0 }}>
                <View
                  style={{
                    ...row,
                    gap: 4,
                    paddingHorizontal: 14,
                    paddingVertical: 7,
                    flexWrap: "wrap",
                    borderBottomWidth: 1,
                    borderColor: t().line,
                    backgroundColor: t().fill,
                  }}
                >
                  <Each of={patches()} key={(pt) => pt.id}>
                    {(pt) => {
                      const active = () => pt().id === patch().id;
                      const matchNode = () => nodes().find((n) => n.id === pt().node_id);
                      const matchLease = () => leases().find((l) => l.node_id === pt().node_id);
                      const add = () => pt().files_changed.reduce((s, f) => s + (f.additions || 0), 0);
                      const del = () => pt().files_changed.reduce((s, f) => s + (f.deletions || 0), 0);
                      return (
                        <ActionButton
                          variant="ghost"
                          size="xs"
                          onPress={() => selectedPatchId.set(pt().id)}
                          style={[
                            actionLayout.row,
                            {
                              ...row,
                              gap: 5,
                              paddingHorizontal: 9,
                              paddingVertical: 4,
                              borderRadius: radii.tag,
                              backgroundColor: active() ? t().raised : "transparent",
                            },
                          ]}
                        >
                          <If when={matchNode()?.agent_id}>
                            <AgentMark id={matchNode()!.agent_id!} size={13} />
                          </If>
                          <Text style={active() ? text(12, 600) : muted(12, 500)}>
                            {formatCandidateTitle(pt().title)}
                          </Text>
                          <If when={matchLease()}>
                            {(l) => (
                              <View
                                style={{
                                  width: 5,
                                  height: 5,
                                  borderRadius: radii.round,
                                  backgroundColor:
                                    l().verify_status === "passed"
                                      ? t().success
                                      : l().verify_status === "failed"
                                        ? t().danger
                                        : t().muted,
                                }}
                              />
                            )}
                          </If>
                          <If when={add() > 0}>
                            <Text style={{ fontFamily: "Menlo", fontSize: 10.5, fontVariant: ["tabular-nums"], color: t().success }}>
                              +{add()}
                            </Text>
                          </If>
                          <If when={del() > 0}>
                            <Text style={{ fontFamily: "Menlo", fontSize: 10.5, fontVariant: ["tabular-nums"], color: t().danger }}>
                              −{del()}
                            </Text>
                          </If>
                        </ActionButton>
                      );
                    }}
                  </Each>
                  <View style={{ flex: 1 }} />
                  <If when={patch().files_changed[0]?.path}>
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      testID={"compare-revise-" + patch().id}
                      onPress={() =>
                        seedRevisionComment(
                          patch().title,
                          patch().files_changed[0]!.path,
                        )
                      }
                      style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6 }]}
                    >
                      <Icon name="square_pen" size={11.5} color={t().primary} />
                      <Text style={text(12, 500, t().primary)}>
                        {tr("提意见", "Revise")}
                      </Text>
                    </ActionButton>
                  </If>
                  <If when={lease()}>
                    {(l) => (
                      <ActionButton
                        variant="ghost"
                        size="xs"
                        disabled={busy()}
                        testID="compare-reverify"
                        onPress={() => void reverifyLease(l().id)}
                        style={[actionLayout.row, { paddingHorizontal: 6 }]}
                      >
                        <Text style={muted(12, 500)}>{tr("重新验货", "Re-verify")}</Text>
                      </ActionButton>
                    )}
                  </If>
                </View>
                <If
                  when={rawDiff().includes("@@")}
                  else={
                    <View style={{ flex: 1, padding: 16, gap: 8, justifyContent: "center", alignItems: "center" }}>
                      <If when={!diffCache()[patch().id]} else={<Text style={muted(12.5)}>{rawDiff() || patch().summary}</Text>}>
                        <Spinner size="sm" />
                      </If>
                    </View>
                  }
                >
                  <DiffView
                    {...codeMetrics}
                    styles={diffStyles()}
                    testID="compare-diff-view"
                    patch={rawDiff()}
                    language={patch().files_changed[0]?.path || "diff"}
                    layout={splitMode() ? "split" : "unified"}
                    lineNumbers
                    softWrap
                    style={{ flex: 1 }}
                  />
                </If>
              </View>
            );
          }}
        </If>
      </If>

      {/* Tab 1: Surgical Hunk Mix (Flat Hairline Groups, Zero Nested Boxes) */}
      <If when={subTab() === 1}>
        <View style={{ flex: 1, minHeight: 0 }}>
          <Scroll style={{ flex: 1 }} contentStyle={{ padding: 16, gap: 14 }}>
            <Text style={{ ...muted(12), lineHeight: 18 }}>
              {tr(
                "勾选不同候选中的代码块（Hunk），Legato 会在独立沙盒预验证后再合入主工作区。",
                "Pick hunks across candidates; Legato verifies the combined result in a staging worktree before applying.",
              )}
            </Text>
            <Each of={patches()} key={(pt) => pt.id}>
              {(pt) => {
                const parsed = () => diffCache()[pt().id]?.files ?? [];
                return (
                  <View style={{ gap: 8 }}>
                    <Text style={text(12.5, 600)}>{formatCandidateTitle(pt().title)}</Text>
                    <View
                      style={{
                        borderRadius: radii.field,
                        borderWidth: 1,
                        borderColor: t().line,
                        overflow: "hidden",
                      }}
                    >
                      <Each of={parsed()} key={(f) => f.path}>
                        {(f, idx) => (
                          <View
                            style={{
                              gap: 6,
                              paddingHorizontal: 12,
                              paddingVertical: 10,
                              borderTopWidth: idx() > 0 ? 1 : 0,
                              borderColor: t().line,
                            }}
                          >
                            <View style={{ ...row, gap: 8, alignItems: "center" }}>
                              <Text style={{ fontFamily: "Menlo", fontSize: 12, color: t().ink, flex: 1, numberOfLines: 1 }}>
                                {f().path}
                              </Text>
                              <View style={{ ...row, gap: 4 }}>
                                <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().success }}>
                                  +{f().additions}
                                </Text>
                                <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().danger }}>
                                  −{f().deletions}
                                </Text>
                              </View>
                              <ActionButton
                                variant="ghost"
                                size="xs"
                                testID={"compare-revise-file-" + pt().id + "-" + idx()}
                                onPress={() => seedRevisionComment(pt().title, f().path)}
                                style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6 }]}
                              >
                                <Icon name="square_pen" size={11} color={t().primary} />
                                <Text style={text(11.5, 500, t().primary)}>
                                  {tr("提意见", "Revise")}
                                </Text>
                              </ActionButton>
                            </View>
                            <Each of={f().hunks} key={(h) => h.hunk_id}>
                              {(h) => {
                                const checked = () =>
                                  (selectedHunks()[pt().id] ?? []).includes(h().hunk_id);
                                const hunkKey = () => `${pt().id}:${h().hunk_id}`;
                                const isExpanded = () => !!expandedHunks()[hunkKey()];
                                const allLines = () => h().lines ?? [];
                                const previewLines = () =>
                                  isExpanded() ? allLines() : allLines().slice(0, 10);
                                const hiddenCount = () =>
                                  Math.max(0, allLines().length - previewLines().length);
                                return (
                                  <View style={{ gap: 5, paddingTop: 4 }}>
                                    <View style={{ ...row, gap: 8, alignItems: "center" }}>
                                      <Checkbox
                                        checked={checked()}
                                        accessibilityLabel={h().hunk_id}
                                        onChange={({ checked: on }) =>
                                          toggleHunk(pt().id, h().hunk_id, on)
                                        }
                                      />
                                      <Text
                                        style={{
                                          fontFamily: "Menlo",
                                          fontSize: 11,
                                          color: t().muted,
                                          flex: 1,
                                          numberOfLines: 1,
                                        }}
                                      >
                                        {h().header}
                                      </Text>
                                      <Text style={{ fontFamily: "Menlo", fontSize: 10.5, color: t().success }}>
                                        +{h().additions}
                                      </Text>
                                      <Text style={{ fontFamily: "Menlo", fontSize: 10.5, color: t().danger }}>
                                        −{h().deletions}
                                      </Text>
                                    </View>
                                    <If when={previewLines().length > 0}>
                                      <View
                                        style={{
                                          marginLeft: 24,
                                          borderRadius: radii.tag,
                                          borderWidth: 1,
                                          borderColor: checked() ? t().primary + "55" : t().line,
                                          backgroundColor: t().fill,
                                          overflow: "hidden",
                                          paddingVertical: 4,
                                        }}
                                      >
                                        <Each of={previewLines()} key={(line, li) => h().hunk_id + "-" + li + "-" + line.slice(0, 12)}>
                                          {(line) => {
                                            const isAdd = () => line().startsWith("+") && !line().startsWith("+++");
                                            const isDel = () => line().startsWith("-") && !line().startsWith("---");
                                            return (
                                              <View
                                                style={{
                                                  paddingHorizontal: 8,
                                                  paddingVertical: 1,
                                                  backgroundColor: isAdd()
                                                    ? t().success + "16"
                                                    : isDel()
                                                      ? t().danger + "16"
                                                      : "transparent",
                                                }}
                                              >
                                                <Text
                                                  style={{
                                                    fontFamily: "Menlo",
                                                    fontSize: 11,
                                                    lineHeight: 16,
                                                    color: isAdd()
                                                      ? t().success
                                                      : isDel()
                                                        ? t().danger
                                                        : t().copy,
                                                    numberOfLines: 1,
                                                  }}
                                                >
                                                  {line()}
                                                </Text>
                                              </View>
                                            );
                                          }}
                                        </Each>
                                        <If when={hiddenCount() > 0 || (isExpanded() && allLines().length > 10)}>
                                          <ActionButton
                                            variant="ghost"
                                            size="xs"
                                            onPress={() =>
                                              expandedHunks.update((prev) => ({
                                                ...prev,
                                                [hunkKey()]: !prev[hunkKey()],
                                              }))
                                            }
                                            style={[
                                              actionLayout.row,
                                              { paddingHorizontal: 8, paddingTop: 2 },
                                            ]}
                                          >
                                            <Text
                                              style={{
                                                fontFamily: "Menlo",
                                                fontSize: 11,
                                                color: t().primary,
                                              }}
                                            >
                                              {isExpanded()
                                                ? tr("收起代码行", "Collapse lines")
                                                : tr(
                                                    `展开其余 ${hiddenCount()} 行`,
                                                    `Show ${hiddenCount()} more lines`,
                                                  )}
                                            </Text>
                                          </ActionButton>
                                        </If>
                                      </View>
                                    </If>
                                  </View>
                                );
                              }}
                            </Each>
                          </View>
                        )}
                      </Each>
                    </View>
                  </View>
                );
              }}
            </Each>
          </Scroll>
          <View
            style={{
              ...row,
              padding: 14,
              borderTopWidth: 1,
              borderColor: t().line,
              justifyContent: "flex-end",
              gap: 8,
            }}
          >
            <ActionButton
              variant="default"
              size="sm"
              testID="compare-apply-hunk-mix"
              disabled={busy()}
              loading={busy()}
              onPress={() => void applyHunkMix()}
            >
              {tr("沙盒验货并合入混选", "Verify & Apply Hunk Mix")}
            </ActionButton>
          </View>
        </View>
      </If>

      {/* Tab 2: D9 Verification-Guided Semantic Fusion */}
      <If when={subTab() === 2}>
        <Scroll style={{ flex: 1 }} contentStyle={{ padding: 16, gap: 16 }}>
          <View style={{ gap: 8 }}>
            <Text style={text(13, 600)}>
              {tr("融合主厨", "Fusion Chef")}
            </Text>
            <Text style={muted(12)}>
              {tr("默认已选验货最优候选，点击可随时切换。", "Defaults to the best verified candidate; click to switch.")}
            </Text>
            <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
              <Each of={c.agents()} key={(a) => a}>
                {(aid) => {
                  const chosen = () => defaultChefId() === aid();
                  return (
                    <ActionButton
                      variant="ghost"
                      size="sm"
                      testID={"fusion-chef-" + aid()}
                      disabled={!!c.unavailable(aid())}
                      onPress={() => chefAgent.set(aid())}
                      style={[
                        actionLayout.row,
                        {
                          ...row,
                          gap: 6,
                          paddingHorizontal: 10,
                          paddingVertical: 5,
                          borderRadius: radii.field,
                          borderWidth: 1,
                          borderColor: chosen() ? t().primary : t().line,
                          backgroundColor: chosen() ? t().faint : "transparent",
                        },
                      ]}
                    >
                      <AgentMark id={aid()} size={14} />
                      <Text style={text(12, chosen() ? 600 : 480, chosen() ? t().primary : t().ink)}>
                        {nameOf(aid())}
                      </Text>
                    </ActionButton>
                  );
                }}
              </Each>
            </View>
          </View>

          <View style={{ gap: 6 }}>
            <Text style={text(12.5, 600)}>
              {tr("融合指引（可选）", "Fusion Directives (optional)")}
            </Text>
            <Textarea
              testID="fusion-instructions-input"
              accessibilityLabel={tr("融合指引", "Fusion directives")}
              value={fusionNote()}
              onChange={({ value }) => fusionNote.set(value)}
              submitBehavior="newline"
              placeholder={tr(
                "例如：采用方案 A 的接口设计与方案 B 的边界异常处理，保持测试全绿…",
                "e.g., Take Candidate A's API surface and Candidate B's edge-case error handling…",
              )}
              style={formField(72, true)}
            />
            <Text style={{ ...muted(11.5), lineHeight: 17 }}>
              {tr(
                "主厨将在独立 Fusion Worktree 中读取全量 Diff，自动验货并在报错时最多自愈 2 轮。",
                "The chef operates in an isolated Fusion Worktree with full diffs and up to 2 self-fix rounds on verification errors.",
              )}
            </Text>
          </View>

          <View style={{ ...row, gap: 8, justifyContent: "flex-end", flexWrap: "wrap" }}>
            <ActionButton
              variant="outline"
              size="sm"
              testID="fusion-run-preview"
              disabled={busy()}
              loading={busy()}
              onPress={() => void runVerifiedFusion(false)}
            >
              {tr("仅生成并验货", "Fuse & Verify Only")}
            </ActionButton>
            <ActionButton
              variant="default"
              size="sm"
              testID="fusion-run-apply"
              disabled={busy()}
              loading={busy()}
              onPress={() => void runVerifiedFusion(true)}
            >
              {tr("验证通过后合入", "Verify & Apply Fusion")}
            </ActionButton>
          </View>
        </Scroll>
      </If>
    </View>
  );
}
