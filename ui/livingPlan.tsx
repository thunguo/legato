import { Button as ActionButton, Input, Spinner, Textarea } from "nsh-longbridge";
import { View, Text, Scroll, signal, computed, effect } from "nsh";
import { TextView } from "nsh/base";
import type {
  LivingPlanDraft,
  LivingPlanStep,
  NodeArtifact,
  PlanInlineComment,
  RunNode,
} from "./generated/protocol.ts";
import { createWorkflowEditor, type WorkflowEditor } from "./workflowEditor";
import { actionLayout, markdownOptions, markdownStyles, radii } from "./design";
import { AgentMark } from "./agentMark";
import { Empty, Icon, IconButton, muted, row, text, theme as t } from "./common";
import { tr } from "./i18n/index.ts";
import { nameOf, type Client } from "./client";
import {
  v2ActiveWorkspaceId,
  v2NodeArtifactsForRun,
  v2RunDagBorrow,
  v2RunDagResumeAfterChat,
  v2RunDagRework,
  v2RunNodesForRun,
  v2RunPlanCommentAdd,
  v2RunPlanCommentsList,
  v2WorkflowResumeFromNode,
  v2WorkflowRpiTemplate,
  v2WorkflowValidate,
  v2WorkspaceForPath,
} from "./v2Bridge";

function kindText(kind: LivingPlanStep["kind"]): string {
  switch (kind) {
    case "command":
      return tr("验证", "Verify");
    case "gate":
      return tr("确认", "Gate");
    case "discuss":
      return tr("讨论", "Discuss");
    case "compare":
      return tr("对比", "Compare");
    default:
      return tr("执行", "Agent");
  }
}

