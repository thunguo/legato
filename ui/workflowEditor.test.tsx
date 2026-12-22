import { expect, open, test } from "nsh/test";
import type { RunStartParams, WorkflowDef, WorkflowValidateResult } from "./generated/protocol.ts";

const workflow: WorkflowDef = {
  name: "Deploy", description: "", isolation: "read_only", clean_session_per_step: true,
  defer_worktree_until_write: false,
  nodes: [
    { id: "build", kind: "command", label: "Build", command: "make", join_policy: "all_success",
      read_only: false, routes: [{ route_key: "green", target_node_id: "ship" }] },
    { id: "ship", kind: "command", label: "Ship", command: "deploy", deps: ["build"],
      join_policy: "any_success", read_only: false,
      on_fail: { target_node_key: "build", max_retries: 4, inject: ["stderr"] } },
  ],
};

function response(severity?: "error" | "warning"): WorkflowValidateResult {
  return {
    parsed: workflow,
    validation: {
      valid: severity !== "error", topological_order: ["build", "ship"],
      issues: severity ? [{
        code: "WORKFLOW_INVALID", severity, node_id: "ship", detail: "Gate bypass via build → ship",
        suggested_fix: { kind: "insert_gate_before", node_id: "ship" },
      }] : [],
    },
  };
}

async function fixture(validate: (yaml: string) => WorkflowValidateResult | Promise<WorkflowValidateResult>) {
  const sources: string[] = [];
  const runs: RunStartParams[] = [];
  const ok = (data: unknown) => JSON.stringify({ ok: true, data });
  const app = await open("../WorkflowEditor.fixture.tsx", {
    width: 1260, height: 900, platform: "macos",
    modules: {
      "legato-native": {
        "Daemon.subscribe": () => ok({ subscription_id: "mock" }),
        "Daemon.nextEvent": () => ok({ closed: true }),
        "Daemon.unsubscribe": () => ok({}),
        "Daemon.call": async (method: string, raw: string) => {
          if (method === "thread.create") return ok({ id: "thread" });
          if (method === "run.start") {
            runs.push(JSON.parse(raw));
            return ok({ run: { id: "run", thread_id: "thread" } });
          }
          if (method === "workspace.list") return ok({ workspaces: [{ id: "ws", root_path: "/workspace" }] });
          if (method === "workflow.validate") {
            const params = JSON.parse(raw);
            if (params.workspace_id !== "ws") throw new Error("Wrong workspace");
            sources.push(params.yaml_source);
            return ok(await validate(params.yaml_source));
          }
          return ok({});
        },
      },
    },
  });
  return { app, sources, runs };
}

test("Living Plan and Canvas insert Gate, revalidate, undo byte-for-byte and redo", async () => {
  const { app, sources, runs } = await fixture((yaml) => response(yaml.includes("gate_before_ship") ? undefined : "error"));
  await app.waitFor("id:living-plan-fix-gate-ship");
  const original = sources[0];
  expect(app.enabled("id:living-plan-confirm")).toBe(false);
  await app.press("id:living-plan-fix-gate-ship");
  await app.waitFor("id:living-plan-step-gate_before_ship");
  expect(app.shows("id:living-plan-fix-gate-ship")).toBe(false);
  expect(app.enabled("id:living-plan-confirm")).toBe(false);
  await app.waitUntil(() => app.enabled("id:living-plan-confirm"));
  const gated = sources.at(-1)!;
  expect(gated).toContain('"target_node_id":"gate_before_ship"');
  expect(gated).toContain('deps: ["gate_before_ship"]');
  expect(gated).toContain('deps: ["build"]');
  expect(gated).toContain('join_policy: "any_success"');
  expect(gated).toContain("max_retries: 4");
  await app.press("id:living-plan-undo");
  await app.waitFor("id:living-plan-fix-gate-ship");
  expect(sources.at(-1)).toBe(original);
  await app.press("id:living-plan-open-canvas");
  await app.waitFor("id:canvas-fix-gate-ship");
  await app.press("id:canvas-fix-gate-ship");
  await app.waitFor("id:v2-canvas-node-gate_before_ship");
  await app.waitUntil(() => app.enabled("id:canvas-confirm-run"));
  expect(sources.at(-1)).toBe(gated);
  await app.press("id:v2-canvas-undo");
  await app.waitFor("id:canvas-fix-gate-ship");
  expect(sources.at(-1)).toBe(original);
  expect(app.shows("id:v2-canvas-node-gate_before_ship")).toBe(false);
  await app.press("id:v2-canvas-redo");
  await app.waitUntil(() => app.enabled("id:canvas-confirm-run"));
  expect(sources.at(-1)).toBe(gated);
  await app.press("id:canvas-confirm-run");
  await app.waitUntil(() => runs.length === 1);
  expect(runs[0].workflow_yaml).toBe(gated);
  expect(runs[0].isolation_mode).toBe("read_only");
});

