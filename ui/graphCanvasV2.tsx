import { Button as ActionButton, Input, Select } from "nsh-longbridge";
import { TextView } from "nsh/base";
import {
  Canvas,
  PanResponder,
  Scroll,
  Text,
  View,
  batch,
  computed,
  linkedSignal,
  signal,
} from "nsh";
import type {
  LivingPlanDraft,
  LivingPlanStep,
  NodeArtifact,
  NodeKind,
  RunNode,
} from "./generated/protocol.ts";
import { actionLayout, design, markdownOptions, markdownStyles, radii } from "./design";
import { AgentMark } from "./agentMark";
import { MiniLevels } from "./agentScore";
import { Icon, IconButton, center, muted, ring, row, tabular, text, theme as t } from "./common";
import { MetricPill } from "./surfaces";
import { zoomOffset } from "./workbench";
import { nameOf, type Client } from "./client";
import { tr } from "./i18n/index.ts";
import {
  LivingPlanSourcePanel,
  WorkflowStepPanel,
  rebuildYamlFromSteps,
} from "./livingPlan";
import {
  v2EnsureThread,
  v2NodeArtifactsForRun,
  v2RunNodesForRun,
  v2RunStart,
  v2ThreadUuidForSession,
  v2WorkflowResumeFromNode,
} from "./v2Bridge";

const NODE_W = 208;
const NODE_H = 84;
const GAP_X = 36;
const GAP_Y = 48;

type Point = { x: number; y: number };

interface CanvasNodeItem {
  id: string;
  label: string;
  kind: NodeKind;
  agentId: string | null;
  deps: string[];
  onFailTarget: string | null;
  status: RunNode["status"] | "draft";
  prompt: string | null;
  command: string | null;
  gatePrompt: string | null;
  exitCode: number | null;
}

function kindLabel(kind: NodeKind): string {
  switch (kind) {
    case "command":
      return tr("验证", "Verify");
    case "gate":
      return tr("审批", "Gate");
    case "discuss":
      return tr("讨论", "Discuss");
    case "compare":
      return tr("对比", "Compare");
    default:
      return tr("执行", "Agent");
  }
}

function kindIcon(kind: NodeKind): "terminal" | "inbox" | "corner_down_right" | "file_diff" | "workflow" {
  switch (kind) {
    case "command":
      return "terminal";
    case "gate":
      return "inbox";
    case "discuss":
      return "corner_down_right";
    case "compare":
      return "file_diff";
    default:
      return "workflow";
  }
}

function statusLabel(status: CanvasNodeItem["status"]): string {
  switch (status) {
    case "draft":
      return tr("草案", "Draft");
    case "succeeded":
      return tr("已通过", "Passed");
    case "running":
      return tr("执行中", "Running");
    case "failed":
      return tr("已失败", "Failed");
    case "waiting_approval":
      return tr("待审批", "Awaiting Gate");
    case "skipped":
      return tr("已跳过", "Skipped");
    case "cancelled":
      return tr("已取消", "Cancelled");
    default:
      return tr("等待中", "Pending");
  }
}

function verdictLabel(v: NodeArtifact["verdict"]): string {
  if (v === "pass") return tr("通过", "Pass");
  if (v === "fail") return tr("未通过", "Fail");
  return tr("需复核", "Review");
}

function wouldCreateCycle(steps: LivingPlanStep[], fromId: string, toId: string): boolean {
  if (fromId === toId) return true;
  const byId = new Map(steps.map((s) => [s.id, s]));
  const visited = new Set<string>();
  const stack = [fromId];
  while (stack.length > 0) {
    const cur = stack.pop()!;
    if (cur === toId) return true;
    if (visited.has(cur)) continue;
    visited.add(cur);
    const node = byId.get(cur);
    if (!node) continue;
    for (const dep of node.deps) stack.push(dep);
  }
  return false;
}

function computeTopologicalPositions(
  items: CanvasNodeItem[],
  overrides: Map<string, Point>,
): { id: string; x: number; y: number }[] {
  const byId = new Map(items.map((n) => [n.id, n]));
  const levels = new Map<string, number>();
  const visiting = new Set<string>();

  function depth(id: string): number {
    if (levels.has(id)) return levels.get(id)!;
    const node = byId.get(id);
    if (!node || visiting.has(id)) return 0;
    visiting.add(id);
    const validDeps = node.deps.filter((d) => byId.has(d));
    const d = validDeps.length > 0 ? 1 + Math.max(...validDeps.map(depth)) : 0;
    visiting.delete(id);
    levels.set(id, d);
    return d;
  }

  const lanes = items.map((n) => depth(n.id));
  const counts = new Map<number, number>();
  const used = new Map<number, number>();
  for (const l of lanes) counts.set(l, (counts.get(l) || 0) + 1);
  const maxCols = Math.max(1, ...counts.values());

  return items.map((n, i) => {
    const custom = overrides.get(n.id);
    if (custom) return { id: n.id, x: custom.x, y: custom.y };
    const lane = lanes[i]!;
    const peers = counts.get(lane)!;
    const col = used.get(lane) || 0;
    used.set(lane, col + 1);
    return {
      id: n.id,
      x: ((maxCols - peers) / 2 + col) * (NODE_W + GAP_X),
      y: lane * (NODE_H + GAP_Y),
    };
  });
}

