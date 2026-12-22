import assert from "node:assert/strict";
import test from "node:test";
import {
  insertGateBefore,
  workflowDraft,
  workflowWithSteps,
} from "../ui/canvasLogic.ts";

const workflow = {
  name: "Promote: 'canary'", description: "line one\nline two", isolation: "direct_snapshot",
  clean_session_per_step: true, defer_worktree_until_write: true, frozen_fingerprint: "v1",
  nodes: [
    { id: "gate_before_ship", kind: "compare", participants: ["codex", "claude"],
      model: "reviewer", prompt: "One\n  two", read_only: true, join_policy: "all_success",
      routes: [{ json_pointer: "/ok", equals: "yes", target_node_id: "ship" },
        { route_key: "cancel", target_node_id: "stop" }] },
    { id: "review", kind: "agent", agent: "codex", model: "model", read_only: true,
      join_policy: "all_success", routes: [{ route_key: "ship", target_node_id: "ship" }] },
    { id: "ship", kind: "command", deps: ["gate_before_ship", "review"], read_only: false,
      label: "Ship", command: "deploy --label 'a: b'\n# literal", max_reworks: 7,
      routes: [{ route_key: "done", target_node_id: "stop" }],
      on_fail: { target_node_key: "review", max_retries: 5, inject: ["stderr", "failing_tests"] } },
    { id: "stop", kind: "gate", deps: ["ship"], gate_prompt: "Done?", read_only: true, join_policy: "all_success" },
  ],
};

for (const join of ["all_success", "any_success", "none_failed_min_one_success"]) {
  test(`Gate takes ${join} join and all incoming routes without rewriting outgoing edges`, () => {
    const def = structuredClone(workflow);
    def.nodes[2].join_policy = join;
    const original = structuredClone(def);
    const { workflow: edited, gateId } = insertGateBefore(def, "ship", "Approval", "Approve?");
    assert.deepEqual(def, original);
    assert.equal(gateId, "gate_before_ship_2");
    const [compare, review, gate, ship, stop] = edited.nodes;
    assert.deepEqual(compare.routes[0], { ...def.nodes[0].routes[0], target_node_id: gateId });
    assert.deepEqual(compare.routes[1], def.nodes[0].routes[1]);
    assert.deepEqual(review.routes, [{ route_key: "ship", target_node_id: gateId }]);
    assert.deepEqual(gate, { id: gateId, kind: "gate", deps: def.nodes[2].deps, label: "Approval",
      gate_prompt: "Approve?", join_policy: join, read_only: true });
    assert.deepEqual(ship, { ...def.nodes[2], join_policy: "all_success", deps: [gateId] });
    assert.deepEqual(stop, def.nodes[3]);
    const draft = workflowDraft({ id: "draft", thread_id: "thread", created_at: 1 }, edited);
    assert.deepEqual(draft.steps[2].deps, def.nodes[2].deps);
    assert.deepEqual(draft.steps[3].deps, [gateId]);
    const changed = workflowWithSteps(edited, draft.steps.map((step) =>
      step.id === "ship" ? { ...step, label: "Publish" } : step));
    const output = workflowDraft(draft, changed).yaml_source;
    assert.equal(edited.frozen_fingerprint, undefined);
    assert.equal(workflowWithSteps(def, draft.steps).frozen_fingerprint, undefined);
    assert.doesNotMatch(output, /frozen_fingerprint/);
    for (const [key, value] of Object.entries(workflow)) {
      if (key !== "nodes" && key !== "frozen_fingerprint") assert.ok(output.includes(`${key}: ${JSON.stringify(value)}`));
    }
    for (const value of [compare.participants, compare.routes, review.model, compare.prompt, ship.command,
      ship.max_reworks, ship.on_fail.inject, ship.on_fail.max_retries, ship.routes, "Publish"]) {
      assert.ok(output.includes(JSON.stringify(value)), `missing ${JSON.stringify(value)}`);
    }
  });
}

test("Root Gate handles absent dependencies and refuses ambiguous, missing or Gate targets", () => {
  const root = { ...workflow, nodes: [{ id: "root", kind: "command", command: "deploy", join_policy: "all_success" }] };
  const insert = (def, id) => insertGateBefore(def, id, "Label", "Prompt");
  const { workflow: edited } = insert(root, "root");
  assert.deepEqual(edited.nodes[0].deps, []);
  assert.deepEqual(edited.nodes[1].deps, ["gate_before_root"]);
  assert.equal(insert(edited, "gate_before_root"), null);
  assert.equal(insert(edited, "gone"), null);
  assert.equal(insert({ ...root, nodes: [...root.nodes, ...root.nodes] }, "root"), null);
});