function nodeStatusLabel(status: RunNode["status"]): string {
  switch (status) {
    case "succeeded":
      return tr("已完成", "Done");
    case "running":
      return tr("运行中", "Running");
    case "failed":
      return tr("已失败", "Failed");
    case "waiting_approval":
      return tr("待审批", "Awaiting Approval");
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

function verdictLabel(verdict: NodeArtifact["verdict"]): string {
  switch (verdict) {
    case "pass":
      return tr("通过", "Passed");
    case "fail":
      return tr("未通过", "Failed");
    default:
      return tr("需复核", "Needs Review");
  }
}

/**
 * D10 In-Stream Living Plan Draft Turn (Zero Nested Cards!):
 * Lives naturally at the bottom of the scrollable conversation stream instead of eating
 * the composer dock — hairline-divided step rows, inline agent swapping, 1-click Confirm & Run.
 */
export function LivingPlanCard(p: { c: Client }) {
  const { c } = p;
  const editingStepId = signal("");
  const editingText = signal("");

  const plan = computed<LivingPlanDraft | null>(() => c.activeLivingPlan());
  const isOpenInCanvas = computed(
    () => c.visiblePanel() && c.tab() === "flow" && !c.activeWorkflowRunId(),
  );

  const editor = createWorkflowEditor(c, () => isOpenInCanvas() ? null : plan());
  const { starting, issues: validationIssues } = editor;

  function beginEditStep(step: LivingPlanStep) {
    editingStepId.set(step.id);
    editingText.set(step.label);
  }

  function commitEditStep() {
    const cur = plan();
    const sid = editingStepId();
    const label = editingText().trim();
    editingStepId.set("");
    if (!cur || !sid || !label) return;
    const nextSteps = cur.steps.map((s) =>
      s.id === sid
        ? {
            ...s,
            label,
            prompt: s.kind === "agent" ? label : s.prompt,
          }
        : s,
    );
    editor.updateSteps(nextSteps);
  }

  function addStep() {
    const cur = plan();
    if (!cur) return;
    let n = cur.steps.length + 1;
    while (cur.steps.some((s) => s.id === `step_${n}`)) n += 1;
    const newId = `step_${n}`;
    const lastId = cur.steps[cur.steps.length - 1]?.id;
    const label = tr("补充验证与收尾", "Additional verification");
    const newStep: LivingPlanStep = {
      id: newId,
      kind: "agent",
      label,
      deps: lastId ? [lastId] : [],
      agent_id: c.target() || "claude",
      prompt: label,
      command: null,
      gate_prompt: null,
      on_fail_target: null,
      read_only: false,
    };
    const nextSteps = [...cur.steps, newStep];
    editor.updateSteps(nextSteps);
    editingStepId.set(newId);
    editingText.set(label);
  }

  function cycleStepAgent(stepId: string) {
    const cur = plan();
    if (!cur) return;
    const pool = c.agents().filter((a) => !c.unavailable(a));
    if (!pool.length) return;
    const nextSteps = cur.steps.map((s) => {
      if (s.id !== stepId || (s.kind !== "agent" && s.kind !== "discuss" && s.kind !== "compare")) {
        return s;
      }
      const idx = pool.indexOf(s.agent_id || "");
      const nextAgent = pool[(idx + 1) % pool.length]!;
      return { ...s, agent_id: nextAgent };
    });
    editor.updateSteps(nextSteps);
  }

  function removeStep(stepId: string) {
    const cur = plan();
    if (!cur || cur.steps.length <= 1) return;
    const nextSteps = cur.steps
      .filter((s) => s.id !== stepId)
      .map((s) => ({
        ...s,
        deps: s.deps.filter((d) => d !== stepId),
        on_fail_target: s.on_fail_target === stepId ? null : s.on_fail_target,
      }));
    editor.updateSteps(nextSteps);
  }

  async function loadRpiTemplate() {
    const cur = plan();
    if (!cur || starting()) return;
    try {
      const res = await v2WorkflowRpiTemplate(cur.title);
      const workspace = v2WorkspaceForPath(c.cwd())?.id ?? v2ActiveWorkspaceId();
      const { parsed } = await v2WorkflowValidate(res.yaml_source, workspace);
      if (parsed && cur === plan()) editor.commit(parsed, res.yaml_source);
    } catch (e) {
      c.error.set((e as Error).message);
    }
  }

  return (
    <If when={plan()}>
      {(draft) => (
        <If
          when={!isOpenInCanvas()}
          else={
            <View
              testID="living-plan-card"
              style={{
                ...row,
                gap: 10,
                paddingHorizontal: 13,
                paddingVertical: 9,
                borderRadius: radii.field,
                borderWidth: 1,
                borderColor: t().primaryBorder,
                backgroundColor: t().faint,
                alignItems: "center",
              }}
            >
              <Icon name="workflow" size={14} color={t().primary} />
              <Text style={{ ...text(12.5, 560, t().ink), flex: 1, numberOfLines: 1 }}>
                {tr(
                  `活计划草案 · ${draft().steps.length} 步 · 正在右侧画布编排中`,
                  `Living Plan · ${draft().steps.length} steps · Editing in Visual Canvas`,
                )}
              </Text>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="living-plan-collapse-canvas"
                onPress={c.closePanel}
                style={[actionLayout.row, { paddingHorizontal: 6, height: 24 }]}
              >
                <Text style={muted(11.5, 520)}>{tr("切回列表", "Inline List")}</Text>
              </ActionButton>
              <IconButton
                id="living-plan-dismiss"
                icon="x"
                size={12}
                label={tr("取消计划", "Dismiss Plan")}
                action={() => c.activeLivingPlan.set(null)}
              />
            </View>
          }
        >
        <View
          testID="living-plan-card"
          style={{
            borderRadius: radii.sheet,
            borderWidth: 1,
            borderColor: t().primary + "44",
            backgroundColor: t().raised,
            overflow: "hidden",
          }}
        >
          {/* Header */}
          <View
            style={{
              ...row,
              gap: 8,
              paddingHorizontal: 14,
              paddingVertical: 10,
              borderBottomWidth: 1,
              borderColor: t().line,
            }}
          >
            <Icon name="workflow" size={14} color={t().primary} />
            <Text style={{ ...text(13, 600), flex: 1, numberOfLines: 1 }}>
              {tr("活计划草案 · ", "Living Plan · ")}
              {draft().title}
            </Text>
            <If when={draft().based_on_habit}>
              <Text style={text(11.5, 520, t().primary)}>
                {tr("按习惯预填", "From habit")}
              </Text>
            </If>
            <IconButton
              id="living-plan-dismiss"
              icon="x"
              size={13}
              label={tr("取消计划", "Dismiss Plan")}
              action={() => c.activeLivingPlan.set(null)}
            />
          </View>

          {/* Hairline-Divided Step Rows (Zero Card-in-Card!) */}
          <View>
            <Each of={draft().steps} key={(s) => s.id}>
              {(step, idx) => (
                <View
                  testID={"living-plan-step-" + step().id}
                  style={{
                    ...row,
                    gap: 10,
                    paddingHorizontal: 14,
                    paddingVertical: 9,
                    borderTopWidth: idx() > 0 ? 1 : 0,
                    borderColor: t().line,
                  }}
                >
                  <Text style={{ fontFamily: "Menlo", fontSize: 11.5, color: t().muted, width: 16 }}>
                    {idx() + 1}.
                  </Text>
                  <Text style={{ ...muted(11.5, 520), minWidth: 46, numberOfLines: 1 }}>
                    {kindText(step().kind)}
                  </Text>
                  <If
                    when={editingStepId() === step().id}
                    else={
                      <ActionButton
                        variant="ghost"
                        size="xs"
                        testID={"living-plan-edit-" + step().id}
                        onPress={() => beginEditStep(step())}
                        style={[
                          actionLayout.row,
                          { flex: 1, justifyContent: "flex-start", paddingHorizontal: 4 },
                        ]}
                      >
                        <Text style={{ ...text(12.5, 520), flex: 1, numberOfLines: 1 }}>
                          {step().label}
                        </Text>
                      </ActionButton>
                    }
                  >
                    <View style={{ ...row, gap: 6, flex: 1, alignItems: "center" }}>
                      <Input
                        size="sm"
                        cleanable={false}
                        autoFocus
                        testID={"living-plan-edit-input-" + step().id}
                        accessibilityLabel={tr("编辑步骤名称", "Edit step title")}
                        value={editingText()}
                        onChange={({ value }) => editingText.set(value)}
                        onSubmit={commitEditStep}
                        style={{ flex: 1, height: 28, ...text(12.5, 500) }}
                      />
                      <IconButton
                        id={"living-plan-edit-save-" + step().id}
                        icon="check"
                        size={12}
                        label={tr("保存步骤", "Save Step")}
                        action={commitEditStep}
                      />
                      <IconButton
                        id={"living-plan-edit-cancel-" + step().id}
                        icon="x"
                        size={12}
                        label={tr("取消编辑", "Cancel Edit")}
                        action={() => editingStepId.set("")}
                      />
                    </View>
                  </If>
                  <If when={step().on_fail_target}>
                    <Text style={muted(11.5)}>
                      {tr("失败自动自愈", "Auto-heal")}
                    </Text>
                  </If>
                  <If when={step().agent_id}>
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      testID={"living-plan-agent-" + step().id}
                      onPress={() => cycleStepAgent(step().id)}
                      style={[actionLayout.row, { ...row, gap: 5, paddingHorizontal: 6 }]}
                    >
                      <AgentMark id={step().agent_id!} size={13} />
                      <Text style={text(12, 500, t().copy)}>{nameOf(step().agent_id!)}</Text>
                    </ActionButton>
                  </If>
                  <If when={draft().steps.length > 1}>
                    <IconButton
                      id={"living-plan-rm-" + step().id}
                      icon="x"
                      size={12}
                      label={tr("移除此步骤", "Remove Step")}
                      action={() => removeStep(step().id)}
                    />
                  </If>
                </View>
              )}
            </Each>
          </View>

          <If when={editor.status()}>
            <View style={{ ...row, gap: 8, paddingHorizontal: 14, paddingVertical: 6 }}>
              <Text style={text(12, 500, editor.failed() ? t().danger : t().muted)}>{editor.status()}</Text>
              <If when={editor.failed()}>
                <ActionButton size="xs" variant="outline" testID="living-plan-validation-retry" onPress={editor.retry}>
                  {tr("重试", "Retry")}
                </ActionButton>
              </If>
            </View>
          </If>
          {/* Phase 3: Two-Layer Static Workflow Safety Issues + 1-Click InsertGateBefore */}
          <If when={validationIssues().length > 0}>
            <View
              testID="living-plan-validation-issues"
              style={{
                borderTopWidth: 1,
                borderColor: t().line,
                backgroundColor: editor.errorCount() ? t().danger + "0C" : t().warning + "0E",
                paddingHorizontal: 14,
                paddingVertical: 9,
                gap: 6,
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
                        ...text(12, 500, iss().severity === "error" ? t().danger : t().ink),
                        flex: 1,
                        minWidth: 180,
                      }}
                    >
                      {iss().severity === "error" ? tr("错误 · ", "Error · ") : tr("警告 · ", "Warning · ")}{iss().detail}
                    </Text>
                    <If when={iss().suggested_fix?.kind === "insert_gate_before"}>
                      <ActionButton
                        variant="outline"
                        size="xs"
                        testID={"living-plan-fix-gate-" + iss().suggested_fix!.node_id}
                        disabled={starting()}
                        onPress={() => editor.insertGate(iss())}
                      >
                        {tr("+ 插入人工确认 Gate", "+ Insert Gate")}
                      </ActionButton>
                    </If>
                  </View>
                )}
              </Each>
            </View>
          </If>

          {/* Calm Footer */}
          <View
            style={{
              ...row,
              gap: 8,
              paddingHorizontal: 14,
              paddingVertical: 10,
              borderTopWidth: 1,
              borderColor: t().line,
              backgroundColor: t().fill,
              alignItems: "center",
              flexWrap: "wrap",
            }}
          >
            <If when={editor.history().past.length > 0}>
              <ActionButton variant="ghost" size="xs" testID="living-plan-undo" disabled={starting()}
                onPress={() => editor.restore("undo")}>
                {tr("撤销", "Undo")}
              </ActionButton>
            </If>
            <ActionButton
              variant="ghost"
              size="xs"
              testID="living-plan-add-step"
              onPress={addStep}
              style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6 }]}
            >
              <Icon name="plus" size={12} color={t().primary} />
              <Text style={text(12, 520, t().primary)}>
                {tr("添加步骤", "Add Step")}
              </Text>
            </ActionButton>
            <ActionButton
              variant="ghost"
              size="xs"
              testID="living-plan-rpi-btn"
              onPress={() => void loadRpiTemplate()}
              style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6 }]}
            >
              <Icon name="sparkles" size={12} color={t().muted} />
              <Text style={muted(12, 500)}>
                {tr("RPI 三段模板", "RPI Template")}
              </Text>
            </ActionButton>
            <Text style={{ ...muted(11.5), flex: 1, minWidth: 140 }}>
              {tr(
                "点击步骤名或执行者可原地编辑",
                "Click any step title or agent to edit inline",
              )}
            </Text>
            <ActionButton
              variant="outline"
              size="sm"
              testID="living-plan-open-canvas"
              onPress={() => {
                c.activeWorkflowRunId.set("");
                c.show("flow");
              }}
            >
              {tr("可视化画布", "Visual Canvas")}
            </ActionButton>
            <ActionButton
              variant="default"
              size="sm"
              testID="living-plan-confirm"
              disabled={starting() || !editor.canRun()}
              loading={starting()}
              onPress={() => void editor.run()}
            >
              {tr("确认并开始", "Confirm & Run")}
            </ActionButton>
          </View>
        </View>
        </If>
      )}
    </If>
  );
}

