import {
  Badge,
  Button as ActionButton,
  Field,
  FieldLabel,
  Input,
  Select,
  Switch,
} from "nsh-longbridge";
import { TextView } from "nsh/base";
import {
  Canvas,
  PanResponder,
  Scroll,
  Text,
  View,
  batch,
  computed,
  effect,
  linkedSignal,
  signal,
  untracked,
} from "nsh";
import type {
  LivingPlanDraft,
  LivingPlanStep,
  NodeArtifact,
  NodeKind,
  PlanInlineComment,
  RunNode,
  SubRunDelegateRecord,
  WorkflowRecord,
  WorkflowTemplate,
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
  applyCanvasLink,
  CANVAS_NODE_H,
  CANVAS_NODE_W,
  computeGraphBounds,
  computeMinimapProjection,
  computeSpatialLayout,
  createBlankCanvasDraft,
  hitTestNodeAtPoint,
  portAnchors,
  workflowDraft,
  type CanvasOrientation,
  type Point,
  type PortLinkKind,
} from "./canvasLogic";
import { createWorkflowEditor } from "./workflowEditor";
import {
  LivingPlanSourcePanel,
  WorkflowStepPanel,
} from "./livingPlan";
import {
  v2ActiveWorkspaceId,
  v2EnsureThread,
  v2NodeArtifactsForRun,
  v2RunDagBorrow,
  v2RunDagResumeAfterChat,
  v2RunDagRework,
  v2RunNodesForRun,
  v2RunPlanCommentAdd,
  v2RunPlanCommentsList,
  v2SubrunsForThread,
  v2ThreadUuidForSession,
  v2WorkflowDelete,
  v2WorkflowList,
  v2WorkflowPlanFromPrompt,
  v2WorkflowResumeFromNode,
  v2WorkflowRpiTemplate,
  v2WorkflowSave,
  v2WorkflowTemplates,
  v2WorkflowValidate,
  v2WorkspaceForPath,
} from "./v2Bridge";

interface CanvasNodeItem {
  id: string;
  label: string;
  kind: NodeKind;
  agentId: string | null;
  deps: string[];
  onFailTarget: string | null;
  readOnly: boolean;
  status: RunNode["status"] | "draft";
  prompt: string | null;
  command: string | null;
  gatePrompt: string | null;
  exitCode: number | null;
  subrunCount: number;
}

interface WireDragState {
  fromId: string;
  kind: PortLinkKind;
  startPt: Point;
  curPt: Point;
  hoverTargetId: string | null;
}

const MINIMAP_W = 140;
const MINIMAP_H = 88;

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
    case "interrupted":
      return tr("已中断", "Interrupted");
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

function statusColor(status: CanvasNodeItem["status"]): string {
  if (status === "failed") return t().danger;
  if (status === "succeeded") return t().success;
  if (status === "running") return t().primary;
  if (status === "waiting_approval" || status === "interrupted") return t().warning;
  return t().muted;
}

// ---------------------------------------------------------------------------
// Canvas Studio Launchpad (Zero Empty-Canvas Dead End!)
// ---------------------------------------------------------------------------

function CanvasStudioLaunchpad(p: {
  c: Client;
  onOpenDraft: (draft: LivingPlanDraft) => void;
}) {
  const { c } = p;
  const promptInput = signal("");
  const planning = signal(false);
  const loadingTemplates = signal(true);
  const savedWorkflows = signal<WorkflowRecord[]>([]);
  const templates = signal<WorkflowTemplate[]>([]);
  const statusMsg = signal("");

  const currentWsId = () =>
    v2WorkspaceForPath(c.cwd())?.id ?? v2ActiveWorkspaceId() ?? undefined;

  async function refreshLibrary() {
    loadingTemplates.set(true);
    try {
      const [wfList, tplList] = await Promise.all([
        v2WorkflowList().catch(() => [] as WorkflowRecord[]),
        v2WorkflowTemplates(currentWsId()).catch(() => [] as WorkflowTemplate[]),
      ]);
      savedWorkflows.set(wfList);
      templates.set(tplList);
    } finally {
      loadingTemplates.set(false);
    }
  }

  queueMicrotask(() => void refreshLibrary());

  async function openRpiTemplate() {
    if (planning()) return;
    planning.set(true);
    statusMsg.set("");
    try {
      const taskText = promptInput().trim() || c.current()?.title || tr("调研、规划与实现", "Research, plan, and implement");
      const res = await v2WorkflowRpiTemplate(taskText);
      await openYamlOnCanvas(tr("RPI 三段工作流", "RPI Three-Stage Flow"), res.yaml_source);
    } catch (e) {
      statusMsg.set((e as Error).message);
    } finally {
      planning.set(false);
    }
  }

  function openBlankCanvas() {
    const tid = v2ThreadUuidForSession(c.sid()) || "";
    const draft = createBlankCanvasDraft(
      tid,
      c.target(),
      tr("自定义多代理工作流", "Custom Multi-Agent Flow"),
      tr("只读调研与方案设计", "Read-only research & plan"),
      tr("实现与本地验证", "Implement & verify"),
    );
    p.onOpenDraft(draft);
  }

  async function generateFromPrompt() {
    const textVal = promptInput().trim();
    if (!textVal || planning()) return;
    planning.set(true);
    statusMsg.set("");
    try {
      let tid = v2ThreadUuidForSession(c.sid());
      if (!tid) {
        const created = await v2EnsureThread(c.cwd(), textVal.slice(0, 48));
        tid = created.threadId;
        c.switchTo(created.sessionNum);
      }
      const draft = await v2WorkflowPlanFromPrompt({
        thread_id: tid,
        prompt: textVal,
      });
      promptInput.set("");
      p.onOpenDraft(draft);
    } catch (e) {
      statusMsg.set((e as Error).message);
    } finally {
      planning.set(false);
    }
  }

  async function openYamlOnCanvas(name: string, yaml: string) {
    const workspace = currentWsId();
    const session = c.sid();
    const initial = c.activeLivingPlan();
    try {
      const { parsed } = await v2WorkflowValidate(yaml, workspace);
      if (session !== c.sid() || workspace !== currentWsId() || initial !== c.activeLivingPlan()) return;
      if (parsed) {
        p.onOpenDraft(workflowDraft({
          id: `canvas_${Date.now()}`,
          thread_id: v2ThreadUuidForSession(session) ?? "",
          created_at: Date.now(),
        }, parsed, yaml));
      } else {
        statusMsg.set(tr(`无法解析工作流「${name}」的 YAML 结构。`, `Could not parse YAML for "${name}".`));
      }
    } catch (e) {
      statusMsg.set((e as Error).message);
    }
  }

  async function removeSavedWorkflow(id: string) {
    try {
      await v2WorkflowDelete(id);
      savedWorkflows.update((list) => list.filter((w) => w.id !== id));
    } catch (e) {
      statusMsg.set((e as Error).message);
    }
  }

  return (
    <Scroll
      testID="canvas-studio-launchpad"
      style={{ flex: 1, minHeight: 0, backgroundColor: t().paper }}
      contentStyle={{ paddingHorizontal: 18, paddingVertical: 18, gap: 18 }}
    >
      {/* Header */}
      <View style={{ gap: 4 }}>
        <View style={{ ...row, gap: 8, alignItems: "center" }}>
          <Icon name="workflow" size={16} color={t().primary} />
          <Text style={text(15, 600, t().ink)}>
            {tr("可视化多代理编排画布", "Visual Orchestration Canvas")}
          </Text>
        </View>
        <Text style={{ ...muted(12.5), lineHeight: 19 }}>
          {tr(
            "拖拽节点、端口连线、配置失败自愈回环，或直接从 RPI 模板与自然语言生成可运行的 DAG 工作流。",
            "Drag nodes, wire ports, attach self-healing loops, or generate a live DAG from RPI templates or natural language.",
          )}
        </Text>
      </View>

      {/* AI Prompt to DAG Bar */}
      <View style={{ gap: 8 }}>
        <View style={{ ...row, gap: 8, alignItems: "center" }}>
          <View style={{ flex: 1 }}>
            <Input
              size="md"
              testID="canvas-launchpad-prompt"
              accessibilityLabel={tr("自然语言生成工作流画布", "Generate workflow canvas from prompt")}
              placeholder={tr(
                "描述多步任务，自动生成可拖拽编排的 DAG 画布…",
                "Describe a multi-step task to generate a draggable DAG canvas…",
              )}
              value={promptInput()}
              onChange={({ value }) => promptInput.set(value)}
              onSubmit={() => void generateFromPrompt()}
            />
          </View>
          <ActionButton
            variant="default"
            size="md"
            testID="canvas-launchpad-plan-btn"
            disabled={planning() || !promptInput().trim()}
            loading={planning()}
            onPress={() => void generateFromPrompt()}
          >
            {tr("生成画布", "Generate")}
          </ActionButton>
        </View>

        <View style={{ ...row, gap: 8, flexWrap: "wrap" }}>
          <ActionButton
            variant="outline"
            size="sm"
            testID="canvas-start-rpi"
            disabled={planning()}
            onPress={() => void openRpiTemplate()}
            style={[actionLayout.row, { ...row, gap: 6, paddingHorizontal: 12 }]}
          >
            <Icon name="sparkles" size={13} color={t().primary} />
            <Text style={text(12.5, 540, t().ink)}>
              {tr("RPI 三段流模板（调研 → 规划 → 实现）", "RPI Template (Research → Plan → Implement)")}
            </Text>
          </ActionButton>
          <ActionButton
            variant="outline"
            size="sm"
            testID="canvas-start-blank"
            onPress={openBlankCanvas}
            style={[actionLayout.row, { ...row, gap: 6, paddingHorizontal: 12 }]}
          >
            <Icon name="plus" size={13} color={t().muted} />
            <Text style={text(12.5, 520, t().ink)}>
              {tr("新建空白画布", "Blank Canvas")}
            </Text>
          </ActionButton>
        </View>

        <If when={statusMsg()}>
          <Text style={text(12, 500, t().warning)}>{statusMsg()}</Text>
        </If>
      </View>

      {/* Saved Workflows */}
      <View style={{ gap: 8, paddingTop: 14, borderTopWidth: 1, borderColor: t().line }}>
        <View style={{ ...row, gap: 8, alignItems: "center" }}>
          <Text style={muted(11.5, 600)}>
            {tr(`已保存工作流 (${savedWorkflows().length})`, `SAVED WORKFLOWS (${savedWorkflows().length})`)}
          </Text>
          <View style={{ flex: 1 }} />
          <IconButton
            id="canvas-refresh-library"
            icon="rotate_ccw"
            size={12.5}
            label={tr("刷新模板库", "Refresh library")}
            action={() => void refreshLibrary()}
          />
        </View>
        <If
          when={savedWorkflows().length > 0}
          else={
            <Text style={muted(12)}>
              {loadingTemplates()
                ? tr("正在加载工作流模板库…", "Loading workflow library…")
                : tr("尚未保存自定义工作流；在画布编排后可随时一键存入模板库复用。", "No saved workflows yet. Save any canvas draft to reuse it anytime.")}
            </Text>
          }
        >
          <View style={{ borderTopWidth: 1, borderColor: t().line }}>
            <Each of={savedWorkflows()} key={(w) => w.id}>
              {(wf) => (
                <View
                  testID={"canvas-saved-wf-" + wf().id}
                  style={{
                    ...row,
                    gap: 10,
                    paddingVertical: 10,
                    borderBottomWidth: 1,
                    borderColor: t().line,
                    alignItems: "center",
                  }}
                >
                  <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                    <View style={{ ...row, gap: 6, alignItems: "center" }}>
                      <Text style={{ ...text(13, 560, t().ink), numberOfLines: 1 }}>{wf().name}</Text>
                      <If when={wf().schedule_cron}>
                        <Badge variant="secondary">{wf().schedule_cron!}</Badge>
                      </If>
                    </View>
                    <If when={wf().description}>
                      <Text style={{ ...muted(11.5), numberOfLines: 1 }}>{wf().description}</Text>
                    </If>
                  </View>
                  <ActionButton
                    variant="outline"
                    size="xs"
                    testID={"canvas-open-saved-" + wf().id}
                    onPress={() => void openYamlOnCanvas(wf().name, wf().yaml_source)}
                  >
                    {tr("画布打开", "Open")}
                  </ActionButton>
                  <IconButton
                    id={"canvas-delete-saved-" + wf().id}
                    icon="x"
                    size={13}
                    label={tr("删除工作流", "Delete workflow")}
                    action={() => void removeSavedWorkflow(wf().id)}
                  />
                </View>
              )}
            </Each>
          </View>
        </If>
      </View>

      {/* Built-in & Workspace Templates */}
      <If when={templates().length > 0}>
        <View style={{ gap: 8, paddingTop: 14, borderTopWidth: 1, borderColor: t().line }}>
          <Text style={muted(11.5, 600)}>
            {tr(`内置与仓库模板 (${templates().length})`, `TEMPLATES (${templates().length})`)}
          </Text>
          <View style={{ borderTopWidth: 1, borderColor: t().line }}>
            <Each of={templates()} key={(tpl) => tpl.id}>
              {(tpl) => (
                <View
                  testID={"canvas-tpl-" + tpl().id}
                  style={{
                    ...row,
                    gap: 10,
                    paddingVertical: 10,
                    borderBottomWidth: 1,
                    borderColor: t().line,
                    alignItems: "center",
                  }}
                >
                  <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                    <View style={{ ...row, gap: 6, alignItems: "center" }}>
                      <Text style={{ ...text(13, 540, t().ink), numberOfLines: 1 }}>{tpl().name}</Text>
                      <Text style={muted(11)}>
                        {tpl().source === "repo" ? tr("仓库", "Repo") : tr("内置", "Built-in")}
                      </Text>
                    </View>
                    <If when={tpl().description}>
                      <Text style={{ ...muted(11.5), numberOfLines: 1 }}>{tpl().description}</Text>
                    </If>
                  </View>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID={"canvas-open-tpl-" + tpl().id}
                    onPress={() => void openYamlOnCanvas(tpl().name, tpl().yaml_source)}
                  >
                    {tr("加载到画布", "Load")}
                  </ActionButton>
                </View>
              )}
            </Each>
          </View>
        </View>
      </If>
    </Scroll>
  );
}

