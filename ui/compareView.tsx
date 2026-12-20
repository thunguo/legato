import { Badge, Button as ActionButton, Checkbox, Spinner, Textarea } from "nsh-longbridge";
import { View, Text, Scroll, signal, computed, effect } from "nsh";
import { DiffView } from "nsh/base";
import type {
  Patch,
  PatchGetDiffResult,
  RunNode,
  VerificationStatus,
  WorktreeLeaseRecord,
} from "./generated/protocol.ts";
import { actionLayout, codeMetrics, diffStyles, radii } from "./design";
import { AgentMark } from "./agentMark";
import { Button, Empty, Icon, muted, row, text, theme as t } from "./common";
import { Segments } from "./controls";
import { formField } from "./formControls";
import { tr } from "./i18n/index.ts";
import { nameOf, type Client } from "./client";
import {
  v2PatchDiff,
  v2PatchesForRun,
  v2RunCrossDiscuss,
  v2RunDiscardCompare,
  v2RunFuse,
  v2RunNodesForRun,
  v2RunReverifyCompare,
  v2ThreadUuidForSession,
  v2WorktreeLeasesForRun,
  v2WorktreeLeasesForThread,
} from "./v2Bridge";

function verifyBadgeLabel(status: VerificationStatus): string {
  if (status === "passed") return tr("检查通过", "Verified");
  if (status === "failed") return tr("检查未通过", "Failed");
  if (status === "running") return tr("验货中…", "Verifying…");
  return tr("待验货", "Pending");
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
 * Clean 2–3 column Compare Verification Matrix Card embedded in the main chat timeline (D8/D9).
 * Replaces the cluttered 8-button candidate wall with 3 crisp exits: Adopt / Fuse / Discard
 * plus 1 secondary "Discuss Differences" (G2 parked worktrees).
 */
export function CompareMatrixCard(p: { c: Client; runId: string }) {
  const { c } = p;
  const busy = signal(false);
  const selectedNodeId = signal<string>("");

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

  const activeNodeId = computed(() => {
    const sel = selectedNodeId();
    if (sel && nodes().some((n) => n.id === sel)) return sel;
    // Default to first verification-passed candidate, else first node.
    const green = leases().find((l) => l.verify_status === "passed")?.node_id;
    return green || nodes()[0]?.id || "";
  });

  const allCleaned = computed(
    () =>
      leases().length > 0 &&
      leases().every((l) => l.status === "cleaned" || l.status === "adopted"),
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
        // Right-panel room opens automatically once room push arrives.
        c.refresh(true);
      }
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  return (
    <View
      testID={"compare-matrix-" + p.runId}
      style={{
        gap: 10,
        padding: 14,
        borderRadius: radii.sheet,
        borderWidth: 1,
        borderColor: t().line,
        backgroundColor: t().fill,
      }}
    >
      <View style={{ ...row, gap: 8 }}>
        <Icon name="file_diff" size={14} color={t().primary} />
        <Text style={{ ...text(13, 600), flex: 1 }}>
          {tr(
            `方案对比矩阵 · ${nodes().length} 个隔离候选`,
            `Compare Matrix · ${nodes().length} isolated candidates`,
          )}
        </Text>
        <ActionButton
          variant="ghost"
          size="xs"
          testID={"compare-open-detail-" + p.runId}
          onPress={() => c.openComparePanel(p.runId)}
          style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6 }]}
        >
          <Text style={text(12, 540, t().primary)}>
            {tr("并排 Diff 与混选", "Diff & Hunk Mix")}
          </Text>
          <Icon name="external_link" size={12} color={t().primary} />
        </ActionButton>
      </View>

      {/* Candidate Cards */}
      <View style={{ gap: 8 }}>
        <Each of={nodes()} key={(n) => n.id}>
          {(node) => {
            const lease = () => leases().find((l) => l.node_id === node().id);
            const patch = () => patches().find((pt) => pt.node_id === node().id);
            const stats = () => patchTotals(patch());
            const vStatus = (): VerificationStatus =>
              lease()?.verify_status ?? patch()?.verification_status ?? "pending";
            const isPicked = () => activeNodeId() === node().id;
            return (
              <ActionButton
                variant="ghost"
                size="md"
                testID={"compare-cand-" + node().node_key}
                onPress={() => selectedNodeId.set(node().id)}
                style={[
                  actionLayout.stack,
                  {
                    paddingHorizontal: 12,
                    paddingVertical: 10,
                    gap: 6,
                    borderRadius: radii.field,
                    borderWidth: 1,
                    borderColor: isPicked() ? t().primary : t().line,
                    backgroundColor: isPicked() ? t().raised : t().paper,
                    alignItems: "stretch",
                  },
                ]}
              >
                <View style={{ ...row, gap: 8, flexWrap: "wrap" }}>
                  <AgentMark id={node().agent_id || "claude"} size={15} />
                  <Text style={{ ...text(12.5, 600), flex: 1, numberOfLines: 1 }}>
                    {node().label}
                  </Text>
                  <If when={vStatus() === "running"}>
                    <Spinner size="sm" />
                  </If>
                  <Badge
                    variant={
                      vStatus() === "passed"
                        ? "secondary"
                        : vStatus() === "failed"
                          ? "destructive"
                          : "outline"
                    }
                  >
                    {verifyBadgeLabel(vStatus())}
                  </Badge>
                  <If when={stats().files > 0}>
                    <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().muted }}>
                      {stats().files}f +{stats().add}/-{stats().del}
                    </Text>
                  </If>
                </View>
                <Text style={{ ...muted(12), numberOfLines: 2, lineHeight: 17 }}>
                  {lease()?.strategy_summary ||
                    patch()?.summary ||
                    node().output_md.split("\n")[0] ||
                    tr("候选方案已就绪", "Candidate ready")}
                </Text>
              </ActionButton>
            );
          }}
        </Each>
      </View>

      {/* 3 Clean Primary Exits + 1 Secondary G2 Discuss Link */}
      <If
        when={!allCleaned()}
        else={
          <Text style={muted(12)}>
            {tr("本轮对比已收尾，临时工作树已自动清理。", "Compare round resolved; temporary worktrees cleaned.")}
          </Text>
        }
      >
        <View style={{ ...row, gap: 6, flexWrap: "wrap", paddingTop: 4 }}>
          <ActionButton
            variant="default"
            size="sm"
            testID={"compare-adopt-" + p.runId}
            disabled={busy() || !activeNodeId()}
            loading={busy()}
            onPress={() => void adoptSelected()}
          >
            {tr("采纳选中", "Adopt")}
          </ActionButton>
          <ActionButton
            variant="outline"
            size="sm"
            testID={"compare-fuse-" + p.runId}
            disabled={busy()}
            onPress={() => c.openComparePanel(p.runId)}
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
            <Text style={text(12, 500, t().muted)}>{tr("放弃", "Discard")}</Text>
          </ActionButton>
        </View>
      </If>
    </View>
  );
}

