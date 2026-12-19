import assert from "node:assert/strict";
import test from "node:test";
import {
  applyPushEvent,
  createEmptyRuntimeView,
} from "../ui/stores/pushReducer.ts";

test("pushReducer accumulates live RunDelta chunks and flushes on RunNode completion", () => {
  let state = {
    ...createEmptyRuntimeView(),
    activeThreadId: "thr_1",
  };

  state = applyPushEvent(state, {
    event: "run_delta",
    data: {
      run_id: "run_1",
      node_id: "node_1",
      thread_id: "thr_1",
      agent_id: "claude",
      chunk: "Hello ",
      done: false,
    },
  });
  state = applyPushEvent(state, {
    event: "run_delta",
    data: {
      run_id: "run_1",
      node_id: "node_1",
      thread_id: "thr_1",
      agent_id: "claude",
      chunk: "Legato v2",
      done: false,
    },
  });

  assert.equal(state.streamingBuffers.node_1, "Hello Legato v2");

  state = applyPushEvent(state, {
    event: "run_node_updated",
    data: {
      id: "node_1",
      run_id: "run_1",
      node_key: "answer",
      kind: "agent",
      label: "Claude",
      agent_id: "claude",
      model: "claude-sonnet-4-6",
      status: "succeeded",
      deps: [],
      worktree_path: null,
      input_text: "hi",
      output_md: "Hello Legato v2",
      exit_code: 0,
      tokens_in: 10,
      tokens_out: 20,
      cost_usd: 0,
      error_code: null,
      started_at: 1,
      finished_at: 2,
    },
  });

  assert.equal(state.nodes.length, 1);
  assert.equal(state.nodes[0].output_md, "Hello Legato v2");
  assert.equal(state.streamingBuffers.node_1, undefined);
});

test("pushReducer updates approvals and filters foreign thread messages", () => {
  let state = {
    ...createEmptyRuntimeView(),
    activeThreadId: "thr_active",
  };

  state = applyPushEvent(state, {
    event: "message_created",
    data: {
      id: "msg_other",
      thread_id: "thr_other",
      run_id: null,
      node_id: null,
      role: "user",
      agent_id: null,
      content_md: "ignored",
      created_at: 1,
    },
  });
  assert.equal(state.messages.length, 0);

  state = applyPushEvent(state, {
    event: "approval_changed",
    data: {
      id: "appr_1",
      run_id: "run_1",
      node_id: "node_gate",
      thread_id: "thr_other",
      kind: "human_gate",
      title: "Approve release",
      summary: "All tests passed",
      workspace_label: "Legato · v2",
      payload_json: "{}",
      status: "pending",
      decision_json: null,
      decided_by: null,
      created_at: 1,
      resolved_at: null,
    },
  });
  assert.equal(state.approvals.length, 1);
  assert.equal(state.approvals[0].workspace_label, "Legato · v2");
});
