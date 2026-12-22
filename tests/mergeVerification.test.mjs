import assert from "node:assert/strict";
import test from "node:test";
import { mergeFailureFromError, mergeGate, mergeDecision } from "../ui/mergeLogic.ts";

const token = "1a".repeat(32);
const header = `merge_verification_failed patch_id=patch-3 token=${token}`;
const log = "test command failed\nsee src/main.rs";
const rpc = (detail, code = "PATCH_APPLY_CONFLICT") => ({ rpcError: { detail, code } });

test("merge recovery preserves adoption or the exact hunk subset and strips the header", () => {
  const err = rpc(`${header}\n${log}`);
  const expected = { patch_id: "patch-3", token, log };
  assert.deepEqual(mergeFailureFromError(err, { patchId: "patch-3" }), expected);
  assert.deepEqual(mergeFailureFromError(err, { adoptCandidate: true }), { ...expected, adopt_candidate: true });
  const hunkIds = ["main.rs#2", "api.rs#1"];
  const selected = mergeFailureFromError(err, { patchId: "patch-3", hunkIds });
  hunkIds.splice(0);
  assert.deepEqual(selected, { ...expected, hunk_ids: ["main.rs#2", "api.rs#1"] });
});

test("only a structured matching verification failure offers force or repair", () => {
  for (const err of [new Error(header), rpc(header, "UNAUTHORIZED"), rpc("patch conflict"), rpc(`command output\n${header}`), rpc(header + "1"), rpc(header.slice(0, -1))]) {
    assert.equal(mergeFailureFromError(err, {}), undefined);
  }
  assert.equal(mergeFailureFromError(rpc(header), { patchId: "different" }), undefined);
});

const gate = {
  kind: "human_gate", status: "pending", blocking: true,
  evidence_json: JSON.stringify({ kind: "merge_verification_failed", log }),
  options: [
    { id: "ai_repair", action: "answer" }, { id: "cancel", action: "deny" },
    { id: "force_merge", action: "allow", high_impact: true },
  ],
};

test("workflow decisions bind an offered ID to one action, regardless of option order", () => {
  assert.deepEqual(mergeGate(gate), { log });
  for (const { id, action } of gate.options) {
    assert.deepEqual(mergeDecision(gate, id), { action, selected_option_ids: [id] });
    assert.equal(mergeDecision({ ...gate, status: "resolved" }, id), undefined);
    assert.equal(mergeDecision({ ...gate, options: [] }, id), undefined);
    assert.equal(mergeDecision({ ...gate, kind: "permission" }, id), undefined);
  }
  assert.equal(mergeDecision({ ...gate, options: [{ id: "force_merge", action: "answer" }] }, "force_merge"), undefined);
  assert.equal(mergeGate({ ...gate, evidence_json: "{}", options: [] }), undefined);
  assert.deepEqual(mergeGate({ ...gate, evidence_json: "[" }), { log: "" });
});