/**
 * Unified Workflow Turn Header + Flat Horizontal Stepper embedded in main chat.
 * Zero boxy card cage; clicking any step drills directly into `WorkflowStepPanel`.
 */
export function WorkflowCompactProgress(p: { c: Client; runId: string }) {
  const { c } = p;
  const nodes = computed<RunNode[]>(() => {
    c.flowRevision();
    return v2RunNodesForRun(p.runId);
  });
  const doneCount = computed(
    () => nodes().filter((n) => n.status === "succeeded").length,
  );
  const isFocusedInPanel = computed(
    () => c.visiblePanel() && c.tab() === "flow" && c.activeWorkflowRunId() === p.runId,
  );

  return (
    <If when={nodes().length > 0}>
      <View testID={"workflow-progress-" + p.runId} style={{ gap: 8 }}>
        {/* Unified Four-Shape Turn Header */}
        <View style={{ ...row, gap: 8, alignItems: "center" }}>
          <Icon name="workflow" size={16} color={t().primary} />
          <Text style={text(13, 600)}>{tr("多步工作流", "Workflow")}</Text>
          <Text style={{ ...muted(12), flex: 1, numberOfLines: 1 }}>
            {tr(
              `${doneCount()}/${nodes().length} 步完成`,
              `${doneCount()}/${nodes().length} steps completed`,
            )}
          </Text>
          <ActionButton
            variant="ghost"
            size="xs"
            testID={"workflow-drilldown-" + p.runId}
            onPress={() => c.openWorkflowRun(p.runId)}
            style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6 }]}
          >
            <Text style={text(12, 540, t().primary)}>
              {isFocusedInPanel()
                ? tr("右侧查看中", "Viewing")
                : tr("步骤产物与续跑", "Artifacts & Resume")}
            </Text>
            <Icon name="external_link" size={11.5} color={t().primary} />
          </ActionButton>
        </View>

        {/* Flat Horizontal Connected Step Strip */}
        <View style={{ ...row, gap: 5, flexWrap: "wrap", alignItems: "center" }}>
          <Each of={nodes()} key={(n) => n.id}>
            {(node, idx) => {
              const focusedStep = () =>
                isFocusedInPanel() && c.focusedWorkflowNodeKey() === node().node_key;
              return (
                <View style={{ ...row, gap: 5, alignItems: "center" }}>
                  <If when={idx() > 0}>
                    <Icon name="chevron_right" size={11} color={t().muted} />
                  </If>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID={"wf-step-pill-" + node().node_key}
                    onPress={() => c.openWorkflowRun(p.runId, node().node_key)}
                    style={[
                      actionLayout.row,
                      {
                        ...row,
                        gap: 5,
                        paddingHorizontal: 9,
                        paddingVertical: 4,
                        borderRadius: radii.field,
                        borderWidth: 1,
                        borderColor: focusedStep() ? t().primary + "66" : t().line,
                        backgroundColor: focusedStep() ? t().faint : t().fill,
                      },
                    ]}
                  >
                    <If
                      when={node().status === "running"}
                      else={
                        <Icon
                          name={
                            node().status === "succeeded"
                              ? "check"
                              : node().status === "failed" || node().status === "interrupted"
                                ? "circle_alert"
                                : node().status === "waiting_approval"
                                  ? "inbox"
                                  : "activity"
                          }
                          size={12}
                          color={
                            node().status === "succeeded"
                              ? t().success
                              : node().status === "failed" || node().status === "interrupted"
                                ? t().warning
                                : t().muted
                          }
                        />
                      }
                    >
                      <Spinner size="sm" />
                    </If>
                    <Text style={text(12, focusedStep() ? 600 : 480, focusedStep() ? t().primary : t().copy)}>
                      {node().label}{node().status === "interrupted" ? ` · ${nodeStatusLabel(node().status)}` : ""}
                    </Text>
                  </ActionButton>
                </View>
              );
            }}
          </Each>
        </View>
      </View>
    </If>
  );
}

