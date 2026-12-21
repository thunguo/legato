import test from "node:test";
import assert from "node:assert/strict";
import { buildFileTreeRows, collectAllTreeDirs } from "../ui/fileTree.ts";

test("buildFileTreeRows builds directory-first collapsible tree", () => {
  const files = [
    "README.md",
    "ui/editor.tsx",
    "ui/terminal.tsx",
    "crates/legato-daemon/src/main.rs",
    "crates/legato-daemon/Cargo.toml",
    "Cargo.toml",
  ];

  // Collapsed root shows only top-level dirs first, then top-level files.
  const collapsed = buildFileTreeRows(files, new Set());
  assert.deepEqual(
    collapsed.map((r) => `${r.folder ? "D" : "F"}:${r.path}:${r.depth}:${r.childCount}`),
    [
      "D:crates:0:2",
      "D:ui:0:2",
      "F:Cargo.toml:0:0",
      "F:README.md:0:0",
    ],
  );

  // Expanding `ui` reveals its children indented at depth 1.
  const uiExpanded = buildFileTreeRows(files, new Set(["ui"]));
  assert.deepEqual(
    uiExpanded.map((r) => `${r.folder ? "D" : "F"}:${r.path}:${r.depth}`),
    [
      "D:crates:0",
      "D:ui:0",
      "F:ui/editor.tsx:1",
      "F:ui/terminal.tsx:1",
      "F:Cargo.toml:0",
      "F:README.md:0",
    ],
  );

  // collectAllTreeDirs lists all nested directories sorted.
  assert.deepEqual(collectAllTreeDirs(files), [
    "crates",
    "crates/legato-daemon",
    "crates/legato-daemon/src",
    "ui",
  ]);
});

test("buildFileTreeRows supports fuzzy and exact filename filtering", () => {
  const files = [
    "crates/legato-daemon/src/execution/pty.rs",
    "crates/legato-daemon/src/execution/isolation/worktree.rs",
    "ui/editor.tsx",
    "ui/terminal.tsx",
  ];

  const exact = buildFileTreeRows(files, new Set(), "editor.tsx");
  assert.equal(exact.length, 1);
  assert.equal(exact[0].path, "ui/editor.tsx");
  assert.equal(exact[0].parent, "ui");

  // Subsequence fuzzy match (`wtrs` -> `worktree.rs`)
  const fuzzy = buildFileTreeRows(files, new Set(), "wtrs");
  assert.ok(fuzzy.some((r) => r.path.endsWith("worktree.rs")));
});
