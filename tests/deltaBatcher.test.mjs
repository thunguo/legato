import assert from "node:assert/strict";
import test from "node:test";
import { PushEventBatcher } from "../ui/stores/deltaBatcher.ts";

test("PushEventBatcher coalesces burst run_delta chunks into one smooth frame", async () => {
  const flushes = [];
  const batcher = new PushEventBatcher((batch) => flushes.push(batch), 25);

  for (let i = 0; i < 200; i += 1) {
    batcher.enqueue({
      event: "run_delta",
      data: {
        run_id: "r1",
        node_id: "n1",
        thread_id: "t1",
        agent_id: "claude",
        chunk: "x",
        done: false,
      },
    });
  }

  // Wait for the single 25ms coalesced frame flush
  await new Promise((resolve) => setTimeout(resolve, 45));
  assert.equal(flushes.length, 1);
  assert.equal(flushes[0].length, 1);
  assert.equal(flushes[0][0].data.chunk.length, 200);
  batcher.dispose();
});

test("PushEventBatcher flushes structural updates immediately in exact order", () => {
  const flushes = [];
  const batcher = new PushEventBatcher((batch) => flushes.push(batch), 50);

  batcher.enqueue({
    event: "run_delta",
    data: {
      run_id: "r1",
      node_id: "n1",
      thread_id: "t1",
      agent_id: "claude",
      chunk: "hello ",
      done: false,
    },
  });
  batcher.enqueue({
    event: "run_delta",
    data: {
      run_id: "r1",
      node_id: "n1",
      thread_id: "t1",
      agent_id: "claude",
      chunk: "world",
      done: false,
    },
  });
  // Structural update must flush immediately without waiting 50ms
  batcher.enqueue({
    event: "run_updated",
    data: {
      id: "r1",
      thread_id: "t1",
      shape: "single",
      status: "succeeded",
      isolation_mode: "direct_snapshot",
      prompt: "hi",
      primary_agent_id: "claude",
      workflow_def_id: null,
      base_snapshot_id: null,
      summary_md: "hello world",
      error_code: null,
      error_detail: null,
      started_at: 1,
      finished_at: 2,
      created_at: 1,
      updated_at: 2,
    },
  });

  assert.equal(flushes.length, 1);
  assert.equal(flushes[0].length, 2);
  assert.equal(flushes[0][0].event, "run_delta");
  assert.equal(flushes[0][0].data.chunk, "hello world");
  assert.equal(flushes[0][1].event, "run_updated");
  batcher.dispose();
});
