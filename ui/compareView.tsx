import { Button as ActionButton, Checkbox, Spinner, Textarea } from "nsh-longbridge";
import { View, Text, Scroll, signal, linkedSignal, computed, effect } from "nsh";
import { DiffView } from "nsh/base";
import type {
  CompareJudgeResult,
  Patch,
  PatchGetDiffResult,
  PatchWalkthroughResult,
  QuickReviewResult,
  RunNode,
  VerificationStatus,
  WorktreeLeaseRecord,
} from "./generated/protocol.ts";
import { actionLayout, codeMetrics, diffStyles, radii } from "./design";
import { AgentMark } from "./agentMark";
import { Empty, Icon, muted, row, text, theme as t } from "./common";
import { Segments } from "./controls";
import { formField } from "./formControls";
import { tr } from "./i18n/index.ts";
import { nameOf, type Client } from "./client";
import {
  v2ActiveWorkspaceId,
  v2PatchDiff,
  v2PatchQuickReview,
  v2PatchWalkthrough,
  v2PatchesForRun,
  v2RunCompareJudge,
  v2RunCrossDiscuss,
  v2RunDiscardCompare,
  v2RunFuse,
  v2RunNodesForRun,
  v2RunReverifyCompare,
  v2SpotlightForWorkspace,
  v2ThreadUuidForSession,
  v2WorkspaceForPath,
  v2WorktreeLeasesForRun,
  v2WorktreeLeasesForThread,
  v2WorktreeSpotlightDisable,
  v2WorktreeSpotlightEnable,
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
    const green = leases().find((l) => l.verify_status === "passed")?.node_id;
    return green || nodes()[0]?.id || "";
  });

  const allCleaned = computed(
    () =>
      leases().length > 0 &&
      leases().every(
        (l) => l.status === "cleaned" || l.status === "adopted" || l.status === "discarded",
      ),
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
      c.handleMergeError(e, { patchId: patch?.id, adoptCandidate: true });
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
    <View testID={"compare-matrix-" + p.runId} style={{ gap: 10 }}>
      {/* Unified Four-Shape Turn Header */}
      <View style={{ ...row, gap: 8, alignItems: "center" }}>
        <View style={{ ...row, gap: 3 }}>
          <Each of={nodes().slice(0, 3)} key={(n) => n.id}>
            {(n) => <AgentMark id={n().agent_id || "claude"} size={16} />}
          </Each>
        </View>
        <Text style={text(13, 600)}>{tr("方案对比", "Compare")}</Text>
        <Text style={{ ...muted(12), flex: 1, numberOfLines: 1 }}>
          {tr(`${nodes().length} 份隔离方案`, `${nodes().length} isolated candidates`)}
          {passedCount() > 0
            ? ` · ${tr(`${passedCount()}/${nodes().length} 通过验货`, `${passedCount()}/${nodes().length} verified`)}`
            : ""}
        </Text>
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
              : tr("查看 Diff 与混选", "Diff & Mix")}
          </Text>
          <Icon name="external_link" size={11.5} color={t().primary} />
        </ActionButton>
      </View>

      {/* Single Hairline-Grouped Candidate List (Zero Card-in-Card!) */}
      <View
        style={{
          borderRadius: radii.sheet,
          borderWidth: 1,
          borderColor: isFocusedInPanel() ? t().primary + "55" : t().line,
          backgroundColor: t().raised,
          overflow: "hidden",
        }}
      >
        <Each of={nodes()} key={(n) => n.id}>
          {(node, idx) => {
            const lease = () => leases().find((l) => l.node_id === node().id);
            const patch = () => patches().find((pt) => pt.node_id === node().id);
            const stats = () => patchTotals(patch());
            const vStatus = (): VerificationStatus =>
              lease()?.verify_status ?? patch()?.verification_status ?? "pending";
            const isPicked = () => activeNodeId() === node().id;
            const interrupted = () => node().status === "interrupted";
            const statusColor = () =>
              interrupted() ? t().warning : vStatus() === "passed"
                ? t().success
                : vStatus() === "failed"
                  ? t().danger
                  : t().muted;
            return (
              <ActionButton
                variant="ghost"
                size="md"
                testID={"compare-cand-" + node().node_key}
                onPress={() => selectedNodeId.set(node().id)}
                style={[
                  actionLayout.stack,
                  {
                    paddingHorizontal: 14,
                    paddingVertical: 11,
                    gap: 4,
                    borderRadius: 0,
                    borderTopWidth: idx() > 0 ? 1 : 0,
                    borderColor: t().line,
                    backgroundColor: isPicked() ? t().faint : "transparent",
                    alignItems: "stretch",
                  },
                ]}
              >
                <View style={{ ...row, gap: 8, alignItems: "center" }}>
                  <View
                    style={{
                      width: 14,
                      height: 14,
                      borderRadius: radii.round,
                      borderWidth: isPicked() ? 4 : 1.5,
                      borderColor: isPicked() ? t().primary : t().border,
                      backgroundColor: "transparent",
                    }}
                  />
                  <AgentMark id={node().agent_id || "claude"} size={14} />
                  <Text style={{ ...text(12.5, 600), flex: 1, numberOfLines: 1 }}>
                    {formatCandidateTitle(node().label)}
                  </Text>
                  <View style={{ ...row, gap: 5, alignItems: "center" }}>
                    <If
                      when={!interrupted() && vStatus() === "running"}
                      else={
                        <View
                          style={{
                            width: 6,
                            height: 6,
                            borderRadius: radii.round,
                            backgroundColor: statusColor(),
                          }}
                        />
                      }
                    >
                      <Spinner size="sm" />
                    </If>
                    <Text style={text(11.5, 500, statusColor())}>
                      {interrupted() ? tr("已中断", "Interrupted") : verifyStatusText(vStatus())}
                    </Text>
                  </View>
                  <If when={stats().files > 0}>
                    <View style={{ ...row, gap: 4 }}>
                      <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().muted }}>
                        {stats().files}f
                      </Text>
                      <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().success }}>
                        +{stats().add}
                      </Text>
                      <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().danger }}>
                        −{stats().del}
                      </Text>
                    </View>
                  </If>
                </View>
                <Text
                  style={{
                    ...muted(12),
                    numberOfLines: 2,
                    lineHeight: 18,
                    paddingLeft: 22,
                  }}
                >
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
            {tr("采纳选中", "Adopt")}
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
  const subTab = linkedSignal(() => c.activeCompareSubTab());
  const splitMode = signal(false);
  const selectedPatchId = signal("");
  const diffCache = signal<Record<string, PatchGetDiffResult>>({});
  const selectedHunks = signal<Record<string, string[]>>({});
  const expandedHunks = signal<Record<string, boolean>>({});
  const chefAgent = signal<string>("");
  const fusionNote = signal("");
  const busy = signal(false);
  const statusMsg = signal("");
  const judgeResult = signal<CompareJudgeResult | null>(null);
  const judgeBusy = signal(false);
  const walkthrough = signal<PatchWalkthroughResult | null>(null);
  const walkthroughBusy = signal(false);
  const quickReview = signal<QuickReviewResult | null>(null);
  const reviewBusy = signal(false);
  const spotlightBusy = signal(false);
  const currentWsId = () => v2WorkspaceForPath(c.cwd())?.id ?? v2ActiveWorkspaceId() ?? "";
  const activeSpotlight = computed(() => {
    c.flowRevision();
    return v2SpotlightForWorkspace(currentWsId());
  });

  async function runJudge() {
    if (judgeBusy()) return;
    judgeBusy.set(true);
    try {
      const res = await v2RunCompareJudge(p.runId);
      judgeResult.set(res);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      judgeBusy.set(false);
    }
  }

  async function runWalkthrough(patchId: string) {
    if (walkthroughBusy()) return;
    walkthroughBusy.set(true);
    try {
      const res = await v2PatchWalkthrough({ patch_id: patchId });
      walkthrough.set(res);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      walkthroughBusy.set(false);
    }
  }

  async function runQuickReview(patchId: string) {
    if (reviewBusy()) return;
    reviewBusy.set(true);
    try {
      const res = await v2PatchQuickReview({ patch_id: patchId });
      quickReview.set(res);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      reviewBusy.set(false);
    }
  }

  async function toggleSpotlight(lease: WorktreeLeaseRecord) {
    const wsId = currentWsId();
    if (!wsId || spotlightBusy()) return;
    spotlightBusy.set(true);
    try {
      const cur = activeSpotlight();
      if (cur?.active && cur.lease_id === lease.id) {
        await v2WorktreeSpotlightDisable(wsId);
        statusMsg.set(tr("已恢复主工作区原状", "Restored main workspace"));
      } else {
        const st = await v2WorktreeSpotlightEnable({ workspace_id: wsId, lease_id: lease.id });
        statusMsg.set(
          tr(
            `已镜像试跑 ${st.mirrored_files} 个文件到主仓（可随时一键恢复）`,
            `Spotlight active (${st.mirrored_files} files mirrored; 1-click restore anytime)`,
          ),
        );
      }
      c.flowRevision.update((n) => n + 1);
      void c.loadRepoBrief();
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      spotlightBusy.set(false);
    }
  }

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
      c.handleMergeError(e, {});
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
      c.handleMergeError(e, {});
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
            testID="compare-judge-btn"
            disabled={judgeBusy()}
            onPress={() => void runJudge()}
            style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6 }]}
          >
            <Icon name="sparkles" size={11.5} color={t().primary} />
            <Text style={text(11.5, 520, t().primary)}>
              {judgeBusy() ? tr("评判中…", "Judging…") : tr("AI 评委", "Judge")}
            </Text>
          </ActionButton>
          <ActionButton
            variant="ghost"
            size="xs"
            testID="compare-focus-mode-btn"
            onPress={() => c.maximized.update((v) => !v)}
            style={[actionLayout.row, { paddingHorizontal: 6 }]}
          >
            <Text style={muted(11.5, 500)}>
              {c.maximized() ? tr("还原宽度", "Normal") : tr("专注放大", "Focus")}
            </Text>
          </ActionButton>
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

      <If when={judgeResult()}>
        {(jr) => (
          <View
            testID="compare-judge-card"
            style={{
              gap: 6,
              paddingHorizontal: 14,
              paddingVertical: 10,
              borderBottomWidth: 1,
              borderColor: t().line,
              backgroundColor: t().fill,
            }}
          >
            <View style={{ ...row, gap: 6, alignItems: "center" }}>
              <Icon name="shield_check" size={13} color={t().primary} />
              <Text style={{ ...text(12, 600), flex: 1 }}>
                {tr("独立只读评委置信卡", "Independent Read-Only Judge")}
              </Text>
              <ActionButton variant="ghost" size="xs" onPress={() => judgeResult.set(null)} style={[actionLayout.row, { paddingHorizontal: 4, height: 20 }]}>
                <Text style={muted(11)}>{tr("收起", "Hide")}</Text>
              </ActionButton>
            </View>
            <Text style={{ ...text(12, 460, t().copy), lineHeight: 18 }}>{jr().rationale}</Text>
            <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
              <Each of={jr().candidates} key={(cd) => cd.node_id}>
                {(cd) => (
                  <View
                    style={{
                      paddingHorizontal: 8,
                      paddingVertical: 4,
                      borderRadius: radii.inner,
                      borderWidth: 1,
                      borderColor: cd().node_id === jr().recommended_node_id ? t().primary : t().line,
                      backgroundColor: t().raised,
                      gap: 2,
                    }}
                  >
                    <Text style={text(11.5, 600, cd().node_id === jr().recommended_node_id ? t().primary : t().ink)}>
                      {`${cd().agent_id} · ${cd().confidence_score}/100`}
                    </Text>
                    <If when={cd().risks[0]}>
                      <Text style={{ ...muted(10.5), numberOfLines: 1 }}>{cd().risks[0]}</Text>
                    </If>
                  </View>
                )}
              </Each>
            </View>
          </View>
        )}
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
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID={"compare-walkthrough-" + patch().id}
                    disabled={walkthroughBusy()}
                    onPress={() => void runWalkthrough(patch().id)}
                    style={[actionLayout.row, { paddingHorizontal: 5 }]}
                  >
                    <Text style={muted(11.5, 500)}>
                      {walkthroughBusy() ? tr("导览中…", "Loading…") : tr("导览", "Walkthrough")}
                    </Text>
                  </ActionButton>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID={"compare-quick-review-" + patch().id}
                    disabled={reviewBusy()}
                    onPress={() => void runQuickReview(patch().id)}
                    style={[actionLayout.row, { paddingHorizontal: 5 }]}
                  >
                    <Text style={muted(11.5, 500)}>
                      {reviewBusy() ? tr("快审中…", "Reviewing…") : tr("一键快审", "Quick Review")}
                    </Text>
                  </ActionButton>
                  <If when={patch().files_changed[0]?.path}>
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      testID={"compare-open-editor-" + patch().id}
                      onPress={() => {
                        const root = c.cwd();
                        if (root && patch().files_changed[0]?.path) {
                          c.locate(root, patch().files_changed[0]!.path, 1);
                        }
                      }}
                      style={[actionLayout.row, { paddingHorizontal: 5 }]}
                    >
                      <Text style={muted(11.5, 500)}>{tr("编辑", "Edit")}</Text>
                    </ActionButton>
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
                    {(l) => {
                      const isSpotlit = () =>
                        Boolean(activeSpotlight()?.active && activeSpotlight()?.lease_id === l().id);
                      return (
                        <View style={{ ...row, gap: 4 }}>
                          <ActionButton
                            variant="ghost"
                            size="xs"
                            disabled={spotlightBusy()}
                            testID={"compare-spotlight-" + l().id}
                            onPress={() => void toggleSpotlight(l())}
                            style={[actionLayout.row, { paddingHorizontal: 6 }]}
                          >
                            <Text style={text(11.5, 540, isSpotlit() ? t().warning : t().primary)}>
                              {isSpotlit() ? tr("结束试跑", "Exit Spotlight") : tr("镜像试跑", "Spotlight")}
                            </Text>
                          </ActionButton>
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
                        </View>
                      );
                    }}
                  </If>
                </View>
                <If when={walkthrough()}>
                  {(wt) => (
                    <View
                      testID="compare-walkthrough-drawer"
                      style={{
                        gap: 6,
                        paddingHorizontal: 14,
                        paddingVertical: 9,
                        borderBottomWidth: 1,
                        borderColor: t().line,
                        backgroundColor: t().fill,
                      }}
                    >
                      <View style={{ ...row, gap: 6, alignItems: "center" }}>
                        <Text style={{ ...text(12, 600), flex: 1 }}>
                          {tr("变更导览与收尾清单", "Changes Walkthrough & Finish Checklist")}
                        </Text>
                        <ActionButton variant="ghost" size="xs" onPress={() => walkthrough.set(null)} style={[actionLayout.row, { paddingHorizontal: 4, height: 20 }]}>
                          <Text style={muted(11)}>{tr("收起", "Hide")}</Text>
                        </ActionButton>
                      </View>
                      <Text style={{ ...muted(11.5), lineHeight: 17 }}>{wt().summary}</Text>
                      <Each of={wt().stops.slice(0, 5)} key={(s) => s.file_path + ":" + s.index}>
                        {(stop, si) => (
                          <ActionButton
                            variant="ghost"
                            size="xs"
                            onPress={() => {
                              const root = c.cwd();
                              if (root) c.locate(root, stop().file_path, 1);
                            }}
                            style={[actionLayout.row, { ...row, gap: 6, paddingHorizontal: 6, paddingVertical: 3 }]}
                          >
                            <Text style={text(11, 600, t().primary)}>{`${si() + 1}.`}</Text>
                            <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().ink }}>{stop().file_path}</Text>
                            <Text style={{ ...muted(11), flex: 1, numberOfLines: 1 }}>{stop().title}</Text>
                          </ActionButton>
                        )}
                      </Each>
                      <If when={wt().finish_items.length > 0}>
                        <View style={{ gap: 3, paddingTop: 4, borderTopWidth: 1, borderColor: t().line }}>
                          <Each of={wt().finish_items} key={(fi) => fi.id}>
                            {(fi) => (
                              <View style={{ ...row, gap: 6, alignItems: "center" }}>
                                <Icon name={fi().done ? "check" : "circle_alert"} size={11.5} color={fi().done ? t().success : t().warning} />
                                <Text style={{ ...muted(11.5), flex: 1 }}>{fi().label}</Text>
                              </View>
                            )}
                          </Each>
                        </View>
                      </If>
                    </View>
                  )}
                </If>
                <If when={quickReview()}>
                  {(qr) => (
                    <View
                      testID="compare-quick-review-drawer"
                      style={{
                        gap: 5,
                        paddingHorizontal: 14,
                        paddingVertical: 9,
                        borderBottomWidth: 1,
                        borderColor: t().line,
                        backgroundColor: t().fill,
                      }}
                    >
                      <View style={{ ...row, gap: 6, alignItems: "center" }}>
                        <Text style={{ ...text(12, 600), flex: 1 }}>
                          {tr(`一键快审 (${qr().issues.length} 项发现)`, `Quick Review (${qr().issues.length} finding(s))`)}
                        </Text>
                        <ActionButton variant="ghost" size="xs" onPress={() => quickReview.set(null)} style={[actionLayout.row, { paddingHorizontal: 4, height: 20 }]}>
                          <Text style={muted(11)}>{tr("收起", "Hide")}</Text>
                        </ActionButton>
                      </View>
                      <Text style={{ ...muted(11.5), lineHeight: 17 }}>{qr().summary}</Text>
                      <Each of={qr().issues.slice(0, 6)} key={(iss, i) => iss.id || iss.file_path + ":" + (iss.line ?? i)}>
                        {(iss) => (
                          <View style={{ ...row, gap: 6, alignItems: "flex-start" }}>
                            <Text style={text(11, 600, iss().severity === "high" ? t().danger : iss().severity === "medium" ? t().warning : t().muted)}>
                              {iss().severity.toUpperCase()}
                            </Text>
                            <Text style={{ ...text(11.5, 450, t().copy), flex: 1, lineHeight: 17 }}>
                              {`${iss().file_path}${iss().line ? `:${iss().line}` : ""} — ${iss().title}${iss().detail ? ` · ${iss().detail}` : ""}`}
                            </Text>
                          </View>
                        )}
                      </Each>
                    </View>
                  )}
                </If>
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
