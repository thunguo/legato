import assert from "node:assert/strict";
import test from "node:test";
import {
  collectAllHunkIds,
  setFilePatchPick,
  toggleFileHunks,
  toggleHunkSelection,
} from "../ui/stores/fuseLogic.ts";

const sampleFiles = [
  {
    path: "arch.rs",
    status: "modified",
    additions: 2,
    deletions: 2,
    hunks: [
      {
        hunk_id: "arch.rs#0",
        file_path: "arch.rs",
        header: "@@ -1,3 +1,3 @@",
        old_start: 1,
        old_lines: 3,
        new_start: 1,
        new_lines: 3,
        additions: 1,
        deletions: 1,
        lines: [],
      },
      {
        hunk_id: "arch.rs#1",
        file_path: "arch.rs",
        header: "@@ -10,3 +10,3 @@",
        old_start: 10,
        old_lines: 3,
        new_start: 10,
        new_lines: 3,
        additions: 1,
        deletions: 1,
        lines: [],
      },
    ],
  },
  {
    path: "tests.rs",
    status: "modified",
    additions: 1,
    deletions: 1,
    hunks: [
      {
        hunk_id: "tests.rs#0",
        file_path: "tests.rs",
        header: "@@ -1,1 +1,1 @@",
        old_start: 1,
        old_lines: 1,
        new_start: 1,
        new_lines: 1,
        additions: 1,
        deletions: 1,
        lines: [],
      },
    ],
  },
];

test("Hunk-level keep/revert toggling works at hunk and file granularity", () => {
  let selected = collectAllHunkIds(sampleFiles);
  assert.deepEqual(selected, ["arch.rs#0", "arch.rs#1", "tests.rs#0"]);

  selected = toggleHunkSelection(selected, "arch.rs#0");
  assert.deepEqual(selected, ["arch.rs#1", "tests.rs#0"]);

  // Toggling file with partial hunks selects all hunks of that file
  selected = toggleFileHunks(selected, sampleFiles[0]);
  assert.ok(selected.includes("arch.rs#0"));
  assert.ok(selected.includes("arch.rs#1"));

  // Toggling fully selected file deselects all its hunks cleanly
  selected = toggleFileHunks(selected, sampleFiles[0]);
  assert.deepEqual(selected, ["tests.rs#0"]);
});

test("MixByFile file patch picks replace prior source cleanly without duplicates", () => {
  let picks = setFilePatchPick([], "arch.rs", "patch_a");
  picks = setFilePatchPick(picks, "tests.rs", "patch_b");
  picks = setFilePatchPick(picks, "arch.rs", "patch_c");
  assert.equal(picks.length, 2);
  assert.equal(picks.find((p) => p.file_path === "arch.rs")?.patch_id, "patch_c");
  assert.equal(picks.find((p) => p.file_path === "tests.rs")?.patch_id, "patch_b");
});