// ---------------------------------------------------------------------------
// Spatial Node Card with Direct Output & Self-Heal Port Drag Handles
// ---------------------------------------------------------------------------

function CanvasNodeCard(p: {
  item: CanvasNodeItem;
  pos: Point;
  zoom: number;
  orientation: CanvasOrientation;
  editable: boolean;
  selected: boolean;
  linkSource: boolean;
  dropTarget: boolean;
  linkingMode: boolean;
  onSelect: () => void;
  onMove: (dx: number, dy: number) => void;
  onMoveEnd: () => void;
  onPortDragStart: (kind: PortLinkKind) => void;
  onPortDragMove: (kind: PortLinkKind, dx: number, dy: number) => void;
  onPortDragEnd: (kind: PortLinkKind) => void;
}) {
  const z = () => p.zoom;
  const w = () => CANVAS_NODE_W * z();
  const h = () => CANVAS_NODE_H * z();
  const tone = () => statusColor(p.item.status);
  const portSize = () => Math.max(11, Math.min(16, 13 * z()));

  const pan = PanResponder.create({
    onMoveShouldSetPanResponder: (_, e) => !p.linkingMode && Math.abs(e.dx) + Math.abs(e.dy) > 4,
    onPanResponderMove: (_, e) => p.onMove(e.dx / z(), e.dy / z()),
    onPanResponderRelease: () => p.onMoveEnd(),
    onPanResponderTerminate: () => p.onMoveEnd(),
  });

  const depPortPan = PanResponder.create({
    onStartShouldSetPanResponder: () => p.editable,
    onMoveShouldSetPanResponder: () => p.editable,
    onPanResponderGrant: () => p.onPortDragStart("dep"),
    onPanResponderMove: (_, e) => p.onPortDragMove("dep", e.dx, e.dy),
    onPanResponderRelease: () => p.onPortDragEnd("dep"),
    onPanResponderTerminate: () => p.onPortDragEnd("dep"),
  });

  const healPortPan = PanResponder.create({
    onStartShouldSetPanResponder: () => p.editable,
    onMoveShouldSetPanResponder: () => p.editable,
    onPanResponderGrant: () => p.onPortDragStart("on_fail"),
    onPanResponderMove: (_, e) => p.onPortDragMove("on_fail", e.dx, e.dy),
    onPanResponderRelease: () => p.onPortDragEnd("on_fail"),
    onPanResponderTerminate: () => p.onPortDragEnd("on_fail"),
  });

  const borderCol = () => {
    if (p.dropTarget) return t().primary;
    if (p.linkSource) return t().warning;
    if (p.selected) return t().primary;
    if (p.item.status === "running") return t().primary;
    if (p.item.status === "failed") return t().danger + "88";
    if (p.item.status === "succeeded") return t().success + "66";
    return t().border;
  };

  return (
    <View
      style={{
        position: "absolute",
        left: p.pos.x,
        top: p.pos.y,
        width: w(),
        height: h(),
        overflow: "visible",
      }}
    >
      {/* Main Draggable Node Card */}
      <View {...pan.panHandlers} role="button"
        testID={"v2-canvas-node-" + p.item.id}
        accessibilityLabel={`${p.item.label} · ${kindLabel(p.item.kind)} · ${statusLabel(p.item.status)}`}
        accessibilityState={{ selected: p.selected }}
        focusVisibleStyle={ring()}
        onPress={p.onSelect}
        style={{
          width: w(),
          height: h(),
          padding: Math.max(7, 10 * z()),
          gap: Math.max(3, 5 * z()),
          borderRadius: Math.max(8, design.radius.sheet * z()),
          borderWidth: p.dropTarget || p.selected || p.linkSource || p.item.status === "running" ? 1.8 : 1,
          borderColor: borderCol(),
          backgroundColor: p.dropTarget ? t().primary + "12" : p.selected ? t().faint : t().raised,
          boxShadow: p.dropTarget || p.selected || p.item.status === "running" ? t().focusShadow : t().shadow,
          overflow: "hidden",
        }}
        hoverStyle={{ borderColor: t().primary }}
      >
        {/* Top Row: Agent/Kind Mark + Title + ReadOnly + Status */}
        <View style={{ ...row, gap: Math.max(4, 6 * z()), alignItems: "center" }}>
          <If
            when={p.item.agentId && (p.item.kind === "agent" || p.item.kind === "discuss" || p.item.kind === "compare")}
            else={<Icon name={kindIcon(p.item.kind)} size={Math.max(11, 14 * z())} color={tone()} />}
          >
            <AgentMark id={p.item.agentId!} size={Math.max(12, 15 * z())} />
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
          <If when={p.item.readOnly}>
            <Icon name="shield_check" size={Math.max(10, 12 * z())} color={t().muted} />
          </If>
          <If
            when={p.item.status === "running"}
            else={
              <View
                style={{
                  width: Math.max(5, 7 * z()),
                  height: Math.max(5, 7 * z()),
                  borderRadius: radii.round,
                  backgroundColor: tone(),
                }}
              />
            }
          >
            <MiniLevels active color={t().primary} />
          </If>
        </View>

        {/* Middle Row: Kind + Agent / Command + Heal / Sub-Agent badges */}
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
          <If when={p.item.subrunCount > 0}>
            <Text style={{ ...text(Math.max(9, 10 * z()), 600, t().primary), ...tabular }}>
              ×{p.item.subrunCount}
            </Text>
          </If>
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

      {/* Tactile Input Port Indicator (Draft Mode) */}
      <If when={p.editable}>
        <View
          style={{
            position: "absolute",
            left: p.orientation === "TB" ? w() / 2 - portSize() / 2 : -portSize() / 2,
            top: p.orientation === "TB" ? -portSize() / 2 : h() / 2 - portSize() / 2,
            width: portSize(),
            height: portSize(),
            borderRadius: radii.round,
            borderWidth: 1.5,
            borderColor: p.dropTarget ? t().primary : t().border,
            backgroundColor: p.dropTarget ? t().primary : t().paper,
          }}
        />
      </If>

      {/* Tactile Output Port Drag Handle (Wire Normal Dependency) */}
      <If when={p.editable}>
        <View
          {...depPortPan.panHandlers}
          testID={"v2-port-out-" + p.item.id}
          accessibilityLabel={tr(`从 ${p.item.label} 拖拽连线`, `Drag dependency wire from ${p.item.label}`)}
          tooltip={tr("按住拖拽到目标节点建立依赖连线", "Drag to another node to connect dependency")}
          style={{
            position: "absolute",
            left: p.orientation === "TB" ? w() / 2 - portSize() / 2 : w() - portSize() / 2,
            top: p.orientation === "TB" ? h() - portSize() / 2 : h() / 2 - portSize() / 2,
            width: portSize(),
            height: portSize(),
            borderRadius: radii.round,
            borderWidth: 2,
            borderColor: t().primary,
            backgroundColor: p.selected ? t().primary : t().raised,
            cursor: "grab",
          }}
          hoverStyle={{ backgroundColor: t().primary }}
        />
      </If>

      {/* Tactile Self-Heal Port Drag Handle (Wire Amber Dashed `on_fail_target` Loop) */}
      <If when={p.editable}>
        <View
          {...healPortPan.panHandlers}
          testID={"v2-port-heal-" + p.item.id}
          accessibilityLabel={tr(`从 ${p.item.label} 拖拽自愈回环`, `Drag self-heal loop from ${p.item.label}`)}
          tooltip={tr("按住拖拽设置失败自动自愈目标（on_fail）", "Drag to set automatic on_fail retry target")}
          style={{
            position: "absolute",
            left: p.orientation === "TB" ? w() - portSize() / 2 : w() / 2 - portSize() / 2,
            top: p.orientation === "TB" ? h() / 2 - portSize() / 2 : h() - portSize() / 2,
            width: portSize(),
            height: portSize(),
            borderRadius: radii.round,
            borderWidth: 1.5,
            borderColor: t().warning,
            backgroundColor: p.item.onFailTarget ? t().warning : t().raised,
            cursor: "grab",
          }}
          hoverStyle={{ backgroundColor: t().warning }}
        />
      </If>
    </View>
  );
}

