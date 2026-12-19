import assert from "node:assert/strict";
import test from "node:test";
import {
  appendDagNode,
  computeDagLayers,
  removeDagNode,
  toggleDagDependency,
} from "../ui/stores/dagLogic.ts";

test("computeDagLayers places independent sibling nodes in the same parallel layer", () => {
  const layers = computeDagLayers([
    { id: "lint", kind: "command", command: "cargo clippy" },
    { id: "test", kind: "command", command: "cargo test" },
    { id: "triage", kind: "agent", deps: ["lint", "test"], prompt: "Summarize" },
    { id: "gate", kind: "gate", deps: ["triage"], gate_prompt: "Approve?" },
  ]);

  assert.equal(layers.length, 3);
  assert.deepEqual(
    layers[0].map((n) => n.id),
    ["lint", "test"],
  );
  assert.deepEqual(
    layers[1].map((n) => n.id),
    ["triage"],
  );
  assert.deepEqual(
    layers[2].map((n) => n.id),
    ["gate"],
  );
});

test("appendDagNode, toggleDagDependency, and removeDagNode maintain clean DAG edges", () => {
  let def = {
    name: "Demo",
    description: "",
    isolation: "worktree_cow",
    nodes: [{ id: "plan", kind: "agent", prompt: "Plan" }],
  };

  def = appendDagNode(def, "command");
  assert.equal(def.nodes.length, 2);
  assert.deepEqual(def.nodes[1].deps, ["plan"]);

  def = appendDagNode(def, "gate");
  assert.equal(def.nodes.length, 3);
  const gateId = def.nodes[2].id;

  // Toggle self-dependency is safely ignored
  def = toggleDagDependency(def, gateId, gateId);
  assert.ok(!def.nodes[2].deps?.includes(gateId));

  // Removing middle node cleans up dangling deps cleanly
  const cmdId = def.nodes[1].id;
  def = removeDagNode(def, cmdId);
  assert.equal(def.nodes.length, 2);
  assert.deepEqual(def.nodes[1].deps, []);
});