/**
 * D12 Gentle Parallel Limbo Reminder Bar above the composer when a thread has unresolved
 * `awaiting_decision` Compare worktrees. Never blocks sending new messages on main workspace!
 */
export function CompareLimboBar(p: { c: Client }) {
  const { c } = p;
  const busy = signal(false);
  const pendingLeases = computed<WorktreeLeaseRecord[]>(() => {
    c.flowRevision();
    const tid = v2ThreadUuidForSession(c.sid());
    if (!tid) return [];
    return v2WorktreeLeasesForThread(tid).filter((l) => l.status === "awaiting_decision");
  });
  const latestCompareRunId = computed(() => pendingLeases()[0]?.run_id || "");

  async function discardLatest() {
    const rid = latestCompareRunId();
    if (!rid || busy()) return;
    busy.set(true);
    try {
      await v2RunDiscardCompare({ source_run_id: rid });
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  return (
    <If when={pendingLeases().length > 0}>
      <View
        testID="compare-limbo-bar"
        style={{
          ...row,
          gap: 8,
          paddingHorizontal: 12,
          paddingVertical: 7,
          borderRadius: radii.field,
          borderWidth: 1,
          borderColor: t().line,
          backgroundColor: t().fill,
          flexWrap: "wrap",
        }}
      >
        <Icon name="file_diff" size={13} color={t().primary} />
        <Text style={{ ...text(12, 480, t().copy), flex: 1, minWidth: 140, numberOfLines: 1 }}>
          {tr(
            `${pendingLeases().length} 个待决策候选方案（可随时继续发新消息）`,
            `${pendingLeases().length} candidate(s) awaiting decision · chat freely`,
          )}
        </Text>
        <ActionButton
          variant="outline"
          size="xs"
          testID="limbo-open-compare"
          onPress={() => c.openComparePanel(latestCompareRunId())}
        >
          {tr("回到对比矩阵", "View Compare")}
        </ActionButton>
        <ActionButton
          variant="ghost"
          size="xs"
          testID="limbo-discard-compare"
          disabled={busy()}
          onPress={() => void discardLatest()}
        >
          {tr("全部放弃", "Discard")}
        </ActionButton>
      </View>
    </If>
  );
}

/**
 * Right-hand Compare Detail Panel (`ui/panel.tsx` `diff` tab when `activeCompareRunId` is set):
 * - Sub-tab 0: Side-by-side / Unified Diff + 1-click Re-verify (`run.reverify_compare`)
 * - Sub-tab 1: Surgical Hunk Mix (`FuseStrategy::MixByHunk`) with staging verification
 * - Sub-tab 2: Verification-Guided Semantic Fusion (`FuseStrategy::AgentSynthesize`) with D9 Chef Picker
 */
export function CompareDetailPanel(p: { c: Client; runId: string }) {
  const { c } = p;
  const subTab = signal(0);
  const splitMode = signal(false);
  const selectedPatchId = signal("");
  const diffCache = signal<Record<string, PatchGetDiffResult>>({});
  const selectedHunks = signal<Record<string, string[]>>({});
  const chefAgent = signal<string>("");
  const fusionNote = signal("");
  const busy = signal(false);
  const statusMsg = signal("");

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

  // Auto-load unified diffs + parsed hunks for all patches of this Compare run.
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
          paddingVertical: 10,
          gap: 8,
          borderBottomWidth: 1,
          borderColor: t().line,
        }}
      >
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
        <View style={{ flex: 1 }} />
        <If when={subTab() === 0}>
          <ActionButton
            variant="ghost"
            size="xs"
            onPress={() => splitMode.update((v) => !v)}
          >
            {splitMode() ? tr("单栏", "Unified") : tr("并排", "Split")}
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
                    gap: 6,
                    paddingHorizontal: 14,
                    paddingVertical: 8,
                    flexWrap: "wrap",
                    borderBottomWidth: 1,
                    borderColor: t().line,
                  }}
                >
                  <Each of={patches()} key={(pt) => pt.id}>
                    {(pt) => (
                      <ActionButton
                        variant={pt().id === patch().id ? "default" : "outline"}
                        size="xs"
                        onPress={() => selectedPatchId.set(pt().id)}
                      >
                        {pt().title}
                      </ActionButton>
                    )}
                  </Each>
                  <View style={{ flex: 1 }} />
                  <If when={lease()}>
                    {(l) => (
                      <ActionButton
                        variant="ghost"
                        size="xs"
                        disabled={busy()}
                        testID="compare-reverify"
                        onPress={() => void reverifyLease(l().id)}
                      >
                        {tr("重新验货", "Re-verify")}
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

      {/* Tab 1: Surgical Hunk Mix */}
      <If when={subTab() === 1}>
        <View style={{ flex: 1, minHeight: 0 }}>
          <Scroll style={{ flex: 1 }} contentStyle={{ padding: 14, gap: 12 }}>
            <Text style={muted(12)}>
              {tr(
                "按 Hunk 精细勾选不同候选的代码块，Legato 会在独立沙盒预验证后再安全合入。",
                "Pick individual hunks across candidates; Legato verifies the combined result in a staging worktree before applying.",
              )}
            </Text>
            <Each of={patches()} key={(pt) => pt.id}>
              {(pt) => {
                const parsed = () => diffCache()[pt().id]?.files ?? [];
                return (
                  <View style={{ gap: 8 }}>
                    <Text style={text(12.5, 600)}>{pt().title}</Text>
                    <Each of={parsed()} key={(f) => f.path}>
                      {(f) => (
                        <View
                          style={{
                            gap: 6,
                            padding: 10,
                            borderRadius: radii.field,
                            borderWidth: 1,
                            borderColor: t().line,
                          }}
                        >
                          <Text style={{ fontFamily: "Menlo", fontSize: 12, color: t().ink }}>
                            {f().path} (+{f().additions}/-{f().deletions})
                          </Text>
                          <Each of={f().hunks} key={(h) => h.hunk_id}>
                            {(h) => {
                              const checked = () =>
                                (selectedHunks()[pt().id] ?? []).includes(h().hunk_id);
                              return (
                                <View style={{ ...row, gap: 8 }}>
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
                                </View>
                              );
                            }}
                          </Each>
                        </View>
                      )}
                    </Each>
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
        <Scroll style={{ flex: 1 }} contentStyle={{ padding: 14, gap: 14 }}>
          <View style={{ gap: 6 }}>
            <Text style={text(13, 600)}>
              {tr("融合主厨（默认已选验货最优候选，1 秒可换）", "Fusion Chef (defaults to best verified candidate)")}
            </Text>
            <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
              <Each of={c.agents()} key={(a) => a}>
                {(aid) => (
                  <ActionButton
                    variant={defaultChefId() === aid() ? "default" : "outline"}
                    size="sm"
                    testID={"fusion-chef-" + aid()}
                    disabled={!!c.unavailable(aid())}
                    onPress={() => chefAgent.set(aid())}
                    style={[actionLayout.row, { ...row, gap: 6 }]}
                  >
                    <AgentMark id={aid()} size={14} />
                    <Text
                      style={text(
                        12,
                        540,
                        defaultChefId() === aid() ? t().contrast : t().ink,
                      )}
                    >
                      {nameOf(aid())}
                    </Text>
                  </ActionButton>
                )}
              </Each>
            </View>
          </View>

          <View style={{ gap: 6 }}>
            <Text style={text(12.5, 560)}>
              {tr("融合指引（可选）", "Fusion Directives (optional)")}
            </Text>
            <Textarea
              testID="fusion-instructions-input"
              accessibilityLabel={tr("融合指引", "Fusion directives")}
              value={fusionNote()}
              onChange={({ value }) => fusionNote.set(value)}
              submitBehavior="newline"
              placeholder={tr(
                "例如：采用 A 的接口设计与 B 的边界异常处理，保持测试全绿…",
                "e.g., Take A's API surface and B's edge-case error handling, keep all tests green…",
              )}
              style={formField(72, true)}
            />
            <Text style={muted(11.5)}>
              {tr(
                "主厨将在独立 Fusion Worktree 中获得全量零截断 Diff，自动验货并在报错时最多自愈 2 轮。",
                "The chef operates in an isolated Fusion Worktree with zero-truncation diffs and up to 2 self-fix rounds on verification errors.",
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
