import test from "node:test";
import assert from "node:assert/strict";
import {
  applyCanvasLink,
  CANVAS_NODE_H,
  CANVAS_NODE_W,
  computeGraphBounds,
  computeMinimapProjection,
  computeSpatialLayout,
  createBlankCanvasDraft,
  createCanvasHistory,
  hitTestNodeAtPoint,
  parseWorkflowYamlToDraft,
  portAnchors,
  pushCanvasHistory,
  redoCanvasHistory,
  serializeDraftToYaml,
  undoCanvasHistory,
  wouldCreateCycle,
} from "../ui/canvasLogic.ts";

test("computeSpatialLayout supports TB and LR orientations with barycenter ordering", () => {
  const nodes = [
    { id: "root", deps: [] },
    { id: "left", deps: ["root"] },
    { id: "right", deps: ["root"] },
    { id: "join", deps: ["left", "right"] },
  ];
  const tb = computeSpatialLayout(nodes, "TB");
  assert.equal(tb.length, 4);
  const tbMap = new Map(tb.map((n) => [n.id, n]));
  assert.ok(tbMap.get("root").y < tbMap.get("left").y);
  assert.equal(tbMap.get("left").y, tbMap.get("right").y);
  assert.ok(tbMap.get("left").y < tbMap.get("join").y);

  const lr = computeSpatialLayout(nodes, "LR");
  const lrMap = new Map(lr.map((n) => [n.id, n]));
  assert.ok(lrMap.get("root").x < lrMap.get("left").x);
  assert.equal(lrMap.get("left").x, lrMap.get("right").x);
  assert.ok(lrMap.get("left").x < lrMap.get("join").x);
});

test("applyCanvasLink blocks cycles on deps while allowing backward on_fail self-heal arcs", () => {
  const draft = createBlankCanvasDraft("thr_1", "claude", "Demo", "Research", "Implement");
  const withVerify = [
    ...draft.steps,
    {
      id: "verify",
      kind: "command",
      label: "Cargo Test",
      deps: ["implement"],
      agent_id: null,
      prompt: null,
      command: "cargo test --workspace",
      gate_prompt: null,
      on_fail_target: null,
      read_only: false,
    },
  ];

  // Adding verify -> research as normal dependency would create a cycle
  assert.equal(wouldCreateCycle(withVerify, "verify", "research"), true);
  const blocked = applyCanvasLink(withVerify, "verify", "research", "dep");
  assert.equal(blocked.changed, false);
  assert.equal(blocked.action, "cycle_blocked");

  // Adding verify -> implement as on_fail self-heal loop MUST succeed!
  const healed = applyCanvasLink(withVerify, "verify", "implement", "on_fail");
  assert.equal(healed.changed, true);
  assert.equal(healed.action, "linked");
  assert.equal(healed.steps.find((s) => s.id === "verify").on_fail_target, "implement");

  // Calling again toggles off
  const unhealed = applyCanvasLink(healed.steps, "verify", "implement", "on_fail");
  assert.equal(unhealed.action, "unlinked");
  assert.equal(unhealed.steps.find((s) => s.id === "verify").on_fail_target, null);
});

test("portAnchors, hitTestNodeAtPoint, and minimap projection compute accurate screen geometry", () => {
  const screen = new Map([
    ["a", { x: 100, y: 80 }],
    ["b", { x: 100, y: 240 }],
  ]);
  const tbAnchors = portAnchors(screen.get("a"), 1, "TB");
  assert.equal(tbAnchors.output.x, 100 + CANVAS_NODE_W / 2);
  assert.equal(tbAnchors.output.y, 80 + CANVAS_NODE_H);

  const lrAnchors = portAnchors(screen.get("a"), 1, "LR");
  assert.equal(lrAnchors.output.x, 100 + CANVAS_NODE_W);
  assert.equal(lrAnchors.output.y, 80 + CANVAS_NODE_H / 2);

  assert.equal(hitTestNodeAtPoint(screen, 1, { x: 160, y: 260 }, "a"), "b");
  assert.equal(hitTestNodeAtPoint(screen, 1, { x: 160, y: 100 }, "a"), null);

  const positioned = computeSpatialLayout(
    [{ id: "a", deps: [] }, { id: "b", deps: ["a"] }],
    "TB",
  );
  const bounds = computeGraphBounds(positioned);
  const mini = computeMinimapProjection(positioned, bounds, 600, 500, 1, { x: 0, y: 0 }, 132, 84);
  assert.equal(mini.nodeRects.length, 2);
  assert.ok(mini.viewportRect.w > 0 && mini.viewportRect.h > 0);
});

test("canvas undo/redo history preserves exact step snapshots", () => {
  let hist = createCanvasHistory();
  hist = pushCanvasHistory(hist, ["a"]);
  hist = pushCanvasHistory(hist, ["a", "b"]);
  const u1 = undoCanvasHistory(hist, ["a", "b", "c"]);
  assert.deepEqual(u1.value, ["a", "b"]);
  const u2 = undoCanvasHistory(u1.history, u1.value);
  assert.deepEqual(u2.value, ["a"]);
  const r1 = redoCanvasHistory(u2.history, u2.value);
  assert.deepEqual(r1.value, ["a", "b"]);
});

test("parseWorkflowYamlToDraft and serializeDraftToYaml roundtrip read_only and on_fail cleanly", () => {
  const draft = createBlankCanvasDraft("thr_9", "codex", "RPI Flow", "Research", "Implement");
  const steps = [
    ...draft.steps,
    {
      id: "verify",
      kind: "command",
      label: "Run Tests",
      deps: ["implement"],
      agent_id: null,
      prompt: null,
      command: "cargo test --workspace",
      gate_prompt: null,
      on_fail_target: "implement",
      read_only: false,
    },
  ];
  const yaml = serializeDraftToYaml(draft, steps);
  const parsed = parseWorkflowYamlToDraft(yaml, { threadId: "thr_9" });
  assert.ok(parsed);
  assert.equal(parsed.title, "RPI Flow");
  assert.equal(parsed.steps.length, 3);
  assert.equal(parsed.steps[0].read_only, true);
  assert.equal(parsed.steps[2].on_fail_target, "implement");
  assert.deepEqual(parsed.steps[2].deps, ["implement"]);
});