function CanvasNodeCard(p: {
  item: CanvasNodeItem;
  pos: Point;
  zoom: number;
  selected: boolean;
  linkSource: boolean;
  linkingMode: boolean;
  onSelect: () => void;
  onMove: (dx: number, dy: number) => void;
  onMoveEnd: () => void;
}) {
  const z = () => p.zoom;
  const tone = () => {
    const st = p.item.status;
    if (st === "failed") return t().danger;
    if (st === "succeeded") return t().success;
    if (st === "running") return t().primary;
    if (st === "waiting_approval") return t().warning;
    return t().muted;
  };
  const pan = PanResponder.create({
    onMoveShouldSetPanResponder: (_, e) => !p.linkingMode && Math.abs(e.dx) + Math.abs(e.dy) > 4,
    onPanResponderMove: (_, e) => p.onMove(e.dx / z(), e.dy / z()),
    onPanResponderRelease: () => p.onMoveEnd(),
    onPanResponderTerminate: () => p.onMoveEnd(),
  });
  const borderCol = () => {
    if (p.linkSource) return t().warning;
    if (p.selected) return t().primary;
    if (p.item.status === "running") return t().primary;
    if (p.item.status === "failed") return t().danger + "88";
    if (p.item.status === "succeeded") return t().success + "66";
    return t().border;
  };
  return (
    <View
      {...pan.panHandlers} role="button"
      testID={"v2-canvas-node-" + p.item.id}
      accessibilityLabel={`${p.item.label} · ${kindLabel(p.item.kind)} · ${statusLabel(p.item.status)}`}
      accessibilityState={{ selected: p.selected }}
      focusVisibleStyle={ring()}
      onPress={p.onSelect}
      style={{
        position: "absolute",
        left: p.pos.x,
        top: p.pos.y,
        width: NODE_W * z(),
        height: NODE_H * z(),
        padding: Math.max(6, 10 * z()),
        gap: Math.max(3, 5 * z()),
        borderRadius: Math.max(8, design.radius.sheet * z()),
        borderWidth: p.selected || p.linkSource || p.item.status === "running" ? 1.5 : 1,
        borderColor: borderCol(),
        backgroundColor: p.selected ? t().faint : t().raised,
        boxShadow: p.selected || p.item.status === "running" ? t().focusShadow : t().shadow,
        overflow: "hidden",
      }}
      hoverStyle={{ borderColor: t().primary }}
    >
      {/* Top Row: Agent/Kind Mark + Title + Live Equalizer/Status */}
      <View style={{ ...row, gap: Math.max(4, 6 * z()), alignItems: "center" }}>
        <If
          when={p.item.agentId && (p.item.kind === "agent" || p.item.kind === "discuss" || p.item.kind === "compare")}
          else={<Icon name={kindIcon(p.item.kind)} size={Math.max(11, 14 * z())} color={tone()} />}
        >
          <AgentMark id={p.item.agentId!} size={Math.max(11, 15 * z())} />
        </If>
        <Text
          style={{
            ...text(Math.max(10, 12.5 * z()), 600, t().ink),
            flex: 1,
            numberOfLines: 1,
          }}
        >
          {p.item.label}
        </Text>
        <If when={p.item.status === "running"} else={
          <View
            style={{
              width: Math.max(5, 7 * z()),
              height: Math.max(5, 7 * z()),
              borderRadius: radii.round,
              backgroundColor: tone(),
            }}
          />
        }>
          <MiniLevels active color={t().primary} />
        </If>
      </View>

      {/* Middle Row: Kind + Agent / Command */}
      <View style={{ ...row, gap: Math.max(4, 6 * z()), alignItems: "center" }}>
        <Text
          style={{
            ...text(Math.max(9.5, 11 * z()), 500, t().muted),
            numberOfLines: 1,
            flex: 1,
          }}
        >
          {p.item.agentId
            ? `${kindLabel(p.item.kind)} · ${nameOf(p.item.agentId)}`
            : p.item.command
              ? `${kindLabel(p.item.kind)} · ${p.item.command}`
              : kindLabel(p.item.kind)}
        </Text>
        <If when={p.item.onFailTarget}>
          <Text style={{ ...text(Math.max(9, 10 * z()), 600, t().warning), ...tabular }}>
            ↺ {tr("自愈", "Heal")}
          </Text>
        </If>
      </View>

      {/* Bottom Row: Step ID + Status / Exit */}
      <View style={{ ...row, gap: 6, alignItems: "center", marginTop: "auto" }}>
        <Text
          style={{
            fontFamily: "Menlo",
            fontSize: Math.max(9, 10.5 * z()),
            color: t().muted,
            flex: 1,
            numberOfLines: 1,
          }}
        >
          {p.item.id}
        </Text>
        <Text
          style={{
            ...text(Math.max(9, 10.5 * z()), 550, tone()),
            ...tabular,
          }}
        >
          {p.item.exitCode != null
            ? `${statusLabel(p.item.status)} (${p.item.exitCode})`
            : statusLabel(p.item.status)}
        </Text>
      </View>
    </View>
  );
}

