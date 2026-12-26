import { Button as ActionButton } from "nsh-longbridge";
import {
  Animated,
  Canvas,
  Scroll,
  Text,
  View,
  cleanup,
  computed,
  createAnimatedValue,
  effect,
  keymap,
  reduceMotion,
  signal,
} from "nsh";
import { AgentMark } from "./agentMark";
import { nameOf, type Client } from "./client";
import {
  Icon,
  IconButton,
  center,
  dark,
  mono,
  muted,
  row,
  tabular,
  text,
  theme as t,
} from "./common";
import { actionLayout, radii } from "./design";
import type {
  AttentionItem,
  Patch,
  Run,
  RunActivityEvent,
  RunNode,
  WorktreeLeaseRecord,
} from "./generated/protocol.ts";
import { locale, tr } from "./i18n/index.ts";
import {
  PARALLEL_FLOAT_DEFAULTS,
  classifyToolCall,
  deriveNodeProgress,
  deriveNodeState,
  deriveNodeSummary,
  formatElapsed,
  patchDiffTotals,
  resolveActiveCompareRun,
  visibleToolActivities,
  worktreeBranchLabel,
  type ParallelNodeState,
} from "./parallelFloatLogic";
import {
  v2NodeEffort,
  v2NodeStreamOutput,
  v2PatchesForRun,
  v2RunActivitiesForRun,
  v2RunNodesForRun,
  v2RunsForThread,
  v2ThreadUuidForSession,
  v2WorktreeLeasesForRun,
} from "./v2Bridge";
import { levelName, shortModel } from "./workbench";

function alphaHex(hex: string, suffix: string): string {
  return hex.slice(0, 7) + suffix;
}

function activeCompareForClient(c: Client): Run | undefined {
  c.flowRevision();
  if (c.page() !== "chat" || !c.sid()) return undefined;
  const tid = v2ThreadUuidForSession(c.sid());
  if (!tid) return undefined;
  return resolveActiveCompareRun(v2RunsForThread(tid), c.activeCompareRunId());
}

function statusPalette(state: ParallelNodeState) {
  const palette = t();
  if (state === "waiting") {
    return {
      color: palette.warning,
      subtle: palette.warningSubtle,
      border: palette.warningBorder,
      label: tr("待确认", "Waiting"),
      timePrefix: tr("等待 ", "Wait "),
    };
  }
  if (state === "done") {
    return {
      color: palette.success,
      subtle: palette.successSubtle,
      border: alphaHex(palette.success, "44"),
      label: tr("已完成", "Done"),
      timePrefix: tr("用时 ", "Used "),
    };
  }
  if (state === "error") {
    return {
      color: palette.danger,
      subtle: palette.dangerSubtle,
      border: palette.dangerBorder,
      label: tr("有报错", "Error"),
      timePrefix: tr("中断 ", "Stop "),
    };
  }
  return {
    color: palette.primary,
    subtle: palette.primarySubtle,
    border: palette.primaryBorder,
    label: tr("进行中", "Running"),
    timePrefix: "",
  };
}

/**
 * Lightweight 3-dot breathing indicator replacing heavy Spinners for running parallel agents.
 */
export function PulseDots(p: { color?: string; size?: number }) {
  const phase = createAnimatedValue(0);
  effect(() => {
    if (reduceMotion()) return;
    const loop = Animated.loop(
      Animated.timing(phase, {
        toValue: 1,
        duration: 1150,
        easing: "linear",
        frameRate: 24,
      }),
    );
    void loop.start();
    return () => loop.stop();
  });
  const r = () => (p.size ?? 3.2) / 2;
  const gap = () => (p.size ?? 3.2) + 2.4;
  const width = () => Math.ceil(gap() * 2 + (p.size ?? 3.2) + 2);
  const height = () => Math.ceil((p.size ?? 3.2) + 4);
  const steps = [0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1];
  return (
    <Canvas
      style={{ width: width(), height: height(), flexShrink: 0 }}
      draw={(g, { height: ch }) => {
        const col = p.color ?? t().primary;
        const cy = ch / 2;
        const rad = r();
        const stepX = gap();
        g.fillStyle = col;
        for (let i = 0; i < 3; i++) {
          const offset = i / 3;
          const alpha = reduceMotion()
            ? 0.65
            : phase.interpolate({
                inputRange: steps,
                outputRange: steps.map((u) => {
                  const wave = 0.5 + 0.5 * Math.sin((u - offset) * Math.PI * 2);
                  return 0.28 + wave * 0.72;
                }),
              });
          g.globalAlpha = alpha;
          g.beginPath();
          g.arc(rad + 1 + i * stepX, cy, rad, 0, Math.PI * 2);
          g.fill();
        }
        g.globalAlpha = 1;
      }}
    />
  );
}

/**
 * Pixel-centered circular progress ring drawn natively on Canvas for the collapsed Apple mini rail.
 */
