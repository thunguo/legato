import assert from "node:assert/strict";
import test from "node:test";
import {
  countActionableAttention,
  countUnreadActivity,
  findOldestBlockingItem,
  groupAttentionEntries,
  isActionableAttention,
  moveInboxCursor,
  resolveInboxShortcut,
  sortActionableAttention,
} from "../ui/stores/inboxLogic.ts";
import { evaluateNotificationGates } from "../ui/stores/notifyLogic.ts";

function makeItem(overrides = {}) {
  return {
    id: "attn_1",
    kind: "permission",
    blocking: true,
    status: "pending",
    version: 1,
    workspace_id: "ws_1",
    workspace_name: "Legato",
    thread_id: "thr_1",
    thread_title: "Refactor auth",
    run_id: "run_1",
    node_id: "node_1",
    agent_id: "claude",
    slot_key: "claude:official",
    title: "Write src/auth.rs",
    original_input: "Refactor auth",
    question: "Allow Write?",
    consequence: null,
    evidence_json: "{}",
    options: [],
    allow_free_input: false,
    allow_similar_key: "claude:Write",
    supports_inline_note: true,
    decision: null,
    delivery_error: null,
    expire_reason: null,
    summary: null,
    summary_state: "none",
    summary_error: null,
    read_at: null,
    created_at: 100,
    updated_at: 100,
    resolved_at: null,
    ...overrides,
  };
}

test("Linear-style keyboard shortcuts resolve cleanly", () => {
  assert.equal(resolveInboxShortcut("j"), "next");
  assert.equal(resolveInboxShortcut("ArrowDown"), "next");
  assert.equal(resolveInboxShortcut("k"), "prev");
  assert.equal(resolveInboxShortcut("ArrowUp"), "prev");
  assert.equal(resolveInboxShortcut("Enter", { metaKey: true }), "approve");
  assert.equal(
    resolveInboxShortcut("Enter", { metaKey: true, shiftKey: true }),
    "approve_similar",
  );
  assert.equal(
    resolveInboxShortcut("Enter", { ctrlKey: true, shiftKey: true }),
    "approve_similar",
  );
  assert.equal(resolveInboxShortcut("r"), "reject");
  assert.equal(resolveInboxShortcut("Escape"), "clear");
  // Plain Enter without modifier should not trigger accidental approval
  assert.equal(resolveInboxShortcut("Enter"), null);
});

test("inbox cursor wraps cleanly across pending approval IDs", () => {
  const ids = ["a1", "a2", "a3"];
  assert.equal(moveInboxCursor(ids, null, "next"), "a1");
  assert.equal(moveInboxCursor(ids, "a1", "next"), "a2");
  assert.equal(moveInboxCursor(ids, "a3", "next"), "a1");
  assert.equal(moveInboxCursor(ids, "a1", "prev"), "a3");
  assert.equal(moveInboxCursor([], null, "next"), null);
});

test("actionable badge counts ONLY pending/needs_redo blocking items and never activity notifications", () => {
  const items = [
    makeItem({ id: "p1", blocking: true, status: "pending" }),
    makeItem({ id: "p2", blocking: true, status: "needs_redo" }),
    makeItem({ id: "p3", blocking: true, status: "awaiting_delivery" }),
    makeItem({ id: "p4", blocking: true, status: "resolved" }),
    makeItem({ id: "p5", blocking: true, status: "expired" }),
    makeItem({ id: "a1", kind: "run_completed", blocking: false, status: "resolved", read_at: null }),
    makeItem({ id: "a2", kind: "handoff_done", blocking: false, status: "resolved", read_at: 200 }),
  ];
  assert.equal(isActionableAttention(items[0]), true);
  assert.equal(isActionableAttention(items[1]), true);
  assert.equal(isActionableAttention(items[2]), true);
  assert.equal(isActionableAttention(items[3]), false);
  assert.equal(isActionableAttention(items[5]), false);
  // Badge strictly counts pending + needs_redo blocking items (2)
  assert.equal(countActionableAttention(items), 2);
  // Activity unread count is tracked separately (1)
  assert.equal(countUnreadActivity(items), 1);
});

test("groupAttentionEntries collapses consecutive same-run pending permissions only", () => {
  const items = [
    makeItem({ id: "p1", kind: "permission", run_id: "run_a", status: "pending" }),
    makeItem({ id: "p2", kind: "permission", run_id: "run_a", status: "pending" }),
    makeItem({ id: "q1", kind: "question", run_id: "run_a", status: "pending" }),
    makeItem({ id: "p3", kind: "permission", run_id: "run_b", status: "pending" }),
  ];
  const groups = groupAttentionEntries(items);
  assert.equal(groups.length, 3);
  assert.equal(groups[0].isPermissionGroup, true);
  assert.equal(groups[0].items.length, 2);
  assert.equal(groups[0].key, "perm-group:run_a");
  assert.equal(groups[1].isPermissionGroup, false);
  assert.equal(groups[1].primary.id, "q1");
  assert.equal(groups[2].isPermissionGroup, false);
  assert.equal(groups[2].primary.id, "p3");
});

test("sortActionableAttention ranks unseen ahead of seen and oldest-waiting first (RankSeen)", () => {
  const items = [
    makeItem({ id: "seen_old", seen_at: 500, created_at: 10 }),
    makeItem({ id: "unseen_new", seen_at: null, created_at: 300 }),
    makeItem({ id: "unseen_old", seen_at: null, created_at: 50 }),
    makeItem({ id: "seen_new", seen_at: 600, created_at: 200 }),
  ];
  const sorted = sortActionableAttention(items);
  assert.deepEqual(
    sorted.map((x) => x.id),
    ["unseen_old", "unseen_new", "seen_old", "seen_new"],
  );
  assert.equal(findOldestBlockingItem(items)?.id, "unseen_old");
});

test("5-gate notification filter suppresses micro-turns and zero-tool replies while keeping blocking audible", () => {
  const baseOpts = { enabled: true, windowFocused: false, alreadyNotified: false };
  // Blocking item -> audible
  assert.deepEqual(
    evaluateNotificationGates(makeItem({ blocking: true, status: "pending" }), baseOpts),
    { allow: true, silent: false },
  );
  // Focused window -> suppressed
  assert.equal(
    evaluateNotificationGates(makeItem({ blocking: true, status: "pending" }), { ...baseOpts, windowFocused: true }).allow,
    false,
  );
  // Micro-turn completion (<10s) -> suppressed
  assert.equal(
    evaluateNotificationGates(
      makeItem({ blocking: false, kind: "run_completed", summary_state: "ready", run_duration_ms: 4_200, tool_calls_count: 3 }),
      baseOpts,
    ).reason,
    "micro_turn",
  );
  // Zero-tool pure chat completion -> suppressed
  assert.equal(
    evaluateNotificationGates(
      makeItem({ blocking: false, kind: "run_completed", summary_state: "ready", run_duration_ms: 25_000, tool_calls_count: 0 }),
      baseOpts,
    ).reason,
    "zero_tools",
  );
  // Real tool-bearing long completion -> allowed & strictly SILENT
  assert.deepEqual(
    evaluateNotificationGates(
      makeItem({ blocking: false, kind: "run_completed", summary_state: "ready", run_duration_ms: 25_000, tool_calls_count: 4 }),
      baseOpts,
    ),
    { allow: true, silent: true },
  );
});
