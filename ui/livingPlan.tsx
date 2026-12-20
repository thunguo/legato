import { Badge, Button as ActionButton, Spinner } from "nsh-longbridge";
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

function kindBadgeLabel(kind: LivingPlanStep["kind"]): string {
  switch (kind) {
    case "command":
      return tr("命令验证", "Verify");
    case "gate":
      return tr("人工确认", "Gate");
    case "discuss":
      return tr("多模型讨论", "Discuss");
    case "compare":
      return tr("并行对比", "Compare");
    default:
      return tr("执行", "Agent");
  }
}

/**
 * D10 Inline Living Plan Card above the composer:
 * - Natural-language workflow triggers pause 1 step here so the user can swap agents,
 *   remove a step, or tweak in place before pressing "确认并开始".
 */
export function LivingPlanCard(p: { c: Client }) {
  const { c } = p;
  const starting = signal(false);

  const plan = computed<LivingPlanDraft | null>(() => c.activeLivingPlan());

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
            gap: 10,
            padding: 14,
            borderRadius: radii.sheet,
            borderWidth: 1,
            borderColor: t().primary + "44",
            backgroundColor: t().fill,
          }}
        >
          <View style={{ ...row, gap: 8, flexWrap: "wrap" }}>
            <Icon name="workflow" size={14} color={t().primary} />
            <Text style={{ ...text(13, 600), flex: 1, numberOfLines: 1 }}>
              {tr("活计划草案 · ", "Living Plan · ")}
              {draft().title}
            </Text>
            <If when={draft().based_on_habit}>
              <Badge variant="secondary">
                {tr("按你的习惯预填", "Matched your habit")}
              </Badge>
            </If>
            <IconButton
              id="living-plan-dismiss"
              icon="x"
              size={13}
              label={tr("取消计划", "Dismiss Plan")}
              action={() => c.activeLivingPlan.set(null)}
            />
          </View>

          <View style={{ gap: 6 }}>
            <Each of={draft().steps} key={(s) => s.id}>
              {(step, idx) => (
                <View
                  testID={"living-plan-step-" + step().id}
                  style={{
                    ...row,
                    gap: 8,
                    paddingHorizontal: 10,
                    paddingVertical: 7,
                    borderRadius: radii.field,
                    borderWidth: 1,
                    borderColor: t().line,
                    backgroundColor: t().raised,
                  }}
                >
                  <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().muted }}>
                    {idx() + 1}.
                  </Text>
                  <Badge variant="outline">{kindBadgeLabel(step().kind)}</Badge>
                  <Text style={{ ...text(12.5, 520), flex: 1, numberOfLines: 1 }}>
                    {step().label}
                  </Text>
                  <If when={step().on_fail_target}>
                    <Badge variant="secondary">
                      {tr("失败自动自愈", "Auto Self-Heal")}
                    </Badge>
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
                      <Text style={text(11.5, 520)}>{nameOf(step().agent_id!)}</Text>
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

          <View style={{ ...row, gap: 8, justifyContent: "flex-end", flexWrap: "wrap" }}>
            <Text style={{ ...muted(11.5), flex: 1 }}>
              {tr(
                "点击执行者可原地切换，也可直接在下方用自然语言微调步骤",
                "Click an agent to swap inline, or adjust steps via natural language below",
              )}
            </Text>
            <ActionButton
              variant="outline"
              size="sm"
              testID="living-plan-open-canvas"
              onPress={() => c.openFlow()}
            >
              {tr("画布编辑", "Open Canvas")}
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
 * Compact collapsible DAG progress bar embedded inside a Workflow turn in main chat.
 * Clicking any step drills down into `WorkflowStepPanel` in the right panel (`flow` tab).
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

  return (
    <If when={nodes().length > 0}>
      <View
        testID={"workflow-progress-" + p.runId}
        style={{
          gap: 8,
          paddingHorizontal: 12,
          paddingVertical: 10,
          borderRadius: radii.sheet,
          borderWidth: 1,
          borderColor: t().line,
          backgroundColor: t().fill,
        }}
      >
        <View style={{ ...row, gap: 8 }}>
          <Icon name="workflow" size={14} color={t().primary} />
          <Text style={{ ...text(12.5, 600), flex: 1 }}>
            {tr(
              `工作流进度 · ${doneCount()}/${nodes().length} 步完成`,
              `Workflow · ${doneCount()}/${nodes().length} steps completed`,
            )}
          </Text>
          <ActionButton
            variant="ghost"
            size="xs"
            testID={"workflow-drilldown-" + p.runId}
            onPress={() => c.openWorkflowRun(p.runId)}
          >
            <Text style={text(12, 520, t().primary)}>
              {tr("步骤产物与续跑 ↗", "Artifacts & Resume ↗")}
            </Text>
          </ActionButton>
        </View>
        <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
          <Each of={nodes()} key={(n) => n.id}>
            {(node) => (
              <ActionButton
                variant="outline"
                size="xs"
                testID={"wf-step-pill-" + node().node_key}
                onPress={() => c.openWorkflowRun(p.runId, node().node_key)}
                style={[actionLayout.row, { ...row, gap: 5, paddingHorizontal: 7 }]}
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
                <Text style={text(11.5, 500)}>{node().label}</Text>
              </ActionButton>
            )}
          </Each>
        </View>
      </View>
    </If>
  );
}

