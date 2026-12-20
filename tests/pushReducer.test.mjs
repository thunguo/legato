import assert from "node:assert/strict";
import test from "node:test";
import {
  applyPushEvent,
  createEmptyRuntimeView,
} from "../ui/stores/pushReducer.ts";

test("thread_updated replaces the displayed title in place without interrupting a running chat", () => {
  const thread = { id: "t", title: "你好", title_source: "placeholder", active_run_id: "r" };
  let state = { ...createEmptyRuntimeView(), activeThreadId: "t", threads: [thread], streamingBuffers: { n: "partial" } };
  for (const [title, title_source] of [["日常问候", "generated"], ["我的会话", "manual"]]) {
    state = applyPushEvent(state, { event: "thread_updated", data: { ...thread, title, title_source } });
    assert.deepEqual(state.threads, [{ ...thread, title, title_source }]);
    assert.equal(state.activeThreadId, "t");
    assert.equal(state.streamingBuffers.n, "partial");
  }
  const lateRun = { ...thread, title: "日常问候", title_source: "generated", active_run_id: null };
  state = applyPushEvent(state, { event: "thread_updated", data: lateRun });
  assert.deepEqual(state.threads, [{ ...lateRun, title: "我的会话", title_source: "manual" }]);
});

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

test("pushReducer updates attention items, follow-up messages, and filters foreign thread messages", () => {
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
      tag: null,
      created_at: 1,
    },
  });
  assert.equal(state.messages.length, 0);

  state = applyPushEvent(state, {
    event: "attention_changed",
    data: {
      id: "attn_1",
      kind: "human_gate",
      blocking: true,
      status: "pending",
      version: 1,
      workspace_id: "ws_1",
      workspace_name: "Legato · v2",
      thread_id: "thr_other",
      thread_title: "Release check",
      run_id: "run_1",
      node_id: "node_gate",
      agent_id: "claude",
      slot_key: "claude:official",
      title: "Approve release",
      original_input: "Run release check and publish",
      question: "All tests passed — proceed with release?",
      consequence: "Publishes tag v2.0",
      evidence_json: "{}",
      options: [],
      allow_free_input: true,
      allow_similar_key: null,
      group_key: null,
      supports_inline_note: true,
      decision: null,
      delivery_state: "none",
      delivery_error: null,
      expire_reason: null,
      summary: null,
      summary_state: "none",
      summary_error: null,
      messages: [],
      read_at: null,
      created_at: 1,
      updated_at: 1,
      resolved_at: null,
    },
  });
  assert.equal(state.attentionItems.length, 1);
  assert.equal(state.attentionItems[0].workspace_name, "Legato · v2");

  state = applyPushEvent(state, {
    event: "attention_message_added",
    data: {
      id: "amsg_1",
      item_id: "attn_1",
      role: "user",
      content: "Did clippy pass too?",
      agent_id: "claude",
      slot_key: "claude:official",
      mode: "bypass",
      status: "answered",
      answer: "Yes, zero warnings.",
      bypass_run_id: "run_bypass_1",
      client_request_id: "req_ask_1",
      created_at: 2,
      answered_at: 3,
    },
  });
  assert.equal(state.attentionItems[0].messages.length, 1);
  assert.equal(state.attentionItems[0].messages[0]?.answer, "Yes, zero warnings.");
});

test("pushReducer tracks Live Context Spine handoff receipts and Magpie setup progress", () => {
  let state = createEmptyRuntimeView();
  state = applyPushEvent(state, {
    event: "handoff_prepared",
    data: {
      run_id: "run_handoff",
      thread_id: "thr_1",
      from_agent_id: "claude",
      to_agent_id: "codex",
      mode: "cross_agent_packet",
      rules_count: 3,
      diff_files_count: 2,
      summary_preview: "Synced context claude -> codex",
      created_at: 100,
    },
  });
  assert.equal(state.handoffsByRun.run_handoff?.mode, "cross_agent_packet");
  assert.equal(state.handoffsByRun.run_handoff?.to_agent_id, "codex");

  state = applyPushEvent(state, {
    event: "agent_setup_progress",
    data: {
      agent_id: "codex",
      action: "login",
      stage: "running",
      line: "Visit https://auth.openai.com/device",
      auth_url: "https://auth.openai.com/device",
      exit_code: null,
    },
  });
  assert.equal(state.setupLogsByAgent.codex?.length, 1);
  assert.equal(
    state.setupLogsByAgent.codex?.[0]?.auth_url,
    "https://auth.openai.com/device",
  );
});

test("pushReducer streams OSC-133 terminal chunks and finalizes completed TerminalBlock", () => {
  let state = createEmptyRuntimeView();
  state = applyPushEvent(state, {
    event: "terminal_output",
    data: {
      block_id: "term_1",
      workspace_id: "ws_1",
      chunk: "Compiling...\n",
      done: false,
    },
  });
  assert.equal(state.terminalBuffers.term_1, "Compiling...\n");

  state = applyPushEvent(state, {
    event: "terminal_block_updated",
    data: {
      id: "term_1",
      workspace_id: "ws_1",
      command: "cargo test",
      output: "Compiling...\nAll passed\n",
      exit_code: 0,
      running: false,
      started_at: 1,
      finished_at: 2,
    },
  });
  assert.equal(state.terminalBlocks.length, 1);
  assert.equal(state.terminalBlocks[0].exit_code, 0);
  assert.equal(state.terminalBuffers.term_1, undefined);
});
