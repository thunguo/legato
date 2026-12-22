import assert from "node:assert/strict";
import test from "node:test";
import { currentInterruption, interruptionEpoch, latestRun } from "../ui/stores/runResume.ts";
import { countActionableAttention, countUnreadActivity } from "../ui/stores/inboxLogic.ts";

const notice = {
  kind: "run_interrupted", id: "notice-3", status: "unread", blocking: false, run_id: "run",
  thread_id: "thread", resolver_ref: "3", evidence_json: "{}", read_at: null,
};
const interrupted = { id: "run", thread_id: "thread", status: "interrupted", shape: "single", run_epoch: 3, updated_at: 20 };

test("reading an interruption does not resume it or create a blocking item", () => {
  assert.equal(countActionableAttention([notice]), 0);
  assert.equal(countUnreadActivity([notice]), 1);
  assert.equal(currentInterruption(notice), true);
  const read = { ...notice, status: "read", read_at: 123 };
  assert.equal(currentInterruption(read, interrupted), true);
  assert.equal(countUnreadActivity([read]), 0);
  for (const fields of [{ status: "expired" }, { status: "resolved" }, { blocking: true }, { run_id: null }, { thread_id: "wrong" }]) {
    assert.equal(currentInterruption({ ...notice, ...fields }, interrupted), false);
  }
  assert.equal(currentInterruption(notice, { ...interrupted, shape: "discuss" }), false);
  assert.equal(currentInterruption({ ...notice, kind: "run_completed" }, interrupted), true);
});

test("resume beats late snapshots, delayed pushes and repeated interruption notices", () => {
  const queued = { ...interrupted, status: "queued", run_epoch: 4, updated_at: 22 };
  const running = { ...queued, status: "running", run_epoch: 5, updated_at: 23 };
  assert.equal(latestRun(undefined, interrupted), interrupted);
  assert.equal(latestRun(interrupted, queued), queued);
  assert.equal(latestRun(queued, { ...interrupted, updated_at: 99 }), queued);
  assert.equal(latestRun(running, queued), running);
  assert.equal(latestRun(running, { ...running, updated_at: 1 }), running);
  for (const status of ["queued", "running", "waiting_approval", "succeeded", "failed", "cancelled"]) {
    assert.equal(currentInterruption(notice, { ...queued, status }), false);
  }
  const later = { ...interrupted, run_epoch: 6 };
  assert.equal(currentInterruption(notice, later), false);
  assert.equal(currentInterruption({ ...notice, resolver_ref: "6" }, later), true);
  assert.equal(interruptionEpoch({ ...notice, resolver_ref: null, evidence_json: '{"run_epoch":6}' }), 6);
  assert.equal(interruptionEpoch({ ...notice, resolver_ref: null, evidence_json: "bad" }), undefined);
});