/**
 * Right-panel Workflow Step Drill-Down & Checkpoint Resume (`workflow.resume_from_node`).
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
        <View
          style={{
            ...row,
            gap: 6,
            flexWrap: "wrap",
            padding: 12,
            borderBottomWidth: 1,
            borderColor: t().line,
          }}
        >
          <Each of={nodes()} key={(n) => n.id}>
            {(node) => (
              <ActionButton
                variant={selectedKey() === node().node_key ? "default" : "outline"}
                size="xs"
                testID={"wf-panel-node-" + node().node_key}
                onPress={() => c.focusedWorkflowNodeKey.set(node().node_key)}
              >
                {node().label}
              </ActionButton>
            )}
          </Each>
        </View>

        <If when={msg()}>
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
            <Text style={text(12, 500, t().ink)}>{msg()}</Text>
          </View>
        </If>

        <Scroll style={{ flex: 1 }} contentStyle={{ padding: 14, gap: 12 }}>
          <If when={selectedNode()}>
            {(node) => (
              <View style={{ gap: 10 }}>
                <View style={{ ...row, gap: 8, flexWrap: "wrap" }}>
                  <Text style={{ ...text(14, 600), flex: 1 }}>{node().label}</Text>
                  <Badge variant="outline">{node().status}</Badge>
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
                    {(art) => (
                      <View
                        style={{
                          gap: 6,
                          padding: 10,
                          borderRadius: radii.field,
                          borderWidth: 1,
                          borderColor: t().line,
                          backgroundColor: t().fill,
                        }}
                      >
                        <View style={{ ...row, gap: 6 }}>
                          <Badge
                            variant={
                              art().verdict === "pass"
                                ? "secondary"
                                : art().verdict === "fail"
                                  ? "destructive"
                                  : "outline"
                            }
                          >
                            {tr(`第 ${art().attempt} 次`, `Attempt ${art().attempt}`)} ·{" "}
                            {art().verdict}
                          </Badge>
                          <If when={art().exit_code != null}>
                            <Text style={muted(11.5)}>exit {art().exit_code}</Text>
                          </If>
                        </View>
                        <If when={art().changed_files.length > 0}>
                          <Text style={muted(11.5)}>
                            {tr("改动文件：", "Changed: ")}
                            {art().changed_files.join(", ")}
                          </Text>
                        </If>
                        <Text style={{ ...text(12.5, 420, t().copy), lineHeight: 19 }}>
                          {art().summary_md}
                        </Text>
                        <If when={art().stdout_tail}>
                          <View
                            style={{
                              padding: 8,
                              borderRadius: radii.inner,
                              backgroundColor: t().raised,
                            }}
                          >
                            <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().ink }}>
                              {art().stdout_tail}
                            </Text>
                          </View>
                        </If>
                        <If when={art().stderr_tail}>
                          <View
                            style={{
                              padding: 8,
                              borderRadius: radii.inner,
                              backgroundColor: t().raised,
                            }}
                          >
                            <Text
                              style={{ fontFamily: "Menlo", fontSize: 11, color: t().warning }}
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