/**
 * De-boxed Right-Panel Workflow Step Inspector & Checkpoint Resume (`workflow.resume_from_node`).
 * Zero double-headers, zero nested boxes, 100% localized status & exit metadata.
 */
export function WorkflowStepPanel(p: { c: Client; runId: string }) {
  const { c } = p;
  const resuming = signal(false);
  const msg = signal("");
  const borrowedPath = signal("");
  const planComments = signal<PlanInlineComment[]>([]);
  const commentDraft = signal("");
  const commentBusy = signal(false);

  const nodes = computed<RunNode[]>(() => {
    c.flowRevision();
    return v2RunNodesForRun(p.runId);
  });
  const artifacts = computed<NodeArtifact[]>(() => {
    c.flowRevision();
    return v2NodeArtifactsForRun(p.runId);
  });
  const selectedKey = computed(() => {
    const wanted = c.focusedWorkflowNodeKey();
    if (wanted && nodes().some((n) => n.node_key === wanted)) return wanted;
    return nodes()[0]?.node_key || "";
  });
  const selectedNode = computed(() =>
    nodes().find((n) => n.node_key === selectedKey()),
  );
  const selectedArtifacts = computed(() =>
    artifacts().filter((a) => a.node_key === selectedKey()),
  );

  effect(() => {
    const node = selectedNode();
    if (!node) return;
    queueMicrotask(() => {
      void v2RunPlanCommentsList({ run_id: p.runId, node_id: node.id })
        .then((list) => planComments.set(list))
        .catch(() => {});
    });
  });

  async function reworkNode(nodeKey: string) {
    if (!nodeKey || resuming()) return;
    resuming.set(true);
    msg.set("");
    try {
      await v2RunDagRework({
        run_id: p.runId,
        target_node_key: nodeKey,
        rollback_workspace: true,
      });
      msg.set(
        tr(
          `已回滚快照并退回「${nodeKey}」返工（附带全部行内评注）`,
          `Rolled back snapshot and reworking '${nodeKey}' with inline comments`,
        ),
      );
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      resuming.set(false);
    }
  }

  async function borrowForChat(nodeKey: string) {
    if (resuming()) return;
    resuming.set(true);
    msg.set("");
    try {
      const res = await v2RunDagBorrow({ run_id: p.runId, node_key: nodeKey });
      borrowedPath.set(res.worktree_path || "active");
      msg.set(
        tr(
          "已借用工作区进入对话交互排查；完成后可一键续跑 DAG。",
          "Borrowed worktree for interactive chat; click Resume DAG when ready.",
        ),
      );
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      resuming.set(false);
    }
  }

  async function resumeAfterChat(nodeKey: string) {
    if (!nodeKey || resuming()) return;
    resuming.set(true);
    msg.set("");
    try {
      await v2RunDagResumeAfterChat({ run_id: p.runId, from_node_key: nodeKey });
      borrowedPath.set("");
      msg.set(
        tr(
          `已归还工作区并从「${nodeKey}」继续编排`,
          `Returned worktree and resumed DAG from '${nodeKey}'`,
        ),
      );
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      resuming.set(false);
    }
  }

  async function addInlineComment(nodeId: string) {
    const body = commentDraft().trim();
    if (!body || commentBusy()) return;
    commentBusy.set(true);
    try {
      const created = await v2RunPlanCommentAdd({
        run_id: p.runId,
        node_id: nodeId,
        line: 1,
        comment: body,
      });
      planComments.set([...planComments(), created]);
      commentDraft.set("");
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      commentBusy.set(false);
    }
  }

  async function resumeFromHere(nodeKey: string) {
    if (!nodeKey || resuming()) return;
    resuming.set(true);
    msg.set("");
    try {
      await v2WorkflowResumeFromNode({
        run_id: p.runId,
        from_node_key: nodeKey,
      });
      msg.set(
        tr(
          `已从步骤「${nodeKey}」断点续跑（复用上游已完成产物）`,
          `Resumed from step '${nodeKey}' reusing upstream artifacts`,
        ),
      );
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      resuming.set(false);
    }
  }

  return (
    <If
      when={nodes().length > 0}
      else={
        <Empty
          icon="workflow"
          title={tr("暂无工作流执行记录", "No workflow execution")}
          detail={tr(
            "确认活计划并运行后，可在此查看每步真实产物与断点续跑。",
            "Run a workflow plan to inspect per-step artifacts and resume from any checkpoint.",
          )}
        />
      }
    >
      <View testID="workflow-step-panel" style={{ flex: 1, minHeight: 0 }}>
        {/* Clean Step Switcher Strip */}
        <View
          style={{
            ...row,
            gap: 4,
            flexWrap: "wrap",
            paddingHorizontal: 14,
            paddingVertical: 8,
            borderBottomWidth: 1,
            borderColor: t().line,
            backgroundColor: t().fill,
          }}
        >
          <Each of={nodes()} key={(n) => n.id}>
            {(node) => {
              const active = () => selectedKey() === node().node_key;
              return (
                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID={"wf-panel-node-" + node().node_key}
                  onPress={() => c.focusedWorkflowNodeKey.set(node().node_key)}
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
                  <View
                    style={{
                      width: 6,
                      height: 6,
                      borderRadius: radii.round,
                      backgroundColor:
                        node().status === "succeeded"
                          ? t().success
                          : node().status === "failed"
                            ? t().danger
                            : node().status === "running"
                              ? t().primary
                              : t().muted,
                    }}
                  />
                  <Text style={active() ? text(12, 600) : muted(12, 500)}>
                    {node().label}
                  </Text>
                </ActionButton>
              );
            }}
          </Each>
        </View>

        <If when={msg()}>
          <View
            style={{
              ...row,
              gap: 6,
              paddingHorizontal: 16,
              paddingVertical: 8,
              backgroundColor: t().faint,
              borderBottomWidth: 1,
              borderColor: t().line,
            }}
          >
            <Icon name="check" size={13} color={t().success} />
            <Text style={text(12, 500, t().ink)}>{msg()}</Text>
          </View>
        </If>

        <Scroll style={{ flex: 1 }} contentStyle={{ padding: 16, gap: 14 }}>
          <If when={selectedNode()}>
            {(node) => (
              <View style={{ gap: 14 }}>
                <View style={{ ...row, gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                  <Text style={{ ...text(14, 600), flex: 1 }}>{node().label}</Text>
                  <View style={{ ...row, gap: 5, alignItems: "center" }}>
                    <View
                      style={{
                        width: 6,
                        height: 6,
                        borderRadius: radii.round,
                        backgroundColor:
                          node().status === "succeeded"
                            ? t().success
                            : node().status === "failed"
                              ? t().danger
                              : t().muted,
                      }}
                    />
                    <Text style={muted(12, 500)}>{nodeStatusLabel(node().status)}</Text>
                  </View>
                  <ActionButton
                    variant="outline"
                    size="xs"
                    testID={"wf-resume-" + node().node_key}
                    disabled={resuming()}
                    loading={resuming()}
                    onPress={() => void resumeFromHere(node().node_key)}
                  >
                    {tr("从此步断点续跑", "Resume From Here")}
                  </ActionButton>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID={"wf-rework-" + node().node_key}
                    disabled={resuming()}
                    onPress={() => void reworkNode(node().node_key)}
                  >
                    {tr("回滚并返工", "Rework")}
                  </ActionButton>
                  <If
                    when={borrowedPath()}
                    else={
                      <ActionButton
                        variant="ghost"
                        size="xs"
                        testID={"wf-borrow-" + node().node_key}
                        disabled={resuming()}
                        onPress={() => void borrowForChat(node().node_key)}
                      >
                        {tr("借用至对话", "Borrow in Chat")}
                      </ActionButton>
                    }
                  >
                    <ActionButton
                      variant="default"
                      size="xs"
                      testID={"wf-resume-after-chat-" + node().node_key}
                      disabled={resuming()}
                      onPress={() => void resumeAfterChat(node().node_key)}
                    >
                      {tr("归还并续跑 DAG", "Resume DAG")}
                    </ActionButton>
                  </If>
                </View>

                <If when={selectedArtifacts().length > 0}>
                  <Each of={selectedArtifacts()} key={(a) => a.id}>
                    {(art, idx) => (
                      <View
                        style={{
                          gap: 8,
                          paddingTop: idx() > 0 ? 12 : 0,
                          borderTopWidth: idx() > 0 ? 1 : 0,
                          borderColor: t().line,
                        }}
                      >
                        <View style={{ ...row, gap: 8, alignItems: "center" }}>
                          <Text
                            style={text(
                              12,
                              560,
                              art().verdict === "pass"
                                ? t().success
                                : art().verdict === "fail"
                                  ? t().danger
                                  : t().warning,
                            )}
                          >
                            {tr(`第 ${art().attempt} 次`, `Attempt ${art().attempt}`)} ·{" "}
                            {verdictLabel(art().verdict)}
                          </Text>
                          <If when={art().exit_code != null}>
                            <Text style={muted(11.5)}>
                              {tr(`退出码 ${art().exit_code}`, `Exit ${art().exit_code}`)}
                            </Text>
                          </If>
                        </View>
                        <If when={art().changed_files.length > 0}>
                          <Text style={{ fontFamily: "Menlo", fontSize: 11.5, color: t().muted }}>
                            {tr("改动文件：", "Changed: ")}
                            {art().changed_files.join(", ")}
                          </Text>
                        </If>
                        <TextView
                          markdown={art().summary_md}
                          selectable
                          links="report"
                          options={markdownOptions()}
                          styles={markdownStyles(true)}
                        />
                        <If when={art().stdout_tail}>
                          <View
                            style={{
                              paddingHorizontal: 12,
                              paddingVertical: 10,
                              borderRadius: radii.field,
                              backgroundColor: t().fill,
                            }}
                          >
                            <Text style={{ fontFamily: "Menlo", fontSize: 11.5, lineHeight: 18, color: t().ink }}>
                              {art().stdout_tail}
                            </Text>
                          </View>
                        </If>
                        <If when={art().stderr_tail}>
                          <View
                            style={{
                              paddingHorizontal: 12,
                              paddingVertical: 10,
                              borderRadius: radii.field,
                              backgroundColor: t().fill,
                            }}
                          >
                            <Text
                              style={{ fontFamily: "Menlo", fontSize: 11.5, lineHeight: 18, color: t().warning }}
                            >
                              {art().stderr_tail}
                            </Text>
                          </View>
                        </If>
                      </View>
                    )}
                  </Each>
                </If>

                {/* Wave 3: Inline Plan Review Comments (injected into next Rework cycle) */}
                <View
                  testID="wf-plan-comments"
                  style={{ gap: 8, paddingTop: 12, borderTopWidth: 1, borderColor: t().line }}
                >
                  <Text style={muted(11.5, 600)}>
                    {tr(
                      `行内评注（返工时自动注入 · ${planComments().length}）`,
                      `INLINE COMMENTS (INJECTED ON REWORK · ${planComments().length})`,
                    )}
                  </Text>
                  <If when={planComments().length > 0}>
                    <View style={{ gap: 6 }}>
                      <Each of={planComments()} key={(cm) => cm.id}>
                        {(cm) => (
                          <View
                            style={{
                              paddingHorizontal: 10,
                              paddingVertical: 7,
                              borderRadius: radii.field,
                              backgroundColor: t().fill,
                            }}
                          >
                            <Text style={{ ...text(12, 480, t().ink), lineHeight: 17 }}>
                              {cm().comment}
                            </Text>
                          </View>
                        )}
                      </Each>
                    </View>
                  </If>
                  <View style={{ ...row, gap: 6, alignItems: "center" }}>
                    <View style={{ flex: 1 }}>
                      <Input
                        size="md"
                        testID="wf-plan-comment-input"
                        accessibilityLabel={tr("添加行内评注", "Add inline comment")}
                        placeholder={tr("添加审阅批注，退回返工时将自动带入…", "Add a review note for the next rework cycle…")}
                        value={commentDraft()}
                        onChange={({ value }) => commentDraft.set(value)}
                        onSubmit={() => void addInlineComment(node().id)}
                      />
                    </View>
                    <ActionButton
                      variant="outline"
                      size="sm"
                      testID="wf-plan-comment-add"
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
      </View>
    </If>
  );
}

/**
 * Decision 4A: Live 2-way synced Living Plan Topology Preview & YAML Source Inspector.
 * Replaces the empty v1 FlowPanel trap when clicking "结构与源码" from `LivingPlanCard`.
 */
export function LivingPlanSourcePanel(p: { c: Client; editor: WorkflowEditor }) {
  const { c, editor } = p;
  const plan = computed(() => c.activeLivingPlan());
  const { source: yamlDraft, dirty: yamlDirty, starting, updateSteps } = editor;
  const viewTab = signal<"split" | "yaml">("split");

  function moveStep(idx: number, delta: -1 | 1) {
    const cur = plan();
    if (!cur) return;
    const to = idx + delta;
    if (to < 0 || to >= cur.steps.length) return;
    const copy = [...cur.steps];
    const [moved] = copy.splice(idx, 1);
    copy.splice(to, 0, moved!);
    updateSteps(copy);
  }

  function cycleAgent(stepId: string) {
    const cur = plan();
    if (!cur) return;
    const pool = c.agents().filter((a) => !c.unavailable(a));
    if (!pool.length) return;
    updateSteps(
      cur.steps.map((s) => {
        if (s.id !== stepId || (s.kind !== "agent" && s.kind !== "discuss" && s.kind !== "compare")) {
          return s;
        }
        const i = pool.indexOf(s.agent_id || "");
        return { ...s, agent_id: pool[(i + 1) % pool.length]! };
      }),
    );
  }

  function addStep() {
    const cur = plan();
    if (!cur) return;
    let n = cur.steps.length + 1;
    while (cur.steps.some((s) => s.id === `step_${n}`)) n += 1;
    const lastId = cur.steps[cur.steps.length - 1]?.id;
    const label = tr("补充验证与收尾", "Additional verification");
    updateSteps([
      ...cur.steps,
      {
        id: `step_${n}`,
        kind: "agent",
        label,
        deps: lastId ? [lastId] : [],
        agent_id: c.target() === "auto" ? "claude" : c.target() || "claude",
        prompt: label,
        command: null,
        gate_prompt: null,
        on_fail_target: null,
        read_only: false,
      },
    ]);
  }

  function removeStep(stepId: string) {
    const cur = plan();
    if (!cur || cur.steps.length <= 1) return;
    updateSteps(
      cur.steps
        .filter((s) => s.id !== stepId)
        .map((s) => ({
          ...s,
          deps: s.deps.filter((d) => d !== stepId),
          on_fail_target: s.on_fail_target === stepId ? null : s.on_fail_target,
        })),
    );
  }

  return (
    <If when={plan()}>
      {(draft) => (
        <View testID="living-plan-source-panel" style={{ flex: 1, minHeight: 0 }}>
          {/* Sub-bar */}
          <View
            style={{
              ...row,
              gap: 8,
              paddingHorizontal: 14,
              paddingVertical: 9,
              borderBottomWidth: 1,
              borderColor: t().line,
              backgroundColor: t().fill,
            }}
          >
            <Icon name="workflow" size={14} color={t().primary} />
            <Text style={{ ...text(12.5, 600), flex: 1, numberOfLines: 1 }}>{draft().title}</Text>
            <ActionButton
              variant="ghost"
              size="xs"
              selected={viewTab() === "split"}
              onPress={() => viewTab.set("split")}
              style={[actionLayout.row, { paddingHorizontal: 8, height: 24, backgroundColor: viewTab() === "split" ? t().raised : "transparent" }]}
            >
              <Text style={viewTab() === "split" ? text(11.5, 600) : muted(11.5, 500)}>
                {tr("拓扑 + YAML", "Topology + YAML")}
              </Text>
            </ActionButton>
            <ActionButton
              variant="ghost"
              size="xs"
              selected={viewTab() === "yaml"}
              onPress={() => viewTab.set("yaml")}
              style={[actionLayout.row, { paddingHorizontal: 8, height: 24, backgroundColor: viewTab() === "yaml" ? t().raised : "transparent" }]}
            >
              <Text style={viewTab() === "yaml" ? text(11.5, 600) : muted(11.5, 500)}>
                {tr("纯源码", "YAML Only")}
              </Text>
            </ActionButton>
          </View>

          <Scroll style={{ flex: 1 }} contentStyle={{ padding: 14, gap: 16 }}>
            <If when={viewTab() === "split" && !yamlDirty()}>
              <View style={{ gap: 8 }}>
                <View style={{ ...row, gap: 8, alignItems: "center" }}>
                  <Text style={{ ...muted(11.5, 600), flex: 1 }}>
                    {tr(`执行拓扑（${draft().steps.length} 步）`, `EXECUTION TOPOLOGY (${draft().steps.length})`)}
                  </Text>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID="living-plan-source-add"
                    onPress={addStep}
                    style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6 }]}
                  >
                    <Icon name="plus" size={12} color={t().primary} />
                    <Text style={text(11.5, 520, t().primary)}>{tr("添加步骤", "Add Step")}</Text>
                  </ActionButton>
                </View>

                <View
                  style={{
                    borderRadius: radii.field,
                    borderWidth: 1,
                    borderColor: t().line,
                    overflow: "hidden",
                    backgroundColor: t().raised,
                  }}
                >
                  <Each of={draft().steps} key={(s) => s.id}>
                    {(step, idx) => (
                      <View
                        style={{
                          paddingHorizontal: 12,
                          paddingVertical: 10,
                          gap: 6,
                          borderTopWidth: idx() > 0 ? 1 : 0,
                          borderColor: t().line,
                        }}
                      >
                        <View style={{ ...row, gap: 8, alignItems: "center" }}>
                          <View
                            style={{
                              width: 20,
                              height: 20,
                              borderRadius: radii.round,
                              backgroundColor: t().primarySubtle,
                              alignItems: "center",
                              justifyContent: "center",
                            }}
                          >
                            <Text style={{ fontFamily: "Menlo", fontSize: 10.5, fontWeight: 600, color: t().primary }}>
                              {idx() + 1}
                            </Text>
                          </View>
                          <Text style={{ ...text(12.5, 560), flex: 1, numberOfLines: 1 }}>{step().label}</Text>
                          <Text style={{ ...muted(11, 520), fontFamily: "Menlo" }}>{kindText(step().kind)}</Text>
                          <If when={idx() > 0}>
                            <IconButton
                              icon="arrow_up"
                              size={11}
                              label={tr("上移", "Move up")}
                              action={() => moveStep(idx(), -1)}
                            />
                          </If>
                          <If when={idx() < draft().steps.length - 1}>
                            <IconButton
                              icon="arrow_down"
                              size={11}
                              label={tr("下移", "Move down")}
                              action={() => moveStep(idx(), 1)}
                            />
                          </If>
                          <If when={draft().steps.length > 1}>
                            <IconButton
                              icon="x"
                              size={11}
                              label={tr("删除步骤", "Remove")}
                              action={() => removeStep(step().id)}
                            />
                          </If>
                        </View>
                        <View style={{ ...row, gap: 8, paddingLeft: 28, flexWrap: "wrap", alignItems: "center" }}>
                          <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().muted }}>{step().id}</Text>
                          <If when={step().deps.length > 0}>
                            <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().muted }}>
                              ← {step().deps.join(", ")}
                            </Text>
                          </If>
                          <If when={step().on_fail_target}>
                            <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().warning }}>
                              ↺ {tr("失败回退 ", "on_fail → ")}
                              {step().on_fail_target}
                            </Text>
                          </If>
                          <View style={{ flex: 1 }} />
                          <If when={step().agent_id}>
                            <ActionButton
                              variant="ghost"
                              size="xs"
                              onPress={() => cycleAgent(step().id)}
                              style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6, height: 22 }]}
                            >
                              <AgentMark id={step().agent_id!} size={12} />
                              <Text style={text(11.5, 500, t().copy)}>{nameOf(step().agent_id!)}</Text>
                            </ActionButton>
                          </If>
                        </View>
                      </View>
                    )}
                  </Each>
                </View>
              </View>
            </If>

            {/* 2-Way Synced YAML Source */}
            <View style={{ gap: 8 }}>
              <View style={{ ...row, gap: 8, alignItems: "center" }}>
                <Text style={{ ...muted(11.5, 600), flex: 1 }}>
                  {tr("工作流 YAML 源码（双向同步）", "WORKFLOW YAML SOURCE (2-WAY SYNC)")}
                </Text>
                <If when={yamlDirty()} else={
                  <If when={editor.history().past.length > 0}>
                    <ActionButton variant="ghost" size="xs" testID="living-plan-source-undo"
                      disabled={starting()} onPress={() => editor.restore("undo")}>
                      {tr("撤销", "Undo")}
                    </ActionButton>
                  </If>
                }>
                  <ActionButton variant="ghost" size="xs" testID="living-plan-discard-yaml"
                    onPress={() => yamlDraft.set(draft().yaml_source)}>
                    {tr("还原", "Revert")}
                  </ActionButton>
                  <ActionButton
                    variant="outline"
                    size="xs"
                    testID="living-plan-apply-yaml"
                    disabled={starting() || !editor.validation()?.parsed}
                    onPress={editor.applySource}
                  >
                    {tr("应用源码变更", "Apply YAML")}
                  </ActionButton>
                </If>
              </View>
              <Textarea
                testID="living-plan-yaml-editor"
                accessibilityLabel={tr("工作流 YAML 源码", "Workflow YAML source")}
                value={yamlDraft()}
                disabled={starting()}
                onChange={({ value }) => yamlDraft.set(value)}
                style={{
                  minHeight: viewTab() === "yaml" ? 360 : 210,
                }}
              />
            </View>
          </Scroll>

          {/* Footer */}
          <View
            style={{
              ...row,
              gap: 8,
              paddingHorizontal: 14,
              paddingVertical: 10,
              borderTopWidth: 1,
              borderColor: t().line,
              backgroundColor: t().paper,
            }}
          >
            <Text style={{ ...muted(11.5), flex: 1, numberOfLines: 1 }}>
              {yamlDirty()
                ? tr("有未应用的源码修改", "Unsynced YAML edits")
                : tr("拓扑与聊天活计划卡实时同步", "Synced with inline Living Plan")}
            </Text>
            <ActionButton
              variant="default"
              size="sm"
              testID="living-plan-source-confirm"
              disabled={starting() || !editor.canRun()}
              loading={starting()}
              onPress={() => void editor.run()}
            >
              {tr("确认并开始", "Confirm & Run")}
            </ActionButton>
          </View>
        </View>
      )}
    </If>
  );
}
