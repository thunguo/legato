import { Button as ActionButton, Input, Spinner } from "nsh-longbridge";
import { View, Text, Scroll, signal, computed } from "nsh";
import type {
  LivingPlanDraft,
  LivingPlanStep,
  NodeArtifact,
  RunNode,
} from "./generated/protocol.ts";
import { actionLayout, radii } from "./design";
import { AgentMark } from "./agentMark";
import { Empty, Icon, IconButton, muted, row, text, theme as t } from "./common";
import { tr } from "./i18n/index.ts";
import { nameOf, type Client } from "./client";
import {
  v2NodeArtifactsForRun,
  v2RunNodesForRun,
  v2RunStart,
  v2ThreadUuidForSession,
  v2WorkflowResumeFromNode,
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
  const starting = signal(false);
  const editingStepId = signal("");
  const editingText = signal("");

  const plan = computed<LivingPlanDraft | null>(() => c.activeLivingPlan());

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
    const nextYaml = rebuildYamlFromSteps(cur, nextSteps);
    c.activeLivingPlan.set({ ...cur, steps: nextSteps, yaml_source: nextYaml });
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
    const nextYaml = rebuildYamlFromSteps(cur, nextSteps);
    c.activeLivingPlan.set({ ...cur, steps: nextSteps, yaml_source: nextYaml });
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
    const nextYaml = rebuildYamlFromSteps(cur, nextSteps);
    c.activeLivingPlan.set({ ...cur, steps: nextSteps, yaml_source: nextYaml });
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
    const nextYaml = rebuildYamlFromSteps(cur, nextSteps);
    c.activeLivingPlan.set({ ...cur, steps: nextSteps, yaml_source: nextYaml });
  }

  async function confirmAndStart() {
    const cur = plan();
    const threadUuid = v2ThreadUuidForSession(c.sid());
    if (!cur || !threadUuid || starting()) return;
    starting.set(true);
    try {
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

  return (
    <If when={plan()}>
      {(draft) => (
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
                  <Text style={{ ...muted(11.5, 520), width: 32 }}>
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
              onPress={() => c.openFlow()}
            >
              {tr("画布编辑", "Canvas")}
            </ActionButton>
            <ActionButton
              variant="default"
              size="sm"
              testID="living-plan-confirm"
              disabled={starting()}
              loading={starting()}
              onPress={() => void confirmAndStart()}
            >
              {tr("确认并开始", "Confirm & Run")}
            </ActionButton>
          </View>
        </View>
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
                              : node().status === "failed"
                                ? "circle_alert"
                                : node().status === "waiting_approval"
                                  ? "inbox"
                                  : "activity"
                          }
                          size={12}
                          color={
                            node().status === "succeeded"
                              ? t().success
                              : node().status === "failed"
                                ? t().warning
                                : t().muted
                          }
                        />
                      }
                    >
                      <Spinner size="sm" />
                    </If>
                    <Text style={text(12, focusedStep() ? 600 : 480, focusedStep() ? t().primary : t().copy)}>
                      {node().label}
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
                        <Text style={{ ...text(13, 420, t().copy), lineHeight: 21 }}>
                          {art().summary_md}
                        </Text>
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
              </View>
            )}
          </If>
        </Scroll>
      </View>
    </If>
  );
}

function rebuildYamlFromSteps(draft: LivingPlanDraft, steps: LivingPlanStep[]): string {
  const lines: string[] = [
    `name: ${JSON.stringify(draft.title)}`,
    `description: ${JSON.stringify(draft.description)}`,
    `isolation: worktree_cow`,
    `nodes:`,
  ];
  for (const s of steps) {
    lines.push(`  - id: ${s.id}`);
    lines.push(`    kind: ${s.kind}`);
    lines.push(`    label: ${JSON.stringify(s.label)}`);
    if (s.deps.length > 0) {
      lines.push(`    deps: [${s.deps.join(", ")}]`);
    }
    if (s.agent_id) lines.push(`    agent: ${s.agent_id}`);
    if (s.prompt) lines.push(`    prompt: ${JSON.stringify(s.prompt)}`);
    if (s.command) lines.push(`    command: ${JSON.stringify(s.command)}`);
    if (s.gate_prompt) lines.push(`    gate_prompt: ${JSON.stringify(s.gate_prompt)}`);
    if (s.on_fail_target) {
      lines.push(`    on_fail:`);
      lines.push(`      target_node_key: ${s.on_fail_target}`);
      lines.push(`      max_retries: 2`);
      lines.push(`      inject: [stderr, failing_tests]`);
    }
  }
  return lines.join("\n") + "\n";
}