// ---------------------------------------------------------------------------
// True Spatial Multi-Agent Orchestration Canvas (`GraphCanvasV2`)
// ---------------------------------------------------------------------------

export function GraphCanvasV2(p: { c: Client }) {
  const { c } = p;
  const viewMode = signal<"canvas" | "source">("canvas");
  const orientation = signal<CanvasOrientation>("TB");
  const showMinimap = signal(true);
  const drawerOpen = signal(true);
  const followActive = signal(false);

  const viewportW = signal(460);
  const viewportH = signal(440);
  const scale = signal(0);
  const offset = signal<Point>({ x: 0, y: 0 });
  const drag = signal<{ id: string; dx: number; dy: number }>({ id: "", dx: 0, dy: 0 });
  const customPositions = signal<Map<string, Point>>(new Map());
  const wireDrag = signal<WireDragState | null>(null);

  const linkingMode = signal<{ fromId: string; kind: PortLinkKind } | null>(null);
  const linkHint = signal("");
  const savingWf = signal(false);

  // Wave 3 Run-Mode controls
  const resuming = signal(false);
  const runActionMsg = signal("");
  const borrowedPath = signal("");
  const planComments = signal<PlanInlineComment[]>([]);
  const commentDraft = signal("");
  const commentBusy = signal(false);

  const runId = computed(() => c.activeWorkflowRunId());
  const draft = computed<LivingPlanDraft | null>(() => (runId() ? null : c.activeLivingPlan()));
  const isDraftMode = computed(() => !runId() && !!draft());
  const hasActiveGraph = computed(() => !!runId() || !!draft());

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
  const threadSubruns = computed<SubRunDelegateRecord[]>(() => {
    c.flowRevision();
    const tid = v2ThreadUuidForSession(c.sid());
    return tid ? v2SubrunsForThread(tid) : [];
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
    const rid = runId();
    if (rid && rn.length > 0) {
      const activeSubruns = threadSubruns().filter((sr) => sr.parent_run_id === rid).length;
      return rn.map((n) => ({
        id: n.node_key,
        label: n.label || n.node_key,
        kind: n.kind,
        agentId: n.agent_id ? (n.agent_id === "agy" ? "antigravity" : n.agent_id) : null,
        deps: n.deps ?? [],
        onFailTarget: null,
        readOnly: false,
        status: n.status,
        prompt: n.input_text,
        command: null,
        gatePrompt: null,
        exitCode: n.exit_code,
        subrunCount: n.status === "running" ? activeSubruns : 0,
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
      readOnly: !!s.read_only,
      status: "draft" as const,
      prompt: s.prompt ?? null,
      command: s.command ?? null,
      gatePrompt: s.gate_prompt ?? null,
      exitCode: null,
      subrunCount: 0,
    }));
  });

  const layout = computed(() =>
    computeSpatialLayout(canvasItems(), orientation(), customPositions()),
  );
  const bounds = computed(() => computeGraphBounds(layout()));

  const compactHud = computed(() => viewportW() < 560);
  const minimapW = computed(() => (compactHud() ? 104 : MINIMAP_W));
  const minimapH = computed(() => (compactHud() ? 66 : MINIMAP_H));

  const zoom = computed(() => {
    if (scale() > 0) return scale();
    const b = bounds();
    return Math.max(0.28, Math.min(1, (viewportW() - 56) / b.w, (viewportH() - 96) / b.h));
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

  const editor = createWorkflowEditor(c, draft);
  const { history, starting, validation, issues: validationIssues, errorCount: validationErrorCount } = editor;
  const validationWarningCount = computed(() => validationIssues().filter((i) => i.severity === "warning").length);

  // Hydrate Wave 3 inline plan comments for selected live RunNode
  const selectedRunNode = computed<RunNode | null>(() => {
    const sid = selectedId();
    return runNodes().find((n) => n.node_key === sid) ?? null;
  });

  effect(() => {
    const rid = runId();
    const node = selectedRunNode();
    if (!rid || !node) return;
    let alive = true;
    queueMicrotask(() => {
      void v2RunPlanCommentsList({ run_id: rid, node_id: node.id })
        .then((list) => {
          if (alive) planComments.set(list);
        })
        .catch(() => {});
    });
    return () => {
      alive = false;
    };
  });

  // Follow Active Node camera in Run Mode (async rAF, zero sync signal write in effect)
  effect(() => {
    if (!followActive() || !runId()) return;
    const activeNode = canvasItems().find((n) => n.status === "running");
    if (!activeNode) return;
    const posNode = layout().find((n) => n.id === activeNode.id);
    if (!posNode) return;
    const b = bounds();
    const z = zoom();
    const targetX = (b.x + b.w / 2 - posNode.x - CANVAS_NODE_W / 2) * z;
    const targetY = (b.y + b.h / 2 - posNode.y - CANVAS_NODE_H / 2) * z;
    const frame = requestAnimationFrame(() => {
      const prev = untracked(offset);
      if (Math.abs(prev.x - targetX) > 2 || Math.abs(prev.y - targetY) > 2) {
        offset.set({ x: targetX, y: targetY });
      }
    });
    return () => cancelAnimationFrame(frame);
  });

  function fitView() {
    batch(() => {
      followActive.set(false);
      scale.set(0);
      offset.set({ x: 0, y: 0 });
    });
  }

  function autoArrange() {
    customPositions.set(new Map());
    fitView();
  }

  function toggleOrientation() {
    orientation.update((o) => (o === "TB" ? "LR" : "TB"));
    customPositions.set(new Map());
    fitView();
  }

  function setZoom(nextRaw: number, anchorPoint?: Point) {
    const next = Math.max(0.24, Math.min(1.65, nextRaw));
    const ratio = next / zoom();
    const anchor = anchorPoint
      ? { x: anchorPoint.x - viewportW() / 2, y: anchorPoint.y - (viewportH() - 48) / 2 }
      : { x: 0, y: 0 };
    batch(() => {
      followActive.set(false);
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
      followActive.set(false);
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

  const commitDraftSteps = editor.updateSteps;

  function handleUndo() {
    if (editor.restore("undo")) linkHint.set(tr("已撤销上一步画布修改", "Undid last canvas edit"));
  }

  function handleRedo() {
    if (editor.restore("redo")) linkHint.set(tr("已重做画布修改", "Redid canvas edit"));
  }

  function addDraftNode(kind: NodeKind = "agent") {
    const cur = draft();
    if (!cur) return;
    let n = cur.steps.length + 1;
    while (cur.steps.some((s) => s.id === `${kind}_${n}`)) n += 1;
    const newId = `${kind}_${n}`;
    const parentId = selectedId() || cur.steps[cur.steps.length - 1]?.id;
    const defaultAgent = c.target() === "auto" ? "claude" : c.target() || "claude";
    const label =
      kind === "command"
        ? tr(`测试验证 ${n}`, `Verify ${n}`)
        : kind === "gate"
          ? tr(`人工审批 ${n}`, `Approval Gate ${n}`)
          : kind === "discuss"
            ? tr(`方案讨论 ${n}`, `Discuss ${n}`)
            : kind === "compare"
              ? tr(`并行对比 ${n}`, `Compare ${n}`)
              : tr(`执行步骤 ${n}`, `Agent Step ${n}`);
    commitDraftSteps([
      ...cur.steps,
      {
        id: newId,
        kind,
        label,
        deps: parentId ? [parentId] : [],
        agent_id: kind === "command" || kind === "gate" ? null : defaultAgent,
        prompt: kind === "command" || kind === "gate" ? null : label,
        command: kind === "command" ? "cargo test --workspace" : null,
        gate_prompt: kind === "gate" ? tr("确认上游产物无误后放行", "Approve upstream outputs to continue") : null,
        on_fail_target: null,
        read_only: kind === "discuss",
      },
    ]);
    selectedId.set(newId);
    customPositions.set(new Map());
    fitView();
  }

  function duplicateSelectedNode() {
    const cur = draft();
    const sel = selectedDraftStep();
    if (!cur || !sel) return;
    let n = cur.steps.length + 1;
    while (cur.steps.some((s) => s.id === `${sel.id}_${n}`)) n += 1;
    const copyId = `${sel.id}_${n}`;
    commitDraftSteps([
      ...cur.steps,
      {
        ...sel,
        id: copyId,
        label: `${sel.label} (${tr("副本", "Copy")})`,
        deps: sel.deps.slice(),
      },
    ]);
    selectedId.set(copyId);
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
    commitDraftSteps(nextSteps);
    selectedId.set(nextSteps[0]?.id || "");
  }

  function applyLinkBetween(fromId: string, toId: string, kind: PortLinkKind) {
    const cur = draft();
    if (!cur) return;
    const res = applyCanvasLink(cur.steps, fromId, toId, kind);
    if (res.action === "cycle_blocked") {
      linkHint.set(tr("不能连接：依赖边会形成循环（自愈请用琥珀色 ↺ 端口）", "Blocked: dependency cycle (use amber ↺ port for self-heal loops)"));
      return;
    }
    if (!res.changed) return;
    commitDraftSteps(res.steps);
    if (kind === "on_fail") {
      linkHint.set(
        res.action === "linked"
          ? tr(`已配置失败自愈回环：${fromId} ↺ ${toId}`, `Set self-heal loop: ${fromId} ↺ ${toId}`)
          : tr(`已移除自愈回环：${fromId}`, `Cleared self-heal loop on ${fromId}`),
      );
    } else {
      linkHint.set(
        res.action === "linked"
          ? tr(`已连接依赖：${fromId} → ${toId}`, `Linked ${fromId} → ${toId}`)
          : tr(`已断开依赖：${fromId} → ${toId}`, `Unlinked ${fromId} → ${toId}`),
      );
    }
  }

  function handleNodeSelect(nodeId: string) {
    const lm = linkingMode();
    if (isDraftMode() && lm) {
      if (lm.fromId !== nodeId) {
        applyLinkBetween(lm.fromId, nodeId, lm.kind);
      }
      linkingMode.set(null);
      return;
    }
    selectedId.set(nodeId);
    if (runId()) c.focusedWorkflowNodeKey.set(nodeId);
  }

  function toggleLinkMode(kind: PortLinkKind) {
    if (!isDraftMode()) return;
    const lm = linkingMode();
    if (lm && lm.kind === kind) {
      linkingMode.set(null);
      linkHint.set("");
      return;
    }
    const id = selectedId() || canvasItems()[0]?.id || "";
    if (!id) return;
    linkingMode.set({ fromId: id, kind });
    linkHint.set(
      kind === "on_fail"
        ? tr(`自愈连线模式：点击任意节点作为「${id}」失败时的回退修复目标`, `Self-heal mode: click target node when "${id}" fails`)
        : tr(`依赖连线模式：点击下游节点以连接或断开来自「${id}」的依赖`, `Link mode: click downstream node to toggle dep from "${id}"`),
    );
  }

  function handlePortDragStart(fromId: string, kind: PortLinkKind) {
    const pos = screenPoints().get(fromId);
    if (!pos) return;
    const anchors = portAnchors(pos, zoom(), orientation());
    const startPt = kind === "on_fail" ? anchors.healOut : anchors.output;
    wireDrag.set({
      fromId,
      kind,
      startPt,
      curPt: startPt,
      hoverTargetId: null,
    });
  }

  function handlePortDragMove(fromId: string, kind: PortLinkKind, dx: number, dy: number) {
    const cur = wireDrag();
    if (!cur || cur.fromId !== fromId || cur.kind !== kind) return;
    const curPt = { x: cur.startPt.x + dx, y: cur.startPt.y + dy };
    const hoverTargetId = hitTestNodeAtPoint(screenPoints(), zoom(), curPt, fromId, 16);
    wireDrag.set({ ...cur, curPt, hoverTargetId });
  }

  function handlePortDragEnd(fromId: string, kind: PortLinkKind) {
    const cur = wireDrag();
    wireDrag.set(null);
    if (!cur || cur.fromId !== fromId || cur.kind !== kind) return;
    if (cur.hoverTargetId) {
      applyLinkBetween(fromId, cur.hoverTargetId, kind);
    }
  }

  function updateSelectedDraftStep(patch: Partial<LivingPlanStep>) {
    const cur = draft();
    const sid = selectedId();
    if (!cur || !sid) return;
    commitDraftSteps(cur.steps.map((s) => (s.id === sid ? { ...s, ...patch } : s)));
  }

  async function saveDraftToLibrary() {
    const cur = draft();
    if (!cur || savingWf() || !editor.canRun()) return;
    savingWf.set(true);
    try {
      const wsId = v2WorkspaceForPath(c.cwd())?.id ?? v2ActiveWorkspaceId() ?? null;
      const saved = await v2WorkflowSave({
        workspace_id: wsId,
        yaml_source: cur.yaml_source,
      });
      linkHint.set(tr(`已保存模板「${saved.name}」到工作流库`, `Saved "${saved.name}" to workflow library`));
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      savingWf.set(false);
    }
  }

  // Wave 3 Run-Mode Handlers
  async function resumeFromNode(nodeKey: string) {
    const rid = runId();
    if (!rid || !nodeKey || resuming()) return;
    resuming.set(true);
    runActionMsg.set("");
    try {
      await v2WorkflowResumeFromNode({ run_id: rid, from_node_key: nodeKey });
      runActionMsg.set(tr(`已从「${nodeKey}」断点续跑`, `Resumed from "${nodeKey}"`));
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      runActionMsg.set((e as Error).message);
    } finally {
      resuming.set(false);
    }
  }

  async function reworkFromNode(nodeKey: string) {
    const rid = runId();
    if (!rid || !nodeKey || resuming()) return;
    resuming.set(true);
    runActionMsg.set("");
    try {
      await v2RunDagRework({
        run_id: rid,
        target_node_key: nodeKey,
        rollback_workspace: true,
      });
      runActionMsg.set(
        tr(
          `已回滚快照并退回「${nodeKey}」返工（已自动带入行内评注）`,
          `Rolled back snapshot and reworking "${nodeKey}" with inline comments`,
        ),
      );
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      runActionMsg.set((e as Error).message);
    } finally {
      resuming.set(false);
    }
  }

  async function borrowForChat(nodeKey: string) {
    const rid = runId();
    if (!rid || resuming()) return;
    resuming.set(true);
    runActionMsg.set("");
    try {
      const res = await v2RunDagBorrow({ run_id: rid, node_key: nodeKey });
      borrowedPath.set(res.worktree_path || "active");
      runActionMsg.set(
        tr("已借用工作区进入对话排查；修完后点击「归还并续跑 DAG」", "Borrowed worktree for chat; click Resume DAG when done"),
      );
    } catch (e) {
      runActionMsg.set((e as Error).message);
    } finally {
      resuming.set(false);
    }
  }

  async function resumeAfterChat(nodeKey: string) {
    const rid = runId();
    if (!rid || !nodeKey || resuming()) return;
    resuming.set(true);
    runActionMsg.set("");
    try {
      await v2RunDagResumeAfterChat({ run_id: rid, from_node_key: nodeKey });
      borrowedPath.set("");
      runActionMsg.set(tr(`已归还工作区并从「${nodeKey}」续跑 DAG`, `Returned worktree & resumed DAG from "${nodeKey}"`));
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      runActionMsg.set((e as Error).message);
    } finally {
      resuming.set(false);
    }
  }

  async function addInlineComment(nodeId: string) {
    const rid = runId();
    const body = commentDraft().trim();
    if (!rid || !body || commentBusy()) return;
    commentBusy.set(true);
    try {
      const created = await v2RunPlanCommentAdd({
        run_id: rid,
        node_id: nodeId,
        line: 1,
        comment: body,
      });
      planComments.update((prev) => [...prev, created]);
      commentDraft.set("");
    } catch (e) {
      runActionMsg.set((e as Error).message);
    } finally {
      commentBusy.set(false);
    }
  }

  const selectedDraftStep = computed<LivingPlanStep | null>(() => {
    const dr = draft();
    const sid = selectedId();
    return dr?.steps.find((s) => s.id === sid) ?? null;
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

  function jumpToMinimapPoint(localX: number, localY: number) {
    const b = bounds();
    const proj = computeMinimapProjection(
      layout(),
      b,
      viewportW(),
      viewportH(),
      zoom(),
      offset(),
      minimapW(),
      minimapH(),
    );
    const worldX = b.x + (localX - proj.originX) / proj.scale;
    const worldY = b.y + (localY - proj.originY) / proj.scale;
    const z = zoom();
    followActive.set(false);
    offset.set({
      x: (b.x + b.w / 2 - worldX) * z,
      y: (b.y + b.h / 2 - worldY) * z,
    });
  }

  const minimapPan = PanResponder.create({
    onStartShouldSetPanResponder: () => true,
    onMoveShouldSetPanResponder: () => true,
    onPanResponderGrant: (e) => {
      const ev = e as unknown as { locationX?: number; locationY?: number };
      if (typeof ev.locationX === "number" && typeof ev.locationY === "number") {
        jumpToMinimapPoint(ev.locationX, ev.locationY);
      } else {
        fitView();
      }
    },
    onPanResponderMove: (e) => {
      const ev = e as unknown as { locationX?: number; locationY?: number };
      if (typeof ev.locationX === "number" && typeof ev.locationY === "number") {
        jumpToMinimapPoint(ev.locationX, ev.locationY);
      }
    },
  });

  return (
    <If
      when={hasActiveGraph()}
      else={
        <CanvasStudioLaunchpad
          c={c}
          onOpenDraft={(nextDraft) => {
            customPositions.set(new Map());
            c.activeWorkflowRunId.set("");
            c.activeLivingPlan.set(nextDraft);
            fitView();
          }}
        />
      }
    >
      <View testID="graph-canvas-v2" style={{ flex: 1, minHeight: 0 }}>
        {/* Sub-header: Studio Back + Title + Rust Validation Pill + Canvas/Source + Save/Run */}
        <View
          style={{
            ...row,
            gap: 6,
            paddingHorizontal: 10,
            paddingVertical: 7,
            borderBottomWidth: 1,
            borderColor: t().line,
            backgroundColor: t().fill,
            alignItems: "center",
          }}
        >
          <IconButton
            id="v2-canvas-studio-back"
            icon="chevron_left"
            size={13}
            label={tr("返回模板库", "Back to Canvas Studio")}
            action={() => {
              c.activeLivingPlan.set(null);
              c.activeWorkflowRunId.set("");
            }}
          />
          <Icon name="workflow" size={14} color={t().primary} />
          <Text style={{ ...text(12.5, 600, t().ink), flex: 1, numberOfLines: 1 }}>{headerTitle()}</Text>

          <If when={isDraftMode() && validation()}>
            <View
              testID="canvas-validation-pill"
              tooltip={
                validationIssues().length === 0 && !validationErrorCount()
                  ? tr("Rust DAG 静态校验通过（无环、安全策略合规）", "DAG validated by Rust engine (acyclic & policy compliant)")
                  : validationIssues().map((i) => i.detail).join("\n")
              }
              style={{
                ...row,
                gap: 4,
                paddingHorizontal: 7,
                height: 22,
                borderRadius: radii.tag,
                backgroundColor:
                  validationErrorCount() > 0
                    ? t().danger + "18"
                    : validationWarningCount() > 0
                      ? t().warning + "1C"
                      : t().success + "16",
                alignItems: "center",
              }}
            >
              <View
                style={{
                  width: 6,
                  height: 6,
                  borderRadius: radii.round,
                  backgroundColor:
                    validationErrorCount() > 0
                      ? t().danger
                      : validationWarningCount() > 0
                        ? t().warning
                        : t().success,
                }}
              />
              <Text
                style={text(
                  11,
                  560,
                  validationErrorCount() > 0
                    ? t().danger
                    : validationWarningCount() > 0
                      ? t().warning
                      : t().success,
                )}
              >
                {validationErrorCount() > 0
                  ? tr(`${validationErrorCount()} 项错误`, `${validationErrorCount()} ${validationErrorCount() === 1 ? "error" : "errors"}`)
                  : validationWarningCount() > 0
                    ? tr(`${validationWarningCount()} 项安全告警`, `${validationWarningCount()} ${validationWarningCount() === 1 ? "warning" : "warnings"}`)
                    : tr("DAG 合法", "Valid DAG")}
              </Text>
            </View>
          </If>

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
              disabled={editor.dirty()}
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
                {tr("画布", "Canvas")}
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
                {isDraftMode() ? tr("YAML", "YAML") : tr("清单", "Steps")}
              </Text>
            </ActionButton>
          </View>

          <If when={isDraftMode()}>
            <ActionButton
              variant="outline"
              size="xs"
              testID="v2-canvas-save-wf"
              disabled={savingWf() || !editor.canRun()}
              loading={savingWf()}
              onPress={() => void saveDraftToLibrary()}
            >
              {tr("存模板", "Save")}
            </ActionButton>
            <ActionButton
              variant="default"
              size="xs"
              testID="canvas-confirm-run"
              disabled={starting() || !editor.canRun()}
              loading={starting()}
              onPress={() => void editor.run()}
            >
              {tr("运行", "Run")}
            </ActionButton>
          </If>
        </View>

        <If when={editor.status()}>
          <View style={{ ...row, gap: 8, paddingHorizontal: 12, paddingVertical: 6 }}>
            <Text style={text(12, 500, editor.failed() ? t().danger : t().muted)}>{editor.status()}</Text>
            <If when={editor.failed()}>
              <ActionButton size="xs" variant="outline" testID="canvas-validation-retry" onPress={editor.retry}>
                {tr("重试", "Retry")}
              </ActionButton>
            </If>
          </View>
        </If>
        {/* Phase 3: Static Safety Validation Strip with 1-Click InsertGateBefore Quick Fix */}
        <If when={isDraftMode() && validationIssues().length > 0}>
          <View
            testID="canvas-validation-strip"
            style={{
              gap: 6,
              paddingHorizontal: 12,
              paddingVertical: 8,
              borderBottomWidth: 1,
              borderColor: t().line,
              backgroundColor: validationErrorCount() > 0 ? t().danger + "0E" : t().warning + "10",
            }}
          >
            <Each of={validationIssues()} key={(iss, i) => `${iss.severity}-${iss.node_id ?? ""}-${i}`}>
              {(iss) => (
                <View style={{ ...row, gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                  <Icon
                    name="circle_alert"
                    size={13}
                    color={iss().severity === "error" ? t().danger : t().warning}
                  />
                  <Text
                    style={{
                      ...text(11.5, 500, iss().severity === "error" ? t().danger : t().ink),
                      flex: 1,
                      minWidth: 160,
                    }}
                  >
                    {iss().severity === "error" ? tr("错误 · ", "Error · ") : tr("警告 · ", "Warning · ")}{iss().detail}
                  </Text>
                  <If when={iss().suggested_fix?.kind === "insert_gate_before"}>
                    <ActionButton
                      variant="outline"
                      size="xs"
                      testID={"canvas-fix-gate-" + iss().suggested_fix!.node_id}
                      disabled={editor.dirty() || starting()}
                      onPress={() => {
                        const id = editor.insertGate(iss());
                        if (id) {
                          selectedId.set(id);
                          fitView();
                        }
                      }}
                    >
                      {tr("+ 插入人工确认 Gate", "+ Insert Gate")}
                    </ActionButton>
                  </If>
                </View>
              )}
            </Each>
          </View>
        </If>

        {/* Switch between Spatial Canvas and YAML / Steps Inspector */}
        <If
          when={viewMode() === "canvas"}
          else={
            <If when={runId()} else={<LivingPlanSourcePanel c={c} editor={editor} />}>
              {(rid) => <WorkflowStepPanel c={c} runId={rid()} />}
            </If>
          }
        >
          <View style={{ flex: 1, minHeight: 0 }}>
            {/* Interactive Spatial Viewport (Pan + Wheel Zoom/Pan + Pinch + Port Drag Wiring) */}
            <View
              testID="graph-canvas-viewport"
              onPinch={(e) => {
                if (e.delta) setZoom(zoom() * (1 + e.delta), e.position);
              }}
              onWheel={(e) => {
                const factor = e.deltaMode === "lines" ? 20 : 1;
                const dy = e.delta.y * factor;
                const dx = e.delta.x * factor;
                if (e.modifiers.platform || e.modifiers.control) {
                  setZoom(zoom() * Math.exp(-dy * 0.0025), e.position);
                } else {
                  followActive.set(false);
                  offset.update((o) => ({ x: o.x - dx, y: o.y - dy }));
                }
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
                  const orient = orientation();
                  const pts = screenPoints();
                  const items = canvasItems();
                  const byId = new Map(items.map((n) => [n.id, n]));
                  const sel = selectedId();

                  // 1. Architectural dot grid
                  cx.fillStyle = t().line;
                  const step = Math.max(14, 22 * z);
                  const ox = ((offset().x % step) + step) % step;
                  const oy = ((offset().y % step) + step) % step;
                  for (let x = ox; x < size.width; x += step) {
                    for (let y = oy; y < size.height; y += step) {
                      cx.fillRect(x, y, 1.35, 1.35);
                    }
                  }

                  // 2. Normal dependency Bezier curves (orientation-aware TB / LR)
                  cx.setLineDash([]);
                  for (const item of items) {
                    const targetPt = pts.get(item.id);
                    if (!targetPt) continue;
                    const dstAnchors = portAnchors(targetPt, z, orient);
                    for (const depId of item.deps) {
                      const srcPt = pts.get(depId);
                      if (!srcPt) continue;
                      const srcItem = byId.get(depId);
                      const srcAnchors = portAnchors(srcPt, z, orient);
                      const x1 = srcAnchors.output.x;
                      const y1 = srcAnchors.output.y;
                      const x2 = dstAnchors.input.x;
                      const y2 = dstAnchors.input.y;

                      const activeFlow = item.status === "running";
                      const highlighted = sel === item.id || sel === depId || activeFlow;
                      const color = activeFlow
                        ? t().primary
                        : highlighted
                          ? t().primary
                          : srcItem?.status === "succeeded"
                            ? t().success
                            : t().muted + "88";

                      cx.strokeStyle = color;
                      cx.lineWidth = activeFlow ? 2.2 : highlighted ? 1.8 : 1.3;
                      cx.beginPath();
                      cx.moveTo(x1, y1);
                      if (orient === "TB") {
                        const ctrl = Math.max(24 * z, Math.abs(y2 - y1) * 0.5);
                        cx.bezierCurveTo(x1, y1 + ctrl, x2, y2 - ctrl, x2, y2);
                        cx.stroke();
                        // Downward arrowhead
                        cx.beginPath();
                        cx.moveTo(x2 - 4, y2 - 6);
                        cx.lineTo(x2, y2 - 1);
                        cx.lineTo(x2 + 4, y2 - 6);
                        cx.stroke();
                      } else {
                        const ctrl = Math.max(28 * z, Math.abs(x2 - x1) * 0.5);
                        cx.bezierCurveTo(x1 + ctrl, y1, x2 - ctrl, y2, x2, y2);
                        cx.stroke();
                        // Rightward arrowhead
                        cx.beginPath();
                        cx.moveTo(x2 - 6, y2 - 4);
                        cx.lineTo(x2 - 1, y2);
                        cx.lineTo(x2 - 6, y2 + 4);
                        cx.stroke();
                      }
                    }
                  }

                  // 3. Amber dashed loop-back curves for `on_fail_target` self-heal edges
                  cx.setLineDash([5, 4]);
                  for (const item of items) {
                    if (!item.onFailTarget) continue;
                    const srcPt = pts.get(item.id);
                    const dstPt = pts.get(item.onFailTarget);
                    if (!srcPt || !dstPt) continue;
                    const sA = portAnchors(srcPt, z, orient);
                    const dA = portAnchors(dstPt, z, orient);
                    cx.strokeStyle = t().warning;
                    cx.lineWidth = 1.6;
                    cx.beginPath();
                    cx.moveTo(sA.healOut.x, sA.healOut.y);
                    if (orient === "TB") {
                      const swing = Math.max(44 * z, Math.abs(sA.healOut.y - dA.healIn.y) * 0.35);
                      const outerX = Math.max(sA.healOut.x, dA.healIn.x) + swing;
                      cx.bezierCurveTo(outerX, sA.healOut.y, outerX, dA.healIn.y, dA.healIn.x, dA.healIn.y);
                      cx.stroke();
                      cx.setLineDash([]);
                      cx.beginPath();
                      cx.moveTo(dA.healIn.x + 6, dA.healIn.y - 3.5);
                      cx.lineTo(dA.healIn.x + 1, dA.healIn.y);
                      cx.lineTo(dA.healIn.x + 6, dA.healIn.y + 3.5);
                      cx.stroke();
                    } else {
                      const swing = Math.max(44 * z, Math.abs(sA.healOut.x - dA.healIn.x) * 0.35);
                      const outerY = Math.max(sA.healOut.y, dA.healIn.y) + swing;
                      cx.bezierCurveTo(sA.healOut.x, outerY, dA.healIn.x, outerY, dA.healIn.x, dA.healIn.y);
                      cx.stroke();
                      cx.setLineDash([]);
                      cx.beginPath();
                      cx.moveTo(dA.healIn.x - 3.5, dA.healIn.y + 6);
                      cx.lineTo(dA.healIn.x, dA.healIn.y + 1);
                      cx.lineTo(dA.healIn.x + 3.5, dA.healIn.y + 6);
                      cx.stroke();
                    }
                    cx.setLineDash([5, 4]);
                  }

                  // 4. Live Rubber-Band Drag Wire Preview
                  const wd = wireDrag();
                  if (wd) {
                    const isHeal = wd.kind === "on_fail";
                    cx.setLineDash(isHeal ? [5, 4] : []);
                    cx.strokeStyle = isHeal ? t().warning : t().primary;
                    cx.lineWidth = 2.2;
                    cx.beginPath();
                    cx.moveTo(wd.startPt.x, wd.startPt.y);
                    const mx = (wd.startPt.x + wd.curPt.x) / 2;
                    const my = (wd.startPt.y + wd.curPt.y) / 2;
                    if (orient === "TB" && !isHeal) {
                      cx.bezierCurveTo(wd.startPt.x, my, wd.curPt.x, my, wd.curPt.x, wd.curPt.y);
                    } else {
                      cx.bezierCurveTo(mx, wd.startPt.y, mx, wd.curPt.y, wd.curPt.x, wd.curPt.y);
                    }
                    cx.stroke();
                    cx.setLineDash([]);
                  }
                  cx.setLineDash([]);
                }}
              />

              {/* Draggable Node Cards with Interactive Ports */}
              <Each of={canvasItems()} key={(item) => item.id}>
                {(item) => (
                  <CanvasNodeCard
                    item={item()}
                    pos={screenPoints().get(item().id) ?? { x: 24, y: 24 }}
                    zoom={zoom()}
                    orientation={orientation()}
                    editable={isDraftMode()}
                    selected={selectedId() === item().id}
                    linkSource={linkingMode()?.fromId === item().id || wireDrag()?.fromId === item().id}
                    dropTarget={wireDrag()?.hoverTargetId === item().id}
                    linkingMode={!!linkingMode() || !!wireDrag()}
                    onSelect={() => handleNodeSelect(item().id)}
                    onMove={(dx, dy) => drag.set({ id: item().id, dx, dy })}
                    onMoveEnd={finishNodeDrag}
                    onPortDragStart={(kind) => handlePortDragStart(item().id, kind)}
                    onPortDragMove={(kind, dx, dy) => handlePortDragMove(item().id, kind, dx, dy)}
                    onPortDragEnd={(kind) => handlePortDragEnd(item().id, kind)}
                  />
                )}
              </Each>

              {/* Top Link / Status Toast Pill */}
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
                    borderColor: linkingMode() ? t().warning + "66" : t().line,
                    backgroundColor: t().raised,
                    boxShadow: t().shadow,
                  }}
                >
                  <Text style={text(11.5, 520, linkingMode() ? t().warning : t().ink)}>{linkHint()}</Text>
                  <IconButton
                    icon="x"
                    size={11}
                    label={tr("关闭提示", "Dismiss")}
                    action={() => {
                      linkingMode.set(null);
                      linkHint.set("");
                    }}
                  />
                </View>
              </If>

              {/* Floating Interactive Minimap (Bottom-Right, click or scrub to jump) */}
              <If when={showMinimap() && canvasItems().length > 1}>
                <View
                  {...minimapPan.panHandlers}
                  testID="v2-canvas-minimap"
                  accessibilityLabel={tr("画布缩略导航图", "Canvas minimap")}
                  style={{
                    position: "absolute",
                    right: 10,
                    bottom: 48,
                    width: minimapW(),
                    height: minimapH(),
                    borderRadius: radii.field,
                    borderWidth: 1,
                    borderColor: t().line,
                    backgroundColor: t().raised + "EA",
                    boxShadow: t().shadow,
                    overflow: "hidden",
                  }}
                >
                  <Canvas
                    style={{ width: minimapW(), height: minimapH() }}
                    draw={(cx) => {
                      const proj = computeMinimapProjection(
                        layout(),
                        bounds(),
                        viewportW(),
                        viewportH(),
                        zoom(),
                        offset(),
                        minimapW(),
                        minimapH(),
                      );
                      const statusById = new Map(canvasItems().map((i) => [i.id, i.status]));
                      const sel = selectedId();
                      for (const r of proj.nodeRects) {
                        const st = statusById.get(r.id) ?? "draft";
                        cx.fillStyle = r.id === sel ? t().primary : statusColor(st);
                        cx.fillRect(r.x, r.y, r.w, r.h);
                      }
                      cx.strokeStyle = t().primary;
                      cx.lineWidth = 1.2;
                      cx.strokeRect(
                        proj.viewportRect.x,
                        proj.viewportRect.y,
                        proj.viewportRect.w,
                        proj.viewportRect.h,
                      );
                    }}
                  />
                </View>
              </If>

              {/* Floating Bottom Spatial HUD */}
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
                  alignItems: "center",
                }}
              >
                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID="v2-zoom-out"
                  accessibilityLabel={tr("缩小画布", "Zoom Out")}
                  onPress={() => setZoom(zoom() / 1.2)}
                  style={[actionLayout.square, { ...center, width: compactHud() ? 22 : 26, height: 26 }]}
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
                  style={[actionLayout.square, { ...center, width: compactHud() ? 36 : 42, height: 26 }]}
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
                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID="v2-canvas-orientation"
                  tooltip={tr("切换纵向 / 横向布局", "Toggle Vertical / Horizontal Layout")}
                  onPress={toggleOrientation}
                  style={[actionLayout.row, { height: 26, paddingHorizontal: compactHud() ? 5 : 6 }]}
                >
                  <Text style={{ ...muted(11, 600), fontFamily: "Menlo" }}>
                    {orientation() === "TB" ? (compactHud() ? "TB" : "↓ TB") : (compactHud() ? "LR" : "→ LR")}
                  </Text>
                </ActionButton>
                <IconButton
                  id="v2-auto-arrange"
                  icon="git_branch"
                  size={13}
                  label={tr("自动排列拓扑", "Auto-Arrange")}
                  action={autoArrange}
                />
                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID="v2-minimap-toggle"
                  selected={showMinimap()}
                  tooltip={tr("显示/隐藏缩略图", "Toggle Minimap")}
                  onPress={() => showMinimap.update((v) => !v)}
                  style={[
                    actionLayout.row,
                    {
                      height: 26,
                      paddingHorizontal: compactHud() ? 5 : 6,
                      backgroundColor: showMinimap() ? t().faint : "transparent",
                    },
                  ]}
                >
                  <Icon name="compass" size={12.5} color={showMinimap() ? t().primary : t().muted} />
                </ActionButton>

                <If when={isDraftMode()}>
                  <View style={{ width: 1, height: 14, backgroundColor: t().line, marginHorizontal: 2 }} />
                  <IconButton
                    id="v2-canvas-undo"
                    icon="rotate_ccw"
                    size={12.5}
                    disabled={history().past.length === 0}
                    label={tr("撤销", "Undo")}
                    action={handleUndo}
                  />
                  <If when={!compactHud()}>
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      testID="v2-canvas-redo"
                      disabled={history().future.length === 0}
                      tooltip={tr("重做", "Redo")}
                      onPress={handleRedo}
                      style={[actionLayout.square, { ...center, width: 24, height: 26, opacity: history().future.length === 0 ? 0.35 : 1 }]}
                    >
                      <Icon name="arrow_right" size={12} color={t().muted} />
                    </ActionButton>
                  </If>
                  <ActionButton
                    variant={linkingMode()?.kind === "dep" ? "default" : "ghost"}
                    size="xs"
                    testID="v2-canvas-link"
                    tooltip={tr("连线依赖", "Link Dependency")}
                    onPress={() => toggleLinkMode("dep")}
                    style={[actionLayout.row, { ...row, gap: 3, height: 26, paddingHorizontal: compactHud() ? 5 : 7 }]}
                  >
                    <Icon
                      name="corner_down_right"
                      size={12}
                      color={linkingMode()?.kind === "dep" ? t().contrast : t().copy}
                    />
                    <If when={!compactHud()}>
                      <Text style={text(11.5, 540, linkingMode()?.kind === "dep" ? t().contrast : t().copy)}>
                        {tr("连线", "Link")}
                      </Text>
                    </If>
                  </ActionButton>
                  <ActionButton
                    variant={linkingMode()?.kind === "on_fail" ? "default" : "ghost"}
                    size="xs"
                    testID="v2-canvas-heal-link"
                    tooltip={tr("配置失败自愈回环", "Link On-Fail Self-Heal")}
                    onPress={() => toggleLinkMode("on_fail")}
                    style={[actionLayout.row, { ...row, gap: 3, height: 26, paddingHorizontal: compactHud() ? 5 : 7 }]}
                  >
                    <Text style={text(11.5, 540, linkingMode()?.kind === "on_fail" ? t().contrast : t().warning)}>
                      {compactHud() ? "↺" : `↺ ${tr("自愈", "Heal")}`}
                    </Text>
                  </ActionButton>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID="v2-canvas-add-node"
                    tooltip={tr("添加执行节点", "Add Agent Node")}
                    onPress={() => addDraftNode("agent")}
                    style={[actionLayout.row, { ...row, gap: 3, height: 26, paddingHorizontal: compactHud() ? 5 : 7 }]}
                  >
                    <Icon name="plus" size={12} color={t().primary} />
                    <Text style={text(11.5, 560, t().primary)}>{tr("节点", "Node")}</Text>
                  </ActionButton>
                  <If when={!compactHud()}>
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      testID="v2-canvas-add-command"
                      tooltip={tr("添加测试验证命令节点", "Add Verify Command Node")}
                      onPress={() => addDraftNode("command")}
                      style={[actionLayout.row, { ...row, gap: 3, height: 26, paddingHorizontal: 6 }]}
                    >
                      <Icon name="terminal" size={12} color={t().muted} />
                    </ActionButton>
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      testID="v2-canvas-add-gate"
                      tooltip={tr("添加人工审批门控节点", "Add Human Approval Gate")}
                      onPress={() => addDraftNode("gate")}
                      style={[actionLayout.row, { ...row, gap: 3, height: 26, paddingHorizontal: 6 }]}
                    >
                      <Icon name="inbox" size={12} color={t().muted} />
                    </ActionButton>
                  </If>
                </If>

                <If when={!!runId()}>
                  <View style={{ width: 1, height: 14, backgroundColor: t().line, marginHorizontal: 3 }} />
                  <ActionButton
                    variant={followActive() ? "default" : "ghost"}
                    size="xs"
                    testID="v2-canvas-follow"
                    onPress={() => followActive.update((v) => !v)}
                    style={[actionLayout.row, { ...row, gap: 4, height: 26, paddingHorizontal: 8 }]}
                  >
                    <Icon name="activity" size={12} color={followActive() ? t().contrast : t().primary} />
                    <Text style={text(11.5, 540, followActive() ? t().contrast : t().primary)}>
                      {followActive() ? tr("跟随中", "Following") : tr("跟随执行", "Follow")}
                    </Text>
                  </ActionButton>
                </If>
              </View>
            </View>

            {/* Collapsible Golden Gate Bottom Node Inspector Drawer (Wave 3 Complete!) */}
            <View
              testID="graph-node-drawer"
              style={{
                borderTopWidth: 1,
                borderColor: t().line,
                backgroundColor: t().fill,
              }}
            >
              {/* Drawer Disclosure Header */}
              <View
                style={{
                  ...row,
                  gap: 8,
                  paddingHorizontal: 12,
                  paddingVertical: 6,
                  borderBottomWidth: drawerOpen() ? 1 : 0,
                  borderColor: t().line,
                  alignItems: "center",
                }}
              >
                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID="v2-drawer-toggle"
                  onPress={() => drawerOpen.update((v) => !v)}
                  style={[actionLayout.row, { ...row, gap: 6, flex: 1, minWidth: 0, overflow: "hidden", justifyContent: "flex-start", height: 24, paddingHorizontal: 2 }]}
                >
                  <Icon name={drawerOpen() ? "chevron_down" : "chevron_up"} size={12} color={t().muted} />
                  <MetricPill label={selectedId() || "—"} mono tone="primary" />
                  <Text style={{ ...text(12, 560, t().ink), flex: 1, minWidth: 0, numberOfLines: 1 }}>
                    {isDraftMode()
                      ? tr("节点属性与自愈", "Node Inspector")
                      : tr("节点产物、返工与评注", "Artifacts & Rework")}
                  </Text>
                </ActionButton>

                <If when={isDraftMode() ? selectedDraftStep() : null}>
                  {(step) => (
                    <View style={{ ...row, gap: 4 }}>
                      <ActionButton
                        variant="ghost"
                        size="xs"
                        testID="v2-canvas-dup-node"
                        onPress={duplicateSelectedNode}
                      >
                        <Text style={muted(11.5, 500)}>{tr("复制", "Duplicate")}</Text>
                      </ActionButton>
                      <If when={(draft()?.steps.length ?? 0) > 1}>
                        <ActionButton
                          variant="ghost"
                          size="xs"
                          testID="v2-canvas-delete-node"
                          onPress={() => removeDraftNode(step().id)}
                        >
                          <Text style={text(11.5, 540, t().danger)}>{tr("删除", "Delete")}</Text>
                        </ActionButton>
                      </If>
                    </View>
                  )}
                </If>
              </View>

              <If when={drawerOpen()}>
                <Scroll style={{ maxHeight: 280 }} contentStyle={{ padding: 12, gap: 10 }}>
                  {/* Draft Mode Property Editor (Uniform Golden Gate `size="md"`) */}
                  <If when={selectedDraftStep()}>
                    {(step) => {
                      const agentPool = computed(() => {
                        const ready = c.agents().filter((a) => !c.unavailable(a));
                        return ready.length > 0 ? ready : c.agents();
                      });
                      const otherNodes = computed(() =>
                        (draft()?.steps ?? []).filter((s) => s.id !== step().id),
                      );
                      return (
                        <View style={{ gap: 10 }}>
                          <View style={{ ...row, gap: 10, alignItems: "flex-end" }}>
                            <View style={{ flex: 1, minWidth: 130 }}>
                              <Field>
                                <FieldLabel>
                                  <Text>{tr("节点名称", "Step Name")}</Text>
                                </FieldLabel>
                                <Input
                                  size="md"
                                  cleanable={false}
                                  testID="v2-node-label-input"
                                  accessibilityLabel={tr("节点名称", "Step Title")}
                                  value={step().label}
                                  placeholder={tr("节点名称", "Step title")}
                                  onChange={({ value }) => updateSelectedDraftStep({ label: value })}
                                />
                              </Field>
                            </View>
                            <View style={{ width: 118 }}>
                              <Field>
                                <FieldLabel>
                                  <Text>{tr("类型", "Kind")}</Text>
                                </FieldLabel>
                                <Select
                                  size="md"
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
                              </Field>
                            </View>
                            <If when={step().kind === "agent" || step().kind === "discuss" || step().kind === "compare"}>
                              <View style={{ width: 132 }}>
                                <Field>
                                  <FieldLabel>
                                    <Text>{tr("执行者", "Agent")}</Text>
                                  </FieldLabel>
                                  <Select
                                    size="md"
                                    style={{ width: "100%" }}
                                    triggerTestID="v2-node-agent-select"
                                    accessibilityLabel={tr("节点执行者", "Step Agent")}
                                    value={step().agent_id || agentPool()[0] || "claude"}
                                    items={agentPool().map((a) => ({ value: a, title: nameOf(a) }))}
                                    onChange={(e) => updateSelectedDraftStep({ agent_id: (e.value as string) || "claude" })}
                                  />
                                </Field>
                              </View>
                            </If>
                          </View>

                          <Field>
                            <FieldLabel>
                              <Text>
                                {step().kind === "command"
                                  ? tr("验证命令", "Verify Command")
                                  : step().kind === "gate"
                                    ? tr("审批说明", "Gate Instructions")
                                    : tr("节点提示词", "Step Prompt")}
                              </Text>
                            </FieldLabel>
                            <Input
                              size="md"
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
                          </Field>

                          {/* Wave 3 Governance Row: On-Fail Self-Heal Target + Read-Only Sandbox */}
                          <View style={{ ...row, gap: 12, alignItems: "flex-end", flexWrap: "wrap" }}>
                            <View style={{ flex: 1, minWidth: 160 }}>
                              <Field>
                                <FieldLabel>
                                  <Text>{tr("失败自动自愈目标（on_fail）", "On-Fail Self-Heal Target")}</Text>
                                </FieldLabel>
                                <Select
                                  size="md"
                                  style={{ width: "100%" }}
                                  triggerTestID="v2-node-onfail-select"
                                  accessibilityLabel={tr("失败自愈目标", "On-fail self-heal target")}
                                  value={step().on_fail_target || "__none__"}
                                  items={[
                                    { value: "__none__", title: tr("无（失败即停）", "None (Stop on fail)") },
                                    ...otherNodes().map((o) => ({
                                      value: o.id,
                                      title: `↺ ${o.label} (${o.id})`,
                                    })),
                                  ]}
                                  onChange={(e) => {
                                    const val = e.value as string;
                                    updateSelectedDraftStep({
                                      on_fail_target: !val || val === "__none__" ? null : val,
                                    });
                                  }}
                                />
                              </Field>
                            </View>
                            <View style={{ ...row, gap: 8, height: 38, alignItems: "center" }}>
                              <Text style={muted(12)}>{tr("只读沙盒", "Read-Only")}</Text>
                              <Switch
                                testID="v2-node-readonly-switch"
                                checked={!!step().read_only}
                                accessibilityLabel={tr("只读沙盒", "Read-only step")}
                                onChange={(e) => updateSelectedDraftStep({ read_only: e.checked })}
                              />
                            </View>
                          </View>

                          {/* Upstream Dependency Removable Chips */}
                          <If when={step().deps.length > 0}>
                            <View style={{ ...row, gap: 6, alignItems: "center", flexWrap: "wrap" }}>
                              <Text style={muted(11.5)}>{tr("上游依赖：", "Depends on:")}</Text>
                              <Each of={step().deps} key={(d) => d}>
                                {(depId) => (
                                  <ActionButton
                                    variant="outline"
                                    size="xs"
                                    testID={"v2-dep-chip-" + depId()}
                                    onPress={() => applyLinkBetween(depId(), step().id, "dep")}
                                    style={[actionLayout.row, { ...row, gap: 4, height: 22, paddingHorizontal: 7 }]}
                                  >
                                    <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().ink }}>
                                      {depId()}
                                    </Text>
                                    <Icon name="x" size={10} color={t().muted} />
                                  </ActionButton>
                                )}
                              </Each>
                            </View>
                          </If>
                        </View>
                      );
                    }}
                  </If>

                  {/* Live Workflow Run Mode: Wave 3 Resume + Rework + Borrow/Resume + Artifacts + Inline Comments */}
                  <If when={selectedRunNode()}>
                    {(node) => (
                      <View style={{ gap: 10 }}>
                        <View style={{ ...row, gap: 6, alignItems: "center", flexWrap: "wrap" }}>
                          <If when={node().agent_id}>
                            <AgentMark id={node().agent_id === "agy" ? "antigravity" : node().agent_id!} size={14} />
                          </If>
                          <Text style={{ ...text(13, 600, t().ink), flex: 1, numberOfLines: 1 }}>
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
                            {tr("断点续跑", "Resume")}
                          </ActionButton>
                          <ActionButton
                            variant="ghost"
                            size="xs"
                            testID={"v2-canvas-rework-" + node().node_key}
                            disabled={resuming()}
                            onPress={() => void reworkFromNode(node().node_key)}
                          >
                            {tr("回滚返工", "Rework")}
                          </ActionButton>
                          <If
                            when={borrowedPath()}
                            else={
                              <ActionButton
                                variant="ghost"
                                size="xs"
                                testID={"v2-canvas-borrow-" + node().node_key}
                                disabled={resuming()}
                                onPress={() => void borrowForChat(node().node_key)}
                              >
                                {tr("借用至对话", "Borrow")}
                              </ActionButton>
                            }
                          >
                            <ActionButton
                              variant="default"
                              size="xs"
                              testID={"v2-canvas-resume-chat-" + node().node_key}
                              disabled={resuming()}
                              onPress={() => void resumeAfterChat(node().node_key)}
                            >
                              {tr("归还续跑 DAG", "Resume DAG")}
                            </ActionButton>
                          </If>
                        </View>

                        <If when={runActionMsg()}>
                          <Text style={text(11.5, 520, t().primary)}>{runActionMsg()}</Text>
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

                        {/* Wave 3 Inline Plan Comments directly on Canvas Node */}
                        <View
                          testID="v2-canvas-plan-comments"
                          style={{ gap: 6, paddingTop: 8, borderTopWidth: 1, borderColor: t().line }}
                        >
                          <Text style={muted(11, 600)}>
                            {tr(
                              `节点行内评注（返工时自动带入 · ${planComments().length}）`,
                              `INLINE COMMENTS (INJECTED ON REWORK · ${planComments().length})`,
                            )}
                          </Text>
                          <If when={planComments().length > 0}>
                            <View style={{ gap: 4 }}>
                              <Each of={planComments()} key={(cm) => cm.id}>
                                {(cm) => (
                                  <View style={{ paddingHorizontal: 9, paddingVertical: 6, borderRadius: radii.inner, backgroundColor: t().paper }}>
                                    <Text style={text(12, 460, t().ink)}>{cm().comment}</Text>
                                  </View>
                                )}
                              </Each>
                            </View>
                          </If>
                          <View style={{ ...row, gap: 6, alignItems: "center" }}>
                            <View style={{ flex: 1 }}>
                              <Input
                                size="md"
                                testID="v2-canvas-comment-input"
                                accessibilityLabel={tr("添加节点评注", "Add node comment")}
                                placeholder={tr("添加评注，退回返工时将自动注入上游提示词…", "Add a note to carry into the next rework cycle…")}
                                value={commentDraft()}
                                onChange={({ value }) => commentDraft.set(value)}
                                onSubmit={() => void addInlineComment(node().id)}
                              />
                            </View>
                            <ActionButton
                              variant="outline"
                              size="sm"
                              testID="v2-canvas-comment-add"
                              disabled={commentBusy() || !commentDraft().trim()}
                              onPress={() => void addInlineComment(node().id)}
                            >
                              {tr("批注", "Add")}
                            </ActionButton>
                          </View>
                        </View>
                      </View>
                    )}
                  </If>
                </Scroll>
              </If>
            </View>
          </View>
        </If>
      </View>
    </If>
  );
}