function RingArc(p: { progress: number; color: string; trackColor: string; active?: boolean }) {
  return (
    <Canvas
      style={{
        position: "absolute",
        left: 0,
        top: 0,
        width: 34,
        height: 34,
        pointerEvents: "none",
      }}
      draw={(g, { width, height }) => {
        if (width <= 0 || height <= 0) return;
        const cx = width / 2;
        const cy = height / 2;
        const r = 15.2;
        const start = -Math.PI / 2;
        const sweep = Math.PI * 2 * Math.max(0.08, Math.min(1, p.progress));

        g.lineWidth = p.active ? 2.2 : 1.9;
        g.lineCap = "round";

        g.strokeStyle = p.trackColor;
        g.beginPath();
        g.arc(cx, cy, r, 0, Math.PI * 2);
        g.stroke();

        g.strokeStyle = p.color;
        g.beginPath();
        g.arc(cx, cy, r, start, start + sweep);
        g.stroke();
      }}
    />
  );
}

/**
 * Non-interactive titlebar semantic tag placed next to the session title to identify
 * how many parallel agents are running in this thread (pure indicator, not a button).
 */
export function ParallelHeaderTrigger(p: { c: Client }) {
  const { c } = p;
  const run = computed(() => activeCompareForClient(c));
  const nodes = computed<RunNode[]>(() => {
    c.flowRevision();
    const r = run();
    return r ? v2RunNodesForRun(r.id) : [];
  });
  const statusSummary = computed(() => {
    const list = nodes();
    const total = list.length;
    if (!total) {
      return {
        kind: "done" as ParallelNodeState,
        label: "",
        suffix: "",
        tooltipText: "",
      };
    }
    const r = run();
    const pendingAtt = c
      .threadAttention()
      .filter((a) => a.run_id === r?.id && a.status === "pending");
    let running = 0;
    let waiting = 0;
    let errored = 0;
    let done = 0;
    for (const n of list) {
      const hasWait = pendingAtt.some((a) => a.node_id === n.id);
      const st = deriveNodeState(n, hasWait);
      if (st === "running") running++;
      else if (st === "waiting") waiting++;
      else if (st === "error") errored++;
      else done++;
    }
    const baseLabel = tr(`${total} 路并行`, `${total} parallel`);
    if (waiting > 0) {
      return {
        kind: "waiting" as ParallelNodeState,
        label: baseLabel,
        suffix: tr("待确认", "waiting"),
        tooltipText: tr(
          `${total} 路并行 · ${waiting} 待确认 · ⌘\\ 展开或收起右侧看板`,
          `${total} parallel · ${waiting} awaiting confirmation · ⌘\\ toggle dock`,
        ),
      };
    }
    if (running > 0) {
      return {
        kind: "running" as ParallelNodeState,
        label: baseLabel,
        suffix: "",
        tooltipText: tr(
          `${total} 路并行 · ${running} 运行中，${done} 已完成 · ⌘\\ 展开或收起右侧看板`,
          `${total} parallel · ${running} running, ${done} done · ⌘\\ toggle dock`,
        ),
      };
    }
    if (errored > 0) {
      return {
        kind: "error" as ParallelNodeState,
        label: baseLabel,
        suffix: tr(`${errored} 报错`, `${errored} failed`),
        tooltipText: tr(
          `${total} 路并行 · ${errored} 报错，${done} 已完成 · ⌘\\ 展开或收起右侧看板`,
          `${total} parallel · ${errored} failed, ${done} done · ⌘\\ toggle dock`,
        ),
      };
    }
    return {
      kind: "done" as ParallelNodeState,
      label: baseLabel,
      suffix: "",
      tooltipText: tr(
        `${total} 路并行已全部完成 · ⌘\\ 展开或收起右侧看板`,
        `All ${total} parallel runs completed · ⌘\\ toggle dock`,
      ),
    };
  });

  const tagTone = computed(() => {
    const k = statusSummary().kind;
    if (k === "waiting") {
      return {
        bg: t().warningSubtle,
        border: t().warningBorder,
        fg: t().warning,
      };
    }
    if (k === "error") {
      return {
        bg: t().dangerSubtle,
        border: t().dangerBorder,
        fg: t().danger,
      };
    }
    if (k === "running") {
      return {
        bg: t().primarySubtle,
        border: t().primaryBorder,
        fg: t().primary,
      };
    }
    return {
      bg: t().fill,
      border: t().line,
      fg: t().muted,
    };
  });

  return (
    <If when={run() && nodes().length > 1}>
      <View
        testID="parallel-float-trigger"
        tooltip={statusSummary().tooltipText}
        style={{
          ...row,
          height: 22,
          paddingLeft: 3.5,
          paddingRight: 7.5,
          gap: 5,
          borderRadius: radii.round,
          borderWidth: 1,
          borderColor: tagTone().border,
          backgroundColor: tagTone().bg,
          flexShrink: 0,
          cursor: "default",
        }}
      >
        <View style={{ ...row, alignItems: "center" }}>
          <Each of={nodes().slice(0, 4)} key={(n) => n.id}>
            {(node, idx) => (
              <View
                style={{
                  ...center,
                  width: 15,
                  height: 15,
                  borderRadius: radii.round,
                  backgroundColor: t().paper,
                  borderWidth: 1,
                  borderColor: t().line,
                  marginLeft: idx() > 0 ? -3.5 : 0,
                }}
              >
                <AgentMark id={node().agent_id || "claude"} size={9.5} />
              </View>
            )}
          </Each>
        </View>
        <Text style={text(11, 540, tagTone().fg)}>{statusSummary().label}</Text>
        <If when={statusSummary().kind === "running"}>
          <PulseDots color={t().primary} size={2.4} />
        </If>
        <If when={Boolean(statusSummary().suffix)}>
          <Text style={text(10.5, 520, tagTone().fg)}>
            · {statusSummary().suffix}
          </Text>
        </If>
      </View>
    </If>
  );
}