/**
 * True Interactive v2 `GraphCanvasV2`:
 * - Directly bound to v2 `LivingPlanDraft` (editable DAG authoring + 2-way YAML sync)
 *   AND live `WorkflowRun` (`RunNode` + `NodeArtifact` drill-down + `workflow.resume_from_node`).
 * - Supports Pan, Pinch/Button Zoom, Draggable Node Repositioning, Click-to-Link Dependencies,
 *   and Amber Dashed `on_fail_target` Self-Healing Loop-Back Bezier Arcs.
 */
export function GraphCanvasV2(p: { c: Client }) {
  const { c } = p;
  const viewMode = signal<"canvas" | "source">("canvas");
  const viewportW = signal(420);
  const viewportH = signal(420);
  const scale = signal(0);
  const offset = signal<Point>({ x: 0, y: 0 });
  const drag = signal<{ id: string; dx: number; dy: number }>({ id: "", dx: 0, dy: 0 });
  const customPositions = signal<Map<string, Point>>(new Map());
  const linkingFrom = signal("");
  const linkHint = signal("");
  const starting = signal(false);
  const resuming = signal(false);
  const resumeMsg = signal("");

  const runId = computed(() => c.activeWorkflowRunId());
  const draft = computed<LivingPlanDraft | null>(() => (runId() ? null : c.activeLivingPlan()));
  const isDraftMode = computed(() => !runId() && !!draft());

  const runNodes = computed<RunNode[]>(() => {
    c.flowRevision();
    const rid = runId();
    return rid ? v2RunNodesForRun(rid) : [];
  });
  const runArtifacts = computed<NodeArtifact[]>(() => {
    c.flowRevision();
    const rid = runId();
    return rid ? v2NodeArtifactsForRun(rid) : [];
  });

  const selectedId = linkedSignal(() => {
    const focused = c.focusedWorkflowNodeKey();
    if (focused) return focused;
    const rn = runNodes();
    if (rn.length > 0) return rn[0]!.node_key;
    const dr = draft();
    if (dr && dr.steps.length > 0) return dr.steps[0]!.id;
    return "";
  });

  const canvasItems = computed<CanvasNodeItem[]>(() => {
    const rn = runNodes();
    if (runId() && rn.length > 0) {
      return rn.map((n) => ({
        id: n.node_key,
        label: n.label || n.node_key,
        kind: n.kind,
        agentId: n.agent_id ? (n.agent_id === "agy" ? "antigravity" : n.agent_id) : null,
        deps: n.deps ?? [],
        onFailTarget: null,
        status: n.status,
        prompt: n.input_text,
        command: null,
        gatePrompt: null,
        exitCode: n.exit_code,
      }));
    }
    const dr = draft();
    if (!dr) return [];
    return dr.steps.map((s) => ({
      id: s.id,
      label: s.label,
      kind: s.kind,
      agentId: s.agent_id || null,
      deps: s.deps ?? [],
      onFailTarget: s.on_fail_target ?? null,
      status: "draft" as const,
      prompt: s.prompt ?? null,
      command: s.command ?? null,
      gatePrompt: s.gate_prompt ?? null,
      exitCode: null,
    }));
  });

  const layout = computed(() => computeTopologicalPositions(canvasItems(), customPositions()));
  const bounds = computed(() => {
    const pts = layout();
    if (pts.length === 0) return { x: 0, y: 0, w: NODE_W, h: NODE_H };
    const xs = pts.map((n) => n.x);
    const ys = pts.map((n) => n.y);
    const left = Math.min(...xs);
    const top = Math.min(...ys);
    return {
      x: left,
      y: top,
      w: Math.max(...xs) + NODE_W - left + 40,
      h: Math.max(...ys) + NODE_H - top,
    };
  });

  const zoom = computed(() => {
    if (scale() > 0) return scale();
    const b = bounds();
    return Math.max(0.42, Math.min(1, (viewportW() - 56) / b.w, (viewportH() - 96) / b.h));
  });

  const screenPoints = computed(() => {
    const b = bounds();
    const z = zoom();
    const off = offset();
    const d = drag();
    const map = new Map<string, Point>();
    for (const n of layout()) {
      const dx = d.id === n.id ? d.dx : 0;
      const dy = d.id === n.id ? d.dy : 0;
      map.set(n.id, {
        x: viewportW() / 2 + off.x + (n.x + dx - b.x - b.w / 2) * z,
        y: (viewportH() - 48) / 2 + off.y + (n.y + dy - b.y - b.h / 2) * z,
      });
    }
    return map;
  });

  function fitView() {
    batch(() => {
      scale.set(0);
      offset.set({ x: 0, y: 0 });
    });
  }

  function autoArrange() {
    customPositions.set(new Map());
    fitView();
  }

  function setZoom(nextRaw: number, anchorPoint?: Point) {
    const next = Math.max(0.32, Math.min(1.65, nextRaw));
    const ratio = next / zoom();
    const anchor = anchorPoint
      ? { x: anchorPoint.x - viewportW() / 2, y: anchorPoint.y - (viewportH() - 48) / 2 }
      : { x: 0, y: 0 };
    batch(() => {
      offset.set(zoomOffset(offset(), anchor, ratio));
      scale.set(next);
    });
  }

  let panStart: Point = { x: 0, y: 0 };
  const canvasPan = PanResponder.create({
    onStartShouldSetPanResponder: () => true,
    onPanResponderGrant: () => {
      panStart = offset();
    },
    onPanResponderMove: (_, e) => {
      offset.set({ x: panStart.x + e.dx, y: panStart.y + e.dy });
    },
  });

  function finishNodeDrag() {
    const d = drag();
    if (!d.id) return;
    const base = layout().find((n) => n.id === d.id);
    if (base) {
      const next = new Map(customPositions());
      for (const n of layout()) {
        next.set(n.id, {
          x: n.x + (n.id === d.id ? d.dx : 0),
          y: n.y + (n.id === d.id ? d.dy : 0),
        });
      }
      const z = zoom();
      const b = bounds();
      batch(() => {
        scale.set(z);
        customPositions.set(next);
        drag.set({ id: "", dx: 0, dy: 0 });
        const nb = bounds();
        offset.update((o) => ({
          x: o.x + (nb.x - b.x + (nb.w - b.w) / 2) * z,
          y: o.y + (nb.y - b.y + (nb.h - b.h) / 2) * z,
        }));
      });
    } else {
      drag.set({ id: "", dx: 0, dy: 0 });
    }
  }

  function updateDraftSteps(nextSteps: LivingPlanStep[]) {
    const cur = draft();
    if (!cur) return;
    const yaml = rebuildYamlFromSteps(cur, nextSteps);
    c.activeLivingPlan.set({ ...cur, steps: nextSteps, yaml_source: yaml });
  }

  function addDraftNode() {
    const cur = draft();
    if (!cur) return;
    let n = cur.steps.length + 1;
    while (cur.steps.some((s) => s.id === `step_${n}`)) n += 1;
    const newId = `step_${n}`;
    const parentId = selectedId() || cur.steps[cur.steps.length - 1]?.id;
    const label = tr(`步骤 ${n}`, `Step ${n}`);
    updateDraftSteps([
      ...cur.steps,
      {
        id: newId,
        kind: "agent",
        label,
        deps: parentId ? [parentId] : [],
        agent_id: c.target() === "auto" ? "claude" : c.target() || "claude",
        prompt: label,
        command: null,
        gate_prompt: null,
        on_fail_target: null,
        read_only: false,
      },
    ]);
    selectedId.set(newId);
    customPositions.set(new Map());
    fitView();
  }

  function removeDraftNode(nodeId: string) {
    const cur = draft();
    if (!cur || cur.steps.length <= 1) return;
    const nextSteps = cur.steps
      .filter((s) => s.id !== nodeId)
      .map((s) => ({
        ...s,
        deps: s.deps.filter((d) => d !== nodeId),
        on_fail_target: s.on_fail_target === nodeId ? null : s.on_fail_target,
      }));
    updateDraftSteps(nextSteps);
    selectedId.set(nextSteps[0]?.id || "");
  }

  function handleNodeSelect(nodeId: string) {
    if (isDraftMode() && linkingFrom()) {
      const src = linkingFrom();
      if (src === nodeId) {
        linkingFrom.set("");
        linkHint.set("");
        return;
      }
      const cur = draft();
      if (cur) {
        const target = cur.steps.find((s) => s.id === nodeId);
        if (target) {
          const exists = target.deps.includes(src);
          if (!exists && wouldCreateCycle(cur.steps, src, nodeId)) {
            linkHint.set(tr("不能连接：会形成循环依赖", "Blocked: would create a dependency cycle"));
          } else {
            const nextSteps = cur.steps.map((s) =>
              s.id === nodeId
                ? {
                    ...s,
                    deps: exists ? s.deps.filter((d) => d !== src) : [...s.deps, src],
                  }
                : s,
            );
            updateDraftSteps(nextSteps);
            linkHint.set(
              exists
                ? tr(`已断开 ${src} → ${nodeId}`, `Unlinked ${src} → ${nodeId}`)
                : tr(`已连接 ${src} → ${nodeId}`, `Linked ${src} → ${nodeId}`),
            );
          }
        }
      }
      linkingFrom.set("");
      return;
    }
    selectedId.set(nodeId);
    if (runId()) c.focusedWorkflowNodeKey.set(nodeId);
  }

  function startLinkFromSelected() {
    if (!isDraftMode()) return;
    if (linkingFrom()) {
      linkingFrom.set("");
      linkHint.set("");
      return;
    }
    const id = selectedId() || canvasItems()[0]?.id || "";
    if (!id) return;
    linkingFrom.set(id);
    linkHint.set(
      tr(`连线模式：点击下游节点以连接或断开来自 ${id} 的依赖`, `Link mode: click a target node to toggle dep from ${id}`),
    );
  }

  function updateSelectedDraftStep(patch: Partial<LivingPlanStep>) {
    const cur = draft();
    const sid = selectedId();
    if (!cur || !sid) return;
    updateDraftSteps(cur.steps.map((s) => (s.id === sid ? { ...s, ...patch } : s)));
  }

  async function confirmAndRunDraft() {
    const cur = draft();
    if (!cur || starting()) return;
    starting.set(true);
    try {
      let threadUuid = v2ThreadUuidForSession(c.sid());
      if (!threadUuid) {
        const created = await v2EnsureThread(c.cwd(), cur.title);
        threadUuid = created.threadId;
        c.switchTo(created.sessionNum);
      }
      const started = await v2RunStart({
        thread_id: threadUuid,
        prompt: cur.description || cur.title,
        shape: "dag",
        agents: [],
        isolation_mode: "worktree_cow",
        workflow_yaml: cur.yaml_source,
      });
      c.activeLivingPlan.set(null);
      c.openWorkflowRun(started.run.id);
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      starting.set(false);
    }
  }

  async function resumeFromNode(nodeKey: string) {
    const rid = runId();
    if (!rid || !nodeKey || resuming()) return;
    resuming.set(true);
    resumeMsg.set("");
    try {
      await v2WorkflowResumeFromNode({ run_id: rid, from_node_key: nodeKey });
      resumeMsg.set(tr(`已从「${nodeKey}」恢复执行`, `Resumed from "${nodeKey}"`));
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      resumeMsg.set((e as Error).message);
    } finally {
      resuming.set(false);
    }
  }

  const selectedDraftStep = computed<LivingPlanStep | null>(() => {
    const dr = draft();
    const sid = selectedId();
    return dr?.steps.find((s) => s.id === sid) ?? null;
  });

  const selectedRunNode = computed<RunNode | null>(() => {
    const sid = selectedId();
    return runNodes().find((n) => n.node_key === sid) ?? null;
  });

  const selectedRunArtifacts = computed<NodeArtifact[]>(() => {
    const sid = selectedId();
    return runArtifacts().filter((a) => a.node_key === sid);
  });

  const headerTitle = computed(() => {
    if (draft()) return draft()!.title;
    const rn = runNodes();
    const done = rn.filter((n) => n.status === "succeeded").length;
    return tr(`多步工作流 · ${done}/${rn.length}`, `Workflow · ${done}/${rn.length}`);
  });

  return (
    <View testID="graph-canvas-v2" style={{ flex: 1, minHeight: 0 }}>
      {/* Sub-header: Title + Canvas / Source Toggle + Confirm CTA */}
      <View
        style={{
          ...row,
          gap: 8,
          paddingHorizontal: 12,
          paddingVertical: 8,
          borderBottomWidth: 1,
          borderColor: t().line,
          backgroundColor: t().fill,
        }}
      >
        <Icon name="workflow" size={14} color={t().primary} />
        <Text style={{ ...text(12.5, 600, t().ink), flex: 1, numberOfLines: 1 }}>{headerTitle()}</Text>
        <View
          style={{
            ...row,
            gap: 2,
            padding: 2,
            borderRadius: radii.inner,
            backgroundColor: t().paper,
            borderWidth: 1,
            borderColor: t().line,
          }}
        >
          <ActionButton
            variant="ghost"
            size="xs"
            testID="canvas-mode-visual"
            selected={viewMode() === "canvas"}
            onPress={() => viewMode.set("canvas")}
            style={[
              actionLayout.row,
              {
                height: 22,
                paddingHorizontal: 8,
                borderRadius: radii.tag,
                backgroundColor: viewMode() === "canvas" ? t().raised : "transparent",
              },
            ]}
          >
            <Text style={viewMode() === "canvas" ? text(11.5, 600, t().ink) : muted(11.5, 500)}>
              {tr("可视化画布", "Canvas")}
            </Text>
          </ActionButton>
          <ActionButton
            variant="ghost"
            size="xs"
            testID="canvas-mode-source"
            selected={viewMode() === "source"}
            onPress={() => viewMode.set("source")}
            style={[
              actionLayout.row,
              {
                height: 22,
                paddingHorizontal: 8,
                borderRadius: radii.tag,
                backgroundColor: viewMode() === "source" ? t().raised : "transparent",
              },
            ]}
          >
            <Text style={viewMode() === "source" ? text(11.5, 600, t().ink) : muted(11.5, 500)}>
              {isDraftMode() ? tr("YAML 源码", "YAML") : tr("步骤清单", "Steps")}
            </Text>
          </ActionButton>
        </View>
        <If when={isDraftMode()}>
          <ActionButton
            variant="default"
            size="xs"
            testID="canvas-confirm-run"
            disabled={starting()}
            loading={starting()}
            onPress={() => void confirmAndRunDraft()}
          >
            {tr("确认并运行", "Run Flow")}
          </ActionButton>
        </If>
      </View>

      {/* Switch between True Interactive Canvas and YAML/Steps Inspector */}
      <If
        when={viewMode() === "canvas"}
        else={
          <If when={runId()} else={<LivingPlanSourcePanel c={c} />}>
            {(rid) => <WorkflowStepPanel c={c} runId={rid()} />}
          </If>
        }
      >
        <View style={{ flex: 1, minHeight: 0 }}>
          {/* Interactive Pan/Zoom/Drag Graph Viewport */}
          <View
            testID="graph-canvas-viewport"
            onPinch={(e) => {
              if (e.delta) setZoom(zoom() * (1 + e.delta), e.position);
            }}
            onLayout={(e) => {
              viewportW.set(Math.max(240, e.bounds.size.width));
              viewportH.set(Math.max(200, e.bounds.size.height));
            }}
            style={{
              flex: 1,
              minHeight: 220,
              overflow: "hidden",
              backgroundColor: t().paper,
            }}
          >
            <Canvas
              {...canvasPan.panHandlers}
              style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0 }}
              onPinchEnd={(e) => setZoom(zoom() * e.scale)}
              draw={(cx, size) => {
                const z = zoom();
                const pts = screenPoints();
                const items = canvasItems();
                const byId = new Map(items.map((n) => [n.id, n]));
                const sel = selectedId();

                // 1. Subtle architectural dot grid
                cx.fillStyle = t().line;
                const step = 20;
                const ox = ((offset().x % step) + step) % step;
                const oy = ((offset().y % step) + step) % step;
                for (let x = ox; x < size.width; x += step) {
                  for (let y = oy; y < size.height; y += step) {
                    cx.fillRect(x, y, 1.4, 1.4);
                  }
                }

                // 2. Normal dependency cubic Bezier curves
                cx.setLineDash([]);
                for (const item of items) {
                  const targetPt = pts.get(item.id);
                  if (!targetPt) continue;
                  for (const depId of item.deps) {
                    const srcPt = pts.get(depId);
                    if (!srcPt) continue;
                    const srcItem = byId.get(depId);
                    const x1 = srcPt.x + (NODE_W * z) / 2;
                    const y1 = srcPt.y + NODE_H * z;
                    const x2 = targetPt.x + (NODE_W * z) / 2;
                    const y2 = targetPt.y;
                    const ctrl = Math.max(22 * z, Math.abs(y2 - y1) * 0.5);
                    const highlighted = sel === item.id || sel === depId;
                    const color = highlighted
                      ? t().primary
                      : srcItem?.status === "succeeded"
                        ? t().success
                        : t().muted + "88";
                    cx.strokeStyle = color;
                    cx.lineWidth = highlighted ? 1.8 : 1.3;
                    cx.beginPath();
                    cx.moveTo(x1, y1);
                    cx.bezierCurveTo(x1, y1 + ctrl, x2, y2 - ctrl, x2, y2);
                    cx.stroke();
                    // Arrowhead
                    cx.beginPath();
                    cx.moveTo(x2 - 4, y2 - 6);
                    cx.lineTo(x2, y2 - 1);
                    cx.lineTo(x2 + 4, y2 - 6);
                    cx.stroke();
                  }
                }

                // 3. Amber dashed loop-back curves for `on_fail_target` auto-heal edges!
                cx.setLineDash([5, 4]);
                for (const item of items) {
                  if (!item.onFailTarget) continue;
                  const srcPt = pts.get(item.id);
                  const dstPt = pts.get(item.onFailTarget);
                  if (!srcPt || !dstPt) continue;
                  const x1 = srcPt.x + NODE_W * z;
                  const y1 = srcPt.y + (NODE_H * z) / 2;
                  const x2 = dstPt.x + NODE_W * z;
                  const y2 = dstPt.y + (NODE_H * z) / 2;
                  const swing = Math.max(42 * z, Math.abs(y1 - y2) * 0.35);
                  const outerX = Math.max(x1, x2) + swing;
                  cx.strokeStyle = t().warning;
                  cx.lineWidth = 1.5;
                  cx.beginPath();
                  cx.moveTo(x1, y1);
                  cx.bezierCurveTo(outerX, y1, outerX, y2, x2, y2);
                  cx.stroke();
                  // Left-pointing arrowhead at destination right edge
                  cx.setLineDash([]);
                  cx.beginPath();
                  cx.moveTo(x2 + 6, y2 - 3.5);
                  cx.lineTo(x2 + 1, y2);
                  cx.lineTo(x2 + 6, y2 + 3.5);
                  cx.stroke();
                  cx.setLineDash([5, 4]);
                }
                cx.setLineDash([]);
              }}
            />

            {/* Draggable Node Cards */}
            <Each of={canvasItems()} key={(item) => item.id}>
              {(item) => (
                <CanvasNodeCard
                  item={item()}
                  pos={screenPoints().get(item().id) ?? { x: 24, y: 24 }}
                  zoom={zoom()}
                  selected={selectedId() === item().id}
                  linkSource={linkingFrom() === item().id}
                  linkingMode={!!linkingFrom()}
                  onSelect={() => handleNodeSelect(item().id)}
                  onMove={(dx, dy) => drag.set({ id: item().id, dx, dy })}
                  onMoveEnd={finishNodeDrag}
                />
              )}
            </Each>

            {/* Top Link Hint Banner */}
            <If when={linkHint()}>
              <View
                style={{
                  position: "absolute",
                  top: 10,
                  alignSelf: "center",
                  ...row,
                  gap: 8,
                  paddingHorizontal: 11,
                  paddingVertical: 5,
                  borderRadius: radii.round,
                  borderWidth: 1,
                  borderColor: linkingFrom() ? t().warning + "66" : t().line,
                  backgroundColor: t().raised,
                  boxShadow: t().shadow,
                }}
              >
                <Text style={text(11.5, 520, linkingFrom() ? t().warning : t().ink)}>{linkHint()}</Text>
                <IconButton
                  icon="x"
                  size={11}
                  label={tr("关闭提示", "Dismiss")}
                  action={() => {
                    linkingFrom.set("");
                    linkHint.set("");
                  }}
                />
              </View>
            </If>

            {/* Floating Bottom Zoom & Authoring HUD */}
            <View
              testID="graph-canvas-hud"
              style={{
                position: "absolute",
                bottom: 10,
                alignSelf: "center",
                ...row,
                gap: 2,
                padding: 3,
                borderRadius: radii.sheet,
                borderWidth: 1,
                borderColor: t().line,
                backgroundColor: t().raised,
                boxShadow: t().shadow,
              }}
            >
              <ActionButton
                variant="ghost"
                size="xs"
                testID="v2-zoom-out"
                accessibilityLabel={tr("缩小画布", "Zoom Out")}
                onPress={() => setZoom(zoom() / 1.2)}
                style={[actionLayout.square, { ...center, width: 26, height: 26 }]}
              >
                <Text style={text(15, 500)}>−</Text>
              </ActionButton>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="v2-zoom-fit"
                accessibilityLabel={tr("适合窗口", "Fit to View")}
                tooltip={tr("适合窗口", "Fit to View")}
                onPress={fitView}
                style={[actionLayout.square, { ...center, width: 42, height: 26 }]}
              >
                <Text style={{ ...muted(11.5, 550), ...tabular }}>{Math.round(zoom() * 100)}%</Text>
              </ActionButton>
              <IconButton
                id="v2-zoom-in"
                icon="plus"
                size={13}
                label={tr("放大画布", "Zoom In")}
                action={() => setZoom(zoom() * 1.2)}
              />
              <IconButton
                id="v2-auto-arrange"
                icon="git_branch"
                size={13}
                label={tr("自动排列拓扑", "Auto-Arrange")}
                action={autoArrange}
              />
              <If when={isDraftMode()}>
                <View style={{ width: 1, height: 14, backgroundColor: t().line, marginHorizontal: 3 }} />
                <ActionButton
                  variant={linkingFrom() ? "default" : "ghost"}
                  size="xs"
                  testID="v2-canvas-link"
                  onPress={startLinkFromSelected}
                  style={[actionLayout.row, { ...row, gap: 4, height: 26, paddingHorizontal: 8 }]}
                >
                  <Icon name="corner_down_right" size={12} color={linkingFrom() ? t().contrast : t().copy} />
                  <Text style={text(11.5, 540, linkingFrom() ? t().contrast : t().copy)}>
                    {linkingFrom() ? tr("取消连线", "Cancel Link") : tr("连线", "Link")}
                  </Text>
                </ActionButton>
                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID="v2-canvas-add-node"
                  onPress={addDraftNode}
                  style={[actionLayout.row, { ...row, gap: 4, height: 26, paddingHorizontal: 8 }]}
                >
                  <Icon name="plus" size={12} color={t().primary} />
                  <Text style={text(11.5, 560, t().primary)}>{tr("加节点", "Add Node")}</Text>
                </ActionButton>
              </If>
            </View>
          </View>

          {/* Bottom Selected Node Drawer (Editable in Draft Mode / Artifact + Resume in Run Mode) */}
          <View
            testID="graph-node-drawer"
            style={{
              maxHeight: 220,
              borderTopWidth: 1,
              borderColor: t().line,
              backgroundColor: t().fill,
            }}
          >
            <Scroll style={{ maxHeight: 220 }} contentStyle={{ padding: 12, gap: 10 }}>
              {/* Draft Mode Property Editor */}
              <If when={selectedDraftStep()}>
                {(step) => {
                  const agentPool = computed(() => {
                    const ready = c.agents().filter((a) => !c.unavailable(a));
                    return ready.length > 0 ? ready : c.agents();
                  });
                  return (
                    <View style={{ gap: 9 }}>
                      <View style={{ ...row, gap: 8, alignItems: "center" }}>
                        <MetricPill label={step().id} mono tone="primary" />
                        <Text style={{ ...text(12, 600, t().ink), flex: 1 }}>
                          {tr("编辑节点属性（实时同步活计划与 YAML）", "Node Inspector (Live 2-Way Sync)")}
                        </Text>
                        <If when={(draft()?.steps.length ?? 0) > 1}>
                          <ActionButton
                            variant="ghost"
                            size="xs"
                            testID="v2-canvas-delete-node"
                            onPress={() => removeDraftNode(step().id)}
                          >
                            <Text style={text(11.5, 540, t().danger)}>{tr("删除节点", "Delete")}</Text>
                          </ActionButton>
                        </If>
                      </View>
                      <View style={{ ...row, gap: 8, alignItems: "center" }}>
                        <View style={{ flex: 1, minWidth: 120 }}>
                          <Input
                            size="sm"
                            cleanable={false}
                            testID="v2-node-label-input"
                            accessibilityLabel={tr("节点名称", "Step Title")}
                            value={step().label}
                            placeholder={tr("节点名称", "Step title")}
                            onChange={({ value }) => updateSelectedDraftStep({ label: value })}
                          />
                        </View>
                        <View style={{ width: 112 }}>
                          <Select
                            size="sm"
                            style={{ width: "100%" }}
                            triggerTestID="v2-node-kind-select"
                            accessibilityLabel={tr("节点类型", "Node Kind")}
                            value={step().kind}
                            items={[
                              { value: "agent", title: tr("执行", "Agent") },
                              { value: "command", title: tr("验证命令", "Verify") },
                              { value: "gate", title: tr("人工审批", "Gate") },
                              { value: "discuss", title: tr("讨论", "Discuss") },
                              { value: "compare", title: tr("对比", "Compare") },
                            ]}
                            onChange={(e) => {
                              const nextKind = ((e.value as string) || "agent") as NodeKind;
                              updateSelectedDraftStep({
                                kind: nextKind,
                                agent_id:
                                  nextKind === "command" || nextKind === "gate"
                                    ? null
                                    : step().agent_id || agentPool()[0] || "claude",
                              });
                            }}
                          />
                        </View>
                        <If when={step().kind === "agent" || step().kind === "discuss" || step().kind === "compare"}>
                          <View style={{ width: 128 }}>
                            <Select
                              size="sm"
                              style={{ width: "100%" }}
                              triggerTestID="v2-node-agent-select"
                              accessibilityLabel={tr("节点执行者", "Step Agent")}
                              value={step().agent_id || agentPool()[0] || "claude"}
                              items={agentPool().map((a) => ({ value: a, title: nameOf(a) }))}
                              onChange={(e) => updateSelectedDraftStep({ agent_id: (e.value as string) || "claude" })}
                            />
                          </View>
                        </If>
                      </View>
                      <Input
                        size="sm"
                        cleanable={false}
                        testID="v2-node-payload-input"
                        accessibilityLabel={
                          step().kind === "command"
                            ? tr("验证命令", "Command")
                            : step().kind === "gate"
                              ? tr("审批说明", "Gate prompt")
                              : tr("节点提示词", "Prompt")
                        }
                        placeholder={
                          step().kind === "command"
                            ? tr("例如：cargo test --workspace", "e.g. cargo test --workspace")
                            : step().kind === "gate"
                              ? tr("审批确认说明…", "Approval instructions…")
                              : tr("描述该节点要完成的任务…", "Describe what this step should accomplish…")
                        }
                        value={
                          step().kind === "command"
                            ? step().command || ""
                            : step().kind === "gate"
                              ? step().gate_prompt || ""
                              : step().prompt || ""
                        }
                        onChange={({ value }) => {
                          if (step().kind === "command") updateSelectedDraftStep({ command: value });
                          else if (step().kind === "gate") updateSelectedDraftStep({ gate_prompt: value });
                          else updateSelectedDraftStep({ prompt: value });
                        }}
                      />
                    </View>
                  );
                }}
              </If>

              {/* Live Workflow Run Mode: Node Artifact & Checkpoint Resume */}
              <If when={selectedRunNode()}>
                {(node) => (
                  <View style={{ gap: 8 }}>
                    <View style={{ ...row, gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                      <If when={node().agent_id}>
                        <AgentMark id={node().agent_id === "agy" ? "antigravity" : node().agent_id!} size={14} />
                      </If>
                      <Text style={{ ...text(12.5, 600, t().ink), flex: 1, numberOfLines: 1 }}>
                        {node().label || node().node_key}
                      </Text>
                      <MetricPill
                        label={statusLabel(node().status)}
                        tone={
                          node().status === "succeeded"
                            ? "success"
                            : node().status === "failed"
                              ? "danger"
                              : node().status === "running"
                                ? "primary"
                                : "neutral"
                        }
                      />
                      <ActionButton
                        variant="outline"
                        size="xs"
                        testID={"v2-canvas-resume-" + node().node_key}
                        disabled={resuming()}
                        loading={resuming()}
                        onPress={() => void resumeFromNode(node().node_key)}
                      >
                        {tr("从此步断点续跑", "Resume Here")}
                      </ActionButton>
                    </View>
                    <If when={resumeMsg()}>
                      <Text style={text(11.5, 520, t().primary)}>{resumeMsg()}</Text>
                    </If>
                    <If
                      when={selectedRunArtifacts().length > 0}
                      else={
                        <Text style={muted(12)}>
                          {node().output_md
                            ? node().output_md.slice(0, 260)
                            : tr("该步骤尚未产出结构化产物。", "No structured artifact recorded for this step yet.")}
                        </Text>
                      }
                    >
                      <Each of={selectedRunArtifacts()} key={(a) => a.id}>
                        {(art) => (
                          <View style={{ gap: 5 }}>
                            <View style={{ ...row, gap: 6, alignItems: "center" }}>
                              <MetricPill label={`#${art().attempt}`} mono />
                              <MetricPill
                                label={verdictLabel(art().verdict)}
                                tone={art().verdict === "pass" ? "success" : art().verdict === "fail" ? "danger" : "warning"}
                              />
                              <If when={art().changed_files.length > 0}>
                                <Text style={{ ...muted(11), ...tabular }}>
                                  {tr(`${art().changed_files.length} 个文件`, `${art().changed_files.length} file(s)`)}
                                </Text>
                              </If>
                            </View>
                            <If when={art().summary_md}>
                              <TextView
                                markdown={art().summary_md}
                                selectable
                                options={markdownOptions()}
                                styles={markdownStyles()}
                              />
                            </If>
                            <If when={art().stderr_tail}>
                              <View style={{ padding: 8, borderRadius: radii.inner, backgroundColor: t().paper }}>
                                <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().warning }}>
                                  {art().stderr_tail}
                                </Text>
                              </View>
                            </If>
                          </View>
                        )}
                      </Each>
                    </If>
                  </View>
                )}
              </If>
            </Scroll>
          </View>
        </View>
      </If>
    </View>
  );
}