test("Validation failure blocks run and retry permits warnings", async () => {
  let attempt = 0;
  const { app, runs } = await fixture(() => {
    if (++attempt === 1) throw new Error("offline");
    return response("warning");
  });
  await app.waitFor("id:living-plan-validation-retry");
  expect(app.enabled("id:living-plan-confirm")).toBe(false);
  await app.press("id:living-plan-validation-retry");
  await app.waitFor("id:living-plan-fix-gate-ship");
  expect(app.enabled("id:living-plan-confirm")).toBe(true);
  await app.press("id:living-plan-fix-gate-ship");
  expect(app.enabled("id:living-plan-confirm")).toBe(false);
  await app.press("id:living-plan-undo");
  await app.waitFor("id:living-plan-fix-gate-ship");
  expect(runs.length).toBe(0);
});

test("A delayed success cannot clear a newer error for the same YAML", async () => {
  let fail = false;
  const { app, runs, sources } = await fixture(() => response(fail ? "error" : undefined));
  await app.press("id:race");
  await app.waitUntil(() => app.enabled("id:request-again"));
  expect(app.enabled("id:race-run")).toBe(false);
  fail = true;
  await app.press("id:request-again");
  await app.waitUntil(() => app.enabled("id:release-first"));
  expect(sources.at(-1)).toBe(sources.at(-2));
  await app.press("id:release-first");
  await app.waitUntil(() => !app.enabled("id:request-again"));
  expect(app.enabled("id:race-run")).toBe(false);
  expect(app.enabled("id:release-first")).toBe(true);
  expect(runs.length).toBe(0);
});

test("Unapplied and malformed source cannot run the previously validated workflow", async () => {
  const { app, runs, sources } = await fixture((yaml) => yaml.includes("invalid") ? {
    parsed: null, validation: { valid: false, topological_order: [], issues: [
      { code: "WORKFLOW_INVALID", severity: "error", node_id: null, detail: "Invalid YAML" },
    ] },
  } : response());
  await app.waitUntil(() => app.enabled("id:living-plan-confirm"));
  await app.press("id:living-plan-open-canvas");
  await app.waitUntil(() => app.enabled("id:canvas-confirm-run"));
  await app.press("id:canvas-mode-source");
  await app.waitFor("id:living-plan-yaml-editor");
  const field = "id:living-plan-yaml-editor";
  await app.clear(field);
  expect(app.enabled("id:canvas-confirm-run")).toBe(false);
  expect(app.enabled("id:living-plan-source-confirm")).toBe(false);
  await app.type(field, "invalid: [");
  await app.waitFor("id:canvas-validation-strip");
  expect(app.enabled("id:living-plan-apply-yaml")).toBe(false);
  expect(app.enabled("id:living-plan-source-confirm")).toBe(false);
  expect(app.enabled("id:v2-canvas-save-wf")).toBe(false);
  await app.press("id:living-plan-discard-yaml");
  await app.waitUntil(() => app.enabled("id:living-plan-source-confirm"));
  expect(sources.at(-1)).toBe(sources[0]);
  expect(runs.length).toBe(0);
});

test("a delayed suggestion cannot reappear after replacing the draft with a short question", async () => {
  const { app, runs } = await fixture(() => response());
  await app.press("id:race");
  await app.waitUntil(() => app.enabled("id:replace-draft"));
  await app.press("id:replace-draft");
  await app.waitFor("新的问题");
  await app.press("id:release-intent");
  await app.waitUntil(() => app.enabled("id:draft-value"));
  expect(app.shows("id:intent-shape-bar")).toBe(false);
  expect(app.shows("新的问题")).toBe(true);
  expect(runs.length).toBe(0);
});