type NodeCardData = {
  index: number;
  node: RunNode;
  harnessId: string;
  harnessName: string;
  modelLabel: string;
  effortLabel: string;
  state: ParallelNodeState;
  progress: number;
  summary: ReturnType<typeof deriveNodeSummary>;
  activities: RunActivityEvent[];
  diff: { files: number; add: number; del: number };
  branch: string;
  elapsed: string;
  pendingAttention?: AttentionItem;
};

/**
 * Right-side Compact Floating Parallel Switch Bar + Vertically-Centered Apple Mini Ring Rail.
 * Whole card is hoverable/clickable (zero dead padding), tool_call stream is light & display-only,
 * and running state uses subtle 3-dot pulse that stops cleanly upon completion.
 */
export function ParallelFloatSwitch(p: { c: Client; stageHeight?: number }) {
  const { c } = p;
  const nowTick = signal(Date.now());
  const hoveredId = signal<string>("");
  const popoverHovered = signal(false);
  let hideTimer = 0;

  const run = computed(() => activeCompareForClient(c));
  const nodes = computed<RunNode[]>(() => {
    c.flowRevision();
    const r = run();
    return r ? v2RunNodesForRun(r.id) : [];
  });
  const leases = computed<WorktreeLeaseRecord[]>(() => {
    c.flowRevision();
    const r = run();
    return r ? v2WorktreeLeasesForRun(r.id) : [];
  });
  const patches = computed<Patch[]>(() => {
    c.flowRevision();
    const r = run();
    return r ? v2PatchesForRun(r.id) : [];
  });
  const runActivities = computed<RunActivityEvent[]>(() => {
    c.flowRevision();
    const r = run();
    return r ? v2RunActivitiesForRun(r.id) : [];
  });

  const activeNodeId = computed(() => {
    const r = run();
    const list = nodes();
    if (!r || !list.length) return "";
    const picked = c.focusedCompareNodes()[r.id];
    if (picked && list.some((n) => n.id === picked)) return picked;
    const green = leases().find((l) => l.verify_status === "passed")?.node_id;
    return green || list[0]!.id;
  });

  const cards = computed<NodeCardData[]>(() => {
    const r = run();
    const list = nodes();
    if (!r || !list.length) return [];
    const en = locale() === "en-US";
    const now = nowTick();
    const pendingAtt = c
      .threadAttention()
      .filter(
        (a) =>
          a.run_id === r.id &&
          (a.status === "pending" || a.status === "needs_redo"),
      );
    return list.map((node, index) => {
      const harnessId = node.agent_id || "claude";
      const lease = leases().find((l) => l.node_id === node.id);
      const patch = patches().find((pt) => pt.node_id === node.id);
      const acts = visibleToolActivities(
        runActivities().filter((ev) => ev.node_id === node.id),
      );
      const att = pendingAtt.find((a) => a.node_id === node.id);
      const state = deriveNodeState(node, Boolean(att));
      const streamText = v2NodeStreamOutput(node.id);
      const rawEffort = v2NodeEffort(r.id, node.id, index);
      const effortLabel = rawEffort ? levelName(rawEffort) : "";
      const modelLabel = node.model ? shortModel(node.model) : "";
      const summary = deriveNodeSummary(
        node,
        streamText,
        acts,
        lease,
        patch,
        att?.summary?.headline || att?.summary?.summary || att?.title,
        en,
        r.error_detail,
      );
      return {
        index,
        node,
        harnessId,
        harnessName: nameOf(harnessId),
        modelLabel,
        effortLabel,
        state,
        progress: deriveNodeProgress(node, acts, lease),
        summary,
        activities: acts,
        diff: patchDiffTotals(patch),
        branch: worktreeBranchLabel(lease?.worktree_path || node.worktree_path, node.node_key),
        elapsed: formatElapsed(node.started_at ?? r.started_at ?? r.created_at, node.finished_at, now),
        pendingAttention: att,
      };
    });
  });

  const hasLiveNode = computed(() =>
    cards().some((card) => card.state === "running" || card.state === "waiting"),
  );

  // Tick elapsed timers only while a parallel node is active.
  effect(() => {
    if (!hasLiveNode()) return;
    const timer = setInterval(() => nowTick.set(Date.now()), 1000);
    return () => clearInterval(timer);
  });

  cleanup(() => clearTimeout(hideTimer));

  // Keep keyboard shortcuts (⌘\ toggle, ⌘1..6 switch) silently available without footer clutter.
  effect(() => {
    const r = run();
    const list = nodes();
    if (!r || list.length <= 1) return;
    const disposers: (() => void)[] = [];
    try {
      disposers.push(
        keymap.bind(
          "cmd+\\",
          () => c.parallelFloatOpen.update((v) => !v),
          { when: "always", overFocused: true },
        ),
      );
      for (let i = 0; i < Math.min(6, list.length); i++) {
        const targetNode = list[i]!;
        disposers.push(
          keymap.bind(
            `cmd+${i + 1}`,
            () => c.selectCompareNode(r.id, targetNode.id),
            { when: "always", overFocused: true },
          ),
        );
      }
    } catch {
      // Ignore duplicate shortcut registration in test harnesses.
    }
    return () => {
      for (const dispose of disposers) dispose();
    };
  });

  const counts = computed(() => {
    let running = 0;
    let waiting = 0;
    let done = 0;
    let error = 0;
    for (const card of cards()) {
      if (card.state === "running") running++;
      else if (card.state === "waiting") waiting++;
      else if (card.state === "done") done++;
      else error++;
    }
    return { running, waiting, done, error };
  });

  const isExpanded = computed(
    () => c.parallelFloatOpen() && !c.visiblePanel() && c.chatWidth() >= 680,
  );

  const dockWidth = computed(() => {
    const base =
      c.chatWidth() >= 1320
        ? PARALLEL_FLOAT_DEFAULTS.wideWidth
        : PARALLEL_FLOAT_DEFAULTS.width;
    return Math.min(base, Math.max(276, c.chatWidth() - 40));
  });

  const dockMaxHeight = computed(() => {
    const sh = p.stageHeight ?? 0;
    if (sh > 260) {
      return Math.max(240, sh - PARALLEL_FLOAT_DEFAULTS.composerClearance);
    }
    return 540;
  });

  const hoveredCard = computed(() => {
    const hid = hoveredId();
    if (!hid) return undefined;
    return cards().find((card) => card.node.id === hid);
  });

  function enterRing(card: NodeCardData) {
    clearTimeout(hideTimer);
    hoveredId.set(card.node.id);
  }

  function leaveRingOrPopover() {
    clearTimeout(hideTimer);
    hideTimer = setTimeout(() => {
      if (!popoverHovered()) hoveredId.set("");
    }, 150);
  }

  const glassSurface = () =>
    alphaHex(dark() ? t().side : t().raised, PARALLEL_FLOAT_DEFAULTS.alphaHex);
  const cardSurface = (active: boolean) =>
    active
      ? t().raised
      : alphaHex(t().fill, dark() ? "84" : "96");
  const cardHoverSurface = (active: boolean) =>
    active ? t().raised : alphaHex(t().raised, dark() ? "cc" : "e8");
  const toolStripBg = () =>
    alphaHex(t().fill, dark() ? "54" : "6e");
  const guideColor = () => alphaHex(t().line, dark() ? "b0" : "c8");
  const toolMutedColor = () => alphaHex(t().muted, dark() ? "c8" : "d0");

  return (
    <If when={run() && cards().length > 1}>
      <View
        testID="parallel-float-root"
        style={{
          position: "absolute",
          top: 0,
          right: 0,
          bottom: 0,
          left: 0,
          pointerEvents: "box-none",
        }}
      >
        {/* EXPANDED RIGHT-SIDE COMPACT FLOATING SWITCH BAR — VERTICALLY CENTERED ABOVE COMPOSER */}
        <If when={isExpanded()}>
          <View
            style={{
              position: "absolute",
              top: 6,
              bottom: 96,
              right: 14,
              justifyContent: "center",
              alignItems: "flex-end",
              pointerEvents: "box-none",
            }}
          >
            <View
              testID="parallel-float-dock"
              style={{
                width: dockWidth(),
                maxHeight: dockMaxHeight(),
                borderRadius: PARALLEL_FLOAT_DEFAULTS.radius + 4,
                backgroundColor: glassSurface(),
                borderWidth: 1,
                borderColor: t().line,
                boxShadow: t().floatShadow,
                overflow: "hidden",
                flexDirection: "column",
              }}
            >
            {/* Minimal Useful Header */}
            <View
              style={{
                ...row,
                justifyContent: "space-between",
                paddingLeft: 12,
                paddingRight: 8,
                paddingTop: 8,
                paddingBottom: 7,
                borderBottomWidth: 1,
                borderColor: t().line,
                gap: 6,
              }}
            >
              <View style={{ ...row, gap: 6, flex: 1, minWidth: 0 }}>
                <Text style={text(10.8, 600, t().ink)}>
                  {tr("并行", "Parallel")}
                </Text>
                <View style={{ ...row, gap: 6 }}>
                  <If when={counts().running > 0}>
                    <View style={{ ...row, gap: 3.5 }}>
                      <PulseDots color={t().primary} size={2.6} />
                      <Text style={{ ...muted(9.5), ...tabular }}>
                        {counts().running}
                      </Text>
                    </View>
                  </If>
                  <If when={counts().waiting > 0}>
                    <View style={{ ...row, gap: 3 }}>
                      <View style={{ width: 5, height: 5, borderRadius: radii.round, backgroundColor: t().warning }} />
                      <Text style={{ ...muted(9.5), ...tabular }}>
                        {tr(`${counts().waiting} 待确认`, `${counts().waiting} wait`)}
                      </Text>
                    </View>
                  </If>
                  <If when={counts().done > 0}>
                    <View style={{ ...row, gap: 3 }}>
                      <View style={{ width: 5, height: 5, borderRadius: radii.round, backgroundColor: t().success }} />
                      <Text style={{ ...muted(9.5), ...tabular }}>
                        {tr(`${counts().done} 完成`, `${counts().done} done`)}
                      </Text>
                    </View>
                  </If>
                  <If when={counts().error > 0}>
                    <View style={{ ...row, gap: 3 }}>
                      <View style={{ width: 5, height: 5, borderRadius: radii.round, backgroundColor: t().danger }} />
                      <Text style={{ ...muted(9.5), ...tabular }}>
                        {tr(`${counts().error} 报错`, `${counts().error} err`)}
                      </Text>
                    </View>
                  </If>
                </View>
              </View>
              <IconButton
                id="parallel-float-minimize"
                icon="chevron_right"
                size={14}
                label={tr("收起为圆环", "Collapse to rail")}
                shortcut="⌘\\"
                action={() => c.parallelFloatOpen.set(false)}
              />
            </View>

            {/* Session Card Stack — ENTIRE CARD is hoverable & clickable */}
            <Scroll
              testID="parallel-float-cards"
              style={{ flexShrink: 1, minHeight: 0 }}
              contentStyle={{
                paddingHorizontal: 8,
                paddingVertical: 8,
                gap: PARALLEL_FLOAT_DEFAULTS.gap,
              }}
            >
              <Each of={cards()} key={(card) => card.node.id}>
                {(card) => {
                  const isActive = () => activeNodeId() === card().node.id;
                  const st = () => statusPalette(card().state);
                  const terminal = () =>
                    card().state === "done" || card().state === "error";
                  const borderCol = () =>
                    isActive()
                      ? alphaHex(t().primary, dark() ? "48" : "32")
                      : card().state === "waiting"
                        ? t().warningBorder
                        : card().state === "error"
                          ? t().dangerBorder
                          : alphaHex(t().line, "cc");
                  const rId = () => run()?.id || "";
                  return (
                    <ActionButton
                      variant="ghost"
                      size="md"
                      testID={"parallel-card-" + card().node.node_key}
                      accessibilityLabel={`${card().harnessName} ${card().modelLabel} ${card().summary.doingTitle}`}
                      onPress={() => c.selectCompareNode(rId(), card().node.id)}
                      style={[
                        actionLayout.stack,
                        {
                          position: "relative",
                          borderRadius: PARALLEL_FLOAT_DEFAULTS.radius,
                          backgroundColor: cardSurface(isActive()),
                          borderWidth: 1,
                          borderColor: borderCol(),
                          paddingLeft: 10,
                          paddingRight: 10,
                          paddingTop: 8,
                          paddingBottom: 7,
                          gap: 5,
                          alignItems: "stretch",
                          overflow: "hidden",
                          scale: 1,
                          transitionProperty: "backgroundColor",
                          transitionDuration: 85,
                        },
                      ]}
                      hoverStyle={{
                        backgroundColor: cardHoverSurface(isActive()),
                        borderColor: isActive()
                          ? alphaHex(t().primary, dark() ? "55" : "40")
                          : t().border,
                        scale: 1,
                      }}
                      // Override Longbridge's default 0.97 press scale: large cards must switch crisply without squashing.
                      activeStyle={{
                        scale: 1,
                        backgroundColor: isActive() ? t().raised : t().hover,
                      }}
                      focusStyle={{
                        outlineWidth: 0,
                      }}
                      focusVisibleStyle={{
                        outlineWidth: 0,
                      }}
                    >
                      {/* Tier 1: Fixed 19px height so toggling "查看中" never shifts Title/Doing below */}
                      <View style={{ ...row, height: 19, gap: 5.5, minWidth: 0 }}>
                        <AgentMark id={card().harnessId} size={14} />
                        <View style={{ ...row, gap: 4.5, flex: 1, minWidth: 0 }}>
                          <Text style={{ ...text(10.4, 600, t().ink), flexShrink: 0 }}>
                            {card().harnessName}
                          </Text>
                          <If when={!!card().modelLabel}>
                            <Text
                              style={{
                                ...mono(9.2, 400, t().muted),
                                flexShrink: 1,
                                numberOfLines: 1,
                              }}
                            >
                              {card().modelLabel}
                            </Text>
                          </If>
                          <If when={!!card().effortLabel}>
                            <View
                              style={{
                                paddingHorizontal: 4.5,
                                paddingVertical: 0.5,
                                borderRadius: 4,
                                backgroundColor: t().fill,
                              }}
                            >
                              <Text style={text(8.8, 540, t().muted)}>
                                {card().effortLabel}
                              </Text>
                            </View>
                          </If>
                        </View>
                        <View
                          style={{
                            paddingHorizontal: 5.5,
                            paddingVertical: 1,
                            borderRadius: radii.round,
                            backgroundColor: t().primarySubtle,
                            opacity: isActive() ? 1 : 0,
                            pointerEvents: "none",
                          }}
                        >
                          <Text style={text(8.8, 580, t().primary)}>
                            {tr("查看中", "Viewing")}
                          </Text>
                        </View>
                      </View>

                      {/* Tier 2: Doing Title + Unclipped Gray Description */}
                      <View style={{ gap: 2.5, minWidth: 0 }}>
                        <View style={{ ...row, gap: 5, alignItems: "flex-start" }}>
                          <View style={{ marginTop: 2 }}>
                            <Icon
                              name={card().state === "error" ? "circle_alert" : "sparkles"}
                              size={11}
                              color={card().state === "error" ? t().danger : t().primary}
                            />
                          </View>
                          <Text
                            style={{
                              ...text(10.4, 580, t().ink),
                              flex: 1,
                              lineHeight: 14.5,
                              numberOfLines: 2,
                            }}
                          >
                            {card().summary.doingTitle}
                          </Text>
                        </View>
                        <View style={{ ...row, gap: 4.5, alignItems: "flex-start", paddingLeft: 1 }}>
                          <View style={{ marginTop: 2, opacity: 0.6 }}>
                            <Icon name="corner_down_right" size={9.5} color={t().muted} />
                          </View>
                          <Text
                            style={{
                              ...muted(9.5),
                              flex: 1,
                              lineHeight: 13.5,
                              numberOfLines: 3,
                            }}
                          >
                            {card().summary.doingDetail}
                          </Text>
                        </View>
                      </View>

                      {/* Tier 3: Ultra-Light Display-Only Tool Call Preview (no border box, no dead arrows, no heavy header) */}
                      <If when={card().activities.length > 0}>
                        <View
                          style={{
                            borderRadius: 7,
                            backgroundColor: toolStripBg(),
                            paddingLeft: 8,
                            paddingRight: 6,
                            paddingVertical: 4,
                          }}
                        >
                          <Scroll style={{ maxHeight: 84 }}>
                            <View style={{ ...row, alignItems: "stretch", gap: 6.5 }}>
                              <View
                                style={{
                                  width: 1,
                                  backgroundColor: guideColor(),
                                  marginVertical: 2,
                                  opacity: 0.7,
                                }}
                              />
                              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                                <Each of={card().activities} key={(ev) => ev.id}>
                                  {(ev) => {
                                    const tc = () =>
                                      classifyToolCall(ev(), locale() === "en-US", terminal());
                                    return (
                                      <View
                                        style={{
                                          ...row,
                                          minHeight: 16.5,
                                          gap: 4.5,
                                        }}
                                      >
                                        <Icon name={tc().icon} size={9.5} color={toolMutedColor()} />
                                        <Text style={{ ...text(9.2, 420, toolMutedColor()), flexShrink: 0 }}>
                                          {tc().verb}
                                        </Text>
                                        <Text
                                          style={{
                                            ...mono(9, 400, t().muted),
                                            flex: 1,
                                            numberOfLines: 1,
                                          }}
                                        >
                                          {tc().target}
                                        </Text>
                                        <If when={!!tc().delta}>
                                          <Text style={{ ...mono(8.8, 400, toolMutedColor()), flexShrink: 0 }}>
                                            {tc().delta}
                                          </Text>
                                        </If>
                                        <If when={tc().active}>
                                          <PulseDots color={t().primary} size={2.4} />
                                        </If>
                                        <If when={!tc().active && tc().exitCode !== null}>
                                          <Text style={{ ...text(8.8, 500, t().danger), flexShrink: 0 }}>
                                            · {tc().exitCode}
                                          </Text>
                                        </If>
                                      </View>
                                    );
                                  }}
                                </Each>
                              </View>
                            </View>
                          </Scroll>
                        </View>
                      </If>

                      {/* Tier 4: Quiet Footer Status + Diff + Timer (no loading once done!) */}
                      <View
                        style={{
                          ...row,
                          justifyContent: "space-between",
                          paddingTop: 5,
                          borderTopWidth: 1,
                          borderColor: alphaHex(t().line, "99"),
                          gap: 6,
                        }}
                      >
                        <View style={{ ...row, gap: 5 }}>
                          <If
                            when={card().state === "running"}
                            else={
                              <Icon
                                name={card().state === "done" ? "check" : "circle_alert"}
                                size={10.5}
                                color={st().color}
                              />
                            }
                          >
                            <PulseDots color={st().color} size={2.8} />
                          </If>
                          <Text style={text(9.6, 540, st().color)}>{st().label}</Text>
                        </View>
                        <View style={{ ...row, gap: 6 }}>
                          <If when={card().diff.files > 0}>
                            <View style={{ ...row, gap: 3 }}>
                              <Text style={{ ...mono(9, 500, t().success), ...tabular }}>
                                +{card().diff.add}
                              </Text>
                              <Text style={{ ...mono(9, 500, t().danger), ...tabular }}>
                                −{card().diff.del}
                              </Text>
                            </View>
                          </If>
                          <Text style={{ ...muted(9.4), ...tabular }}>
                            {st().timePrefix}
                            {card().elapsed}
                          </Text>
                        </View>
                      </View>
                    </ActionButton>
                  );
                }}
              </Each>
            </Scroll>
            </View>
          </View>
        </If>

        {/* COLLAPSED APPLE MINI RING RAIL — ALIGNED TO SAME VERTICAL CENTER ABOVE COMPOSER (gap = 12px) */}
        <If when={!isExpanded() && !c.visiblePanel()}>
          <View
            style={{
              position: "absolute",
              top: 6,
              bottom: 96,
              right: 14,
              justifyContent: "center",
              alignItems: "flex-end",
              pointerEvents: "box-none",
            }}
          >
            <View style={{ ...row, alignItems: "center", gap: 10, pointerEvents: "box-none" }}>
              {/* Hover Info Popover Card beside centered mini rail */}
              <If when={hoveredCard()}>
                {(card) => {
                  const st = () => statusPalette(card().state);
                  const rId = () => run()?.id || "";
                  return (
                    <View
                      testID="parallel-rail-popover"
                      onMouseEnter={() => {
                        clearTimeout(hideTimer);
                        popoverHovered.set(true);
                      }}
                      onMouseLeave={() => {
                        popoverHovered.set(false);
                        leaveRingOrPopover();
                      }}
                      style={{
                        width: 272,
                        borderRadius: 13,
                        backgroundColor: t().raised,
                        borderWidth: 1,
                        borderColor: t().line,
                        boxShadow: t().popoverShadow,
                        overflow: "hidden",
                      }}
                    >
                      <ActionButton
                        variant="ghost"
                        size="sm"
                        accessibilityLabel={tr(`切换到 ${card().harnessName}`, `Switch to ${card().harnessName}`)}
                        onPress={() => c.selectCompareNode(rId(), card().node.id)}
                        style={[
                          actionLayout.stack,
                          {
                            gap: 8,
                            alignItems: "stretch",
                            paddingHorizontal: 13,
                            paddingVertical: 11,
                            scale: 1,
                            transitionProperty: "backgroundColor",
                            transitionDuration: 85,
                          },
                        ]}
                        hoverStyle={{ backgroundColor: t().raised, scale: 1 }}
                        activeStyle={{ scale: 1, backgroundColor: t().hover }}
                        focusStyle={{ outlineWidth: 0 }}
                        focusVisibleStyle={{ outlineWidth: 0 }}
                      >
                        <View style={{ ...row, gap: 7 }}>
                          <AgentMark id={card().harnessId} size={15.5} />
                          <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                            <View style={{ ...row, gap: 5 }}>
                              <Text style={text(12.2, 620, t().ink)}>{card().harnessName}</Text>
                              <If when={!!card().effortLabel}>
                                <View
                                  style={{
                                    paddingHorizontal: 4.5,
                                    paddingVertical: 0.5,
                                    borderRadius: 4,
                                    backgroundColor: t().fill,
                                  }}
                                >
                                  <Text style={text(9.6, 540, t().muted)}>
                                    {card().effortLabel}
                                  </Text>
                                </View>
                              </If>
                            </View>
                            <If when={!!card().modelLabel}>
                              <Text style={{ ...mono(10.4, 400, t().muted), numberOfLines: 1 }}>
                                {card().modelLabel}
                              </Text>
                            </If>
                          </View>
                          <View
                            style={{
                              ...row,
                              gap: 4,
                              paddingHorizontal: 6,
                              height: 19,
                              borderRadius: 5,
                              backgroundColor: st().subtle,
                              borderWidth: 1,
                              borderColor: st().border,
                            }}
                          >
                            <If when={card().state === "running"}>
                              <PulseDots color={st().color} size={2.6} />
                            </If>
                            <Text style={text(10.2, 560, st().color)}>{st().label}</Text>
                          </View>
                        </View>

                        <View
                          style={{
                            gap: 7,
                            paddingTop: 7,
                            borderTopWidth: 1,
                            borderColor: t().line,
                          }}
                        >
                          <View style={{ ...row, gap: 6.5, alignItems: "flex-start" }}>
                            <View style={{ marginTop: 2 }}>
                              <Icon
                                name={card().state === "error" ? "circle_alert" : "sparkles"}
                                size={11.5}
                                color={card().state === "error" ? t().danger : t().primary}
                              />
                            </View>
                            <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                              <Text style={text(10, 600, t().muted)}>Doing</Text>
                              <Text style={{ ...text(11.4, 560, t().ink), lineHeight: 16, numberOfLines: 2 }}>
                                {card().summary.doingTitle}
                              </Text>
                              <Text style={{ ...muted(10.6), lineHeight: 15, numberOfLines: 3 }}>
                                {card().summary.doingDetail}
                              </Text>
                            </View>
                          </View>
                          <View style={{ ...row, gap: 6.5, alignItems: "flex-start" }}>
                            <View style={{ marginTop: 2 }}>
                              <Icon name="corner_down_right" size={11.5} color={t().muted} />
                            </View>
                            <View style={{ flex: 1, minWidth: 0, gap: 1.5 }}>
                              <Text style={text(10, 600, t().muted)}>Will-do</Text>
                              <Text style={{ ...text(11, 450, t().copy), lineHeight: 15.5, numberOfLines: 2 }}>
                                {card().summary.willDo}
                              </Text>
                            </View>
                          </View>
                        </View>

                        <View
                          style={{
                            ...row,
                            justifyContent: "space-between",
                            paddingTop: 6,
                            borderTopWidth: 1,
                            borderColor: t().line,
                            gap: 6,
                          }}
                        >
                          <View style={{ ...row, gap: 4.5, flex: 1, minWidth: 0 }}>
                            <Icon name="git_branch" size={10.5} color={t().muted} />
                            <Text style={{ ...mono(10.2, 400, t().muted), numberOfLines: 1, flexShrink: 1 }}>
                              {card().branch}
                            </Text>
                          </View>
                          <View style={{ ...row, gap: 5 }}>
                            <If when={card().diff.files > 0}>
                              <View style={{ ...row, gap: 2.5 }}>
                                <Text style={{ ...mono(10.2, 500, t().success), ...tabular }}>
                                  +{card().diff.add}
                                </Text>
                                <Text style={{ ...mono(10.2, 500, t().danger), ...tabular }}>
                                  −{card().diff.del}
                                </Text>
                              </View>
                            </If>
                            <View style={{ ...row, gap: 3 }}>
                              <Icon name="clock_3" size={10.5} color={t().muted} />
                              <Text style={{ ...muted(10.4), ...tabular }}>
                                {st().timePrefix}
                                {card().elapsed}
                              </Text>
                            </View>
                          </View>
                        </View>
                      </ActionButton>
                    </View>
                  );
                }}
              </If>

              {/* Vertically-Centered Mini Ring Capsule */}
              <View
                testID="parallel-mini-rail"
                style={{
                  paddingTop: 10,
                  paddingBottom: 8,
                  paddingHorizontal: 8,
                  borderRadius: radii.round,
                  backgroundColor: glassSurface(),
                  borderWidth: 1,
                  borderColor: t().line,
                  boxShadow: t().floatShadow,
                  alignItems: "center",
                  gap: PARALLEL_FLOAT_DEFAULTS.railGap,
                }}
              >
                <Each of={cards()} key={(card) => card.node.id}>
                  {(card) => {
                    const isActive = () => activeNodeId() === card().node.id;
                    const st = () => statusPalette(card().state);
                    const rId = () => run()?.id || "";
                    const showBadge = () =>
                      card().state === "waiting" || card().state === "error";
                    return (
                      <View
                        style={{ position: "relative", width: 34, height: 34 }}
                        onMouseEnter={() => enterRing(card())}
                        onMouseLeave={leaveRingOrPopover}
                      >
                        <ActionButton
                          variant="ghost"
                          size="sm"
                          testID={"parallel-rail-" + card().node.node_key}
                          accessibilityLabel={`${card().harnessName} ${card().modelLabel} ${st().label}`}
                          onPress={() => c.selectCompareNode(rId(), card().node.id)}
                          style={[
                            actionLayout.square,
                            {
                              width: 34,
                              height: 34,
                              borderRadius: radii.round,
                              backgroundColor: isActive() ? t().primarySubtle : cardSurface(false),
                              boxShadow: isActive() ? t().shadow : undefined,
                              ...center,
                            },
                          ]}
                          hoverStyle={{ backgroundColor: t().raised }}
                        >
                          <AgentMark id={card().harnessId} size={15} />
                        </ActionButton>
                        <RingArc
                          progress={card().progress}
                          color={st().color}
                          trackColor={alphaHex(t().line, "cc")}
                          active={isActive()}
                        />
                        <If when={showBadge()}>
                          <View
                            style={{
                              position: "absolute",
                              top: -1,
                              right: -1,
                              width: 8.5,
                              height: 8.5,
                              borderRadius: radii.round,
                              backgroundColor: st().color,
                              borderWidth: 1.5,
                              borderColor: t().paper,
                              pointerEvents: "none",
                            }}
                          />
                        </If>
                      </View>
                    );
                  }}
                </Each>
                <View
                  style={{
                    width: 28,
                    borderTopWidth: 1,
                    borderColor: t().line,
                    marginTop: 1,
                    paddingTop: 5,
                    alignItems: "center",
                  }}
                >
                  <IconButton
                    id="parallel-rail-expand"
                    icon="chevron_left"
                    size={13.5}
                    label={tr("展开并行浮窗", "Expand parallel dock")}
                    shortcut="⌘\\"
                    action={() => {
                      hoveredId.set("");
                      c.parallelFloatOpen.set(true);
                    }}
                  />
                </View>
              </View>
            </View>
          </View>
        </If>
      </View>
    </If>
  );
}
