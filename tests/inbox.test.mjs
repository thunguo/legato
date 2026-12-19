import assert from "node:assert/strict";
import test from "node:test";
import {
  moveInboxCursor,
  resolveInboxShortcut,
} from "../ui/stores/inboxLogic.ts";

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
