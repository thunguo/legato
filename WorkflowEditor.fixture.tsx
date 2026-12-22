import { mount, signal, View } from "nsh";
import { Button } from "nsh-longbridge";
import { createWorkflowEditor } from "./ui/workflowEditor";
import { v2WorkflowValidate } from "./ui/v2Bridge";
import type { Client } from "./ui/client";
import type { LivingPlanDraft } from "./ui/generated/protocol.ts";
import { GraphCanvasV2 } from "./ui/graphCanvasV2";
import { IntentShapeBar } from "./ui/flowControls";
import { LivingPlanCard } from "./ui/livingPlan";

// NSH awaits a native mock before accepting more actions. Hold the first result
// inside the app instead, so a second request can really finish before it.
function RaceFixture(props: { c: Client }) {
  let release: (() => void) | undefined;
  const held = signal(false);
  const editor = createWorkflowEditor(props.c, props.c.activeLivingPlan, async (yaml, workspace) => {
    const result = await v2WorkflowValidate(yaml, workspace);
    if (!release) {
      await new Promise<void>((resolve) => {
        release = resolve;
        held.set(true);
      });
      held.set(false);
    }
    return result;
  });
  return (
    <View>
      <Button testID="request-again" onPress={editor.retry} disabled={!held()}>Retry</Button>
      <Button testID="release-first" onPress={() => release?.()} disabled={!editor.errorCount()}>Release</Button>
      <Button testID="race-run" disabled={!editor.canRun()} onPress={editor.run}>Run</Button>
    </View>
  );
}

function IntentRaceFixture() {
  const draft = signal("记住我的偏好");
  const held = signal(false);
  let release: (() => void) | undefined;
  const c = {
    draft, sid: () => 0, busy: () => false, planning: () => false, choice: () => ({ plan: false }),
    current: () => null, target: () => "codex",
  } as unknown as Client;
  return <View>
    <Button testID="replace-draft" disabled={!held()} onPress={() => draft.set("新的问题")}>Edit</Button>
    <Button testID="release-intent" disabled={!held()} onPress={() => release?.()}>Release</Button>
    <Button testID="draft-value" disabled={held()}>{draft()}</Button>
    <IntentShapeBar c={c} analyze={async () => {
      await new Promise<void>(resolve => { release = resolve; held.set(true); });
      held.set(false);
      return { suggestion: { suggested_shape: "dag", confidence: 1, agents: [], reason: "过期建议" } };
    }}/>
  </View>;
}

// Mount the production views and bridge with no session, live agent, or file-system dependencies.
mount(() => {
  const canvas = signal(false);
  const race = signal(false);
  const plan: LivingPlanDraft = {
    id: "plan", thread_id: "thread", created_at: 1, title: "Deploy", description: "",
    steps: [
      { id: "build", kind: "command", command: "make", label: "Build", deps: [], read_only: false },
      { id: "ship", kind: "command", command: "deploy", label: "Ship", deps: ["build"], read_only: false },
    ],
    yaml_source: `# keep on undo
name: Deploy
isolation: read_only
clean_session_per_step: true
nodes:
- id: build
  kind: command
  label: Build
  command: make
  routes: [{route_key: green, target_node_id: ship}]
- id: ship
  kind: command
  label: Ship
  command: deploy
  deps:
    - build
  join_policy: any_success
  on_fail: {target_node_key: build, max_retries: 4, inject: [stderr]}
`,
  };
  const c = {
    activeLivingPlan: signal<LivingPlanDraft | null>(plan), activeWorkflowRunId: signal(""),
    focusedWorkflowNodeKey: signal(""), flowRevision: signal(0), error: signal(""),
    visiblePanel: canvas, tab: () => "flow", show: () => canvas.set(true),
    switchTo: () => {}, openWorkflowRun: () => canvas.set(false),
    sid: () => 0, cwd: () => "/workspace", agents: () => [], target: () => "auto",
  } as unknown as Client;
  return (
    <View style={{ flex: 1 }}>
      <If when={race()} else={
        <View style={{ flex: 1 }}>
          <Button testID="race" onPress={() => race.set(true)}>Test overlapping requests</Button>
          <If when={canvas()} else={<LivingPlanCard c={c} />}>
            <GraphCanvasV2 c={c} />
          </If>
        </View>
      }>
        <RaceFixture c={c} />
        <IntentRaceFixture />
      </If>
    </View>
  );
});
