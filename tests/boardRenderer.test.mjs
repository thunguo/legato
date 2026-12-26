import test from "node:test";
import assert from "node:assert/strict";
import { Script, runInNewContext } from "node:vm";
import { protocolScript } from "../ui/boardRenderer/protocol.ts";
import { rendererLabPage } from "../ui/boardRenderer/page.ts";
import { examples } from "../ui/boardRenderer/examples.ts";

const { mergeScene, snapshotAt, validateLayout } = runInNewContext(
  protocolScript + "\n({mergeScene, snapshotAt, validateLayout})",
);
const scenario = name => examples.find(x => x.id === name);
const frame = (name, n) => snapshotAt(scenario(name), n);

test("the offline WebView embeds data separately from its executable bundle", () => {
  for (const theme of ["light", "dark"]) {
    const page = rendererLabPage(theme);
    assert.ok(page.includes('data-theme="' + theme + '"'));
    assert.ok(page.includes("default-src 'none'"));
    assert.doesNotMatch(page, /<script[^>]+src=|<iframe|<link /i);
    const scripts = [...page.matchAll(/<script\b[^>]*>([\s\S]*?)<\/script>/g)];
    assert.equal(scripts.length, 2);
    assert.doesNotMatch(scripts[0][1], /</);
    assert.deepEqual(JSON.parse(scripts[0][1]), examples);
    new Script(scripts[1][1]);
  }
});

test("all six examples replay deterministically and expose all standard components plus HTML", () => {
  assert.deepEqual(examples.map(x => x.id), ["weather","performance","instances","search","parallel","bezier"]);
  const types = new Set();
  let frames = 0;
  for (const example of examples) {
    let scene = null;
    for (const [i, step] of example.steps.entries()) {
      const old = JSON.stringify(scene);
      const next = mergeScene(scene, step.patch);
      assert.equal(JSON.stringify(scene), old);
      assert.deepEqual(next, snapshotAt(example, i));
      for (const id of validateLayout(next.layout, next.components)) types.add(next.components[id].type);
      assert.ok(step.caption && step.title);
      scene = next;
      frames++;
    }
  }
  assert.equal(frames, 21);
  assert.deepEqual([...types].sort(), ["callout","chart","checklist","graph","html","metric","progress","suggestions","text","topics"]);
});

test("data, layout and combined patches keep IDs stable without appending old panels", () => {
  const start = frame("performance", 2);
  const updated = mergeScene(start, { components: { latency: { data: { value: 11 } } } });
  assert.equal(updated.layout, start.layout);
  assert.equal(updated.components.flow, start.components.flow);
  assert.equal(start.components.latency.data.value, 208);
  assert.equal(updated.components.latency.data.unit, "ms");
  const moved = mergeScene(updated, { layout: { panel: "heading" } });
  assert.deepEqual([...validateLayout(moved.layout, moved.components)], ["heading"]);
  const restored = mergeScene(moved, { layout: { row: ["heading", "latency"], ratio: [2, 1] } });
  assert.equal(restored.components.latency, updated.components.latency);
  const end = mergeScene(start, scenario("performance").steps[3].patch);
  assert.equal(end.components.latency.data.value, 11);
  assert.equal(end.components.goal.data.value, 50);
  assert.equal(validateLayout(end.layout, end.components).has("goal"), false);
});

test("a replacement list drops removed items and each projection agrees during a retry", () => {
  const statuses = [];
  for (let i = 0; i < 4; i++) {
    const { pipeline, checks, passed } = frame("parallel", i).components;
    for (const item of checks.data.items) {
      const node = pipeline.data.nodes.find(n => n.id === item.id);
      assert.equal(node.status, item.status);
      assert.equal(node.attempt, item.attempt);
    }
    const ui = checks.data.items.find(x => x.id === "ui");
    statuses.push([ui.status, ui.attempt, passed.data.value]);
  }
  assert.deepEqual(statuses, [["running",1,1],["failed",1,2],["running",2,2],["done",2,3]]);
  const old = frame("parallel", 1);
  const next = mergeScene(old, { components: { checks: { data: { items: [old.components.checks.data.items[0]] } } } });
  assert.equal(next.components.checks.data.items.length, 1);
  assert.equal(old.components.checks.data.items.length, 4);
});

test("invalid layout or data rejects the whole update without changing the previous scene", () => {
  const old = frame("performance", 1);
  const copy = JSON.stringify(old);
  const change = { goal: { data: { value: 99 } } };
  for (const layout of ["missing", { row: ["goal","goal"] }, { row: [] }, { row:["goal"], ratio:[0] },
    { row:["goal"], ratio:[1,2] }, { panel:"goal", column:["heading"] }, { panel:"flow", ratio:[1] }]) {
    assert.throws(() => mergeScene(old, { layout, components: change }));
  }
  for (const components of [
    { orphan: { data: {} } }, { goal: { type: "text", data: { text: "wrong" } } },
    { goal: { data: { value: "50" } } }, { topics: { data: { focus: "missing" } } },
    { flow: { data: { edges: [{ from: "entry", to: "missing" }] } } },
    { x: { type: "progress", data: { label: "test", value: 4, total: 3 } } },
    { x: { type: "chart", data: { kind: "ring", value: 120 } } },
    { x: { type: "chart", data: { kind: "pie", values: [{label:"A", value:-1}] } } },
    JSON.parse('{"__proto__":{"type":"text","data":{"text":"x"}}}'),
  ]) assert.throws(() => mergeScene(old, { components }));
  assert.equal(JSON.stringify(old), copy);
});
