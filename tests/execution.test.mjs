import assert from "node:assert/strict";
import test from "node:test";
import {
  classifyOperation,
  classifyV2Activity,
  extractThinkingTrace,
  formatBurstHeadline as burstHeadline,
  formatV2BurstHeadline,
  splitOutputErrorLines,
} from "../ui/executionLogic.ts";

function makeOp(overrides = {}) {
  return {
    id: 1,
    turn: 1,
    kind: "tool",
    result: "success",
    data: {
      label: "读取 src/auth/login.ts",
      ok: true,
      ...(overrides.data || {}),
    },
    ...overrides,
    data: {
      label: "读取 src/auth/login.ts",
      ok: true,
      ...(overrides.data || {}),
    },
  };
}

test("classifyOperation maps all 7 primitives with safe targets, diff stats, and exit codes", () => {
  const analyzed = classifyOperation(makeOp({ data: { label: "Read src/auth/login.ts" } }));
  assert.equal(analyzed.kind, "analyzed");
  assert.equal(analyzed.verb, "Analyzed");
  assert.equal(analyzed.target, "src/auth/login.ts");
  assert.equal(analyzed.isFile, true);

  const edited = classifyOperation(
    makeOp({
      kind: "diff",
      data: {
        label: "修改 src/auth/sso.ts",
        path: "src/auth/sso.ts",
        body: "--- a/src/auth/sso.ts\n+++ b/src/auth/sso.ts\n@@ -1,2 +1,4 @@\n-old\n+new1\n+new2\n+new3",
      },
    }),
  );
  assert.equal(edited.kind, "edited");
  assert.equal(edited.verb, "Edited");
  assert.equal(edited.add, 3);
  assert.equal(edited.del, 1);

  // Security & P13 contract: Ran rows expose only the executable, never raw args or secret script bodies.
  const ran = classifyOperation(
    makeOp({
      data: {
        label: "运行 pnpm test --filter auth · .",
        via: "Codex 原生",
      },
    }),
  );
  assert.equal(ran.kind, "ran");
  assert.equal(ran.verb, "Ran");
  assert.equal(ran.target, "pnpm");
  assert.equal(ran.target.includes("pnpm test"), false);
  assert.equal(ran.sandboxed, true);
  assert.equal(ran.exitCode, null);

  const failedRan = classifyOperation(
    makeOp({
      result: "failed",
      data: {
        label: "运行 cargo test -p legato-daemon · .",
        ok: false,
        body: "test failed\nExited 101",
      },
    }),
  );
  assert.equal(failedRan.kind, "ran");
  assert.equal(failedRan.exitCode, 101);
  assert.equal(failedRan.sandboxed, false);

  const mcp = classifyOperation(makeOp({ data: { label: "MCP · context7/query-docs" } }));
  assert.equal(mcp.kind, "mcp");
  assert.equal(mcp.verb, "MCP");
  assert.equal(mcp.target, "context7/query-docs");

  const skill = classifyOperation(makeOp({ data: { label: "Skill · rust-async-patterns" } }));
  assert.equal(skill.kind, "skill");
  assert.equal(skill.verb, "Skill");
  assert.equal(skill.target, "rust-async-patterns");

  const git = classifyOperation(makeOp({ data: { label: "Git · diff --stat HEAD~1" } }));
  assert.equal(git.kind, "git");
  assert.equal(git.verb, "Git");
  assert.equal(git.target, "diff --stat HEAD~1");

  const generic = classifyOperation(makeOp({ data: { label: "扫描文件" } }));
  assert.equal(generic.kind, "tool");
  assert.equal(generic.verb, "Tool");
  assert.equal(generic.target, "扫描文件");
});

test("burstHeadline produces semantic phase summaries without leaking shell arguments", () => {
  const runningCmd = burstHeadline(
    [
      makeOp({
        kind: "action",
        result: "active",
        data: { label: "/bin/zsh -lc 'printf secret-arg'" },
      }),
    ],
    true,
  );
  assert.equal(runningCmd, "正在运行命令");
  assert.equal(runningCmd.includes("secret-arg"), false);

  const runningFile = burstHeadline(
    [
      makeOp({
        kind: "action",
        result: "active",
        data: { label: "Read src/auth/callback.ts" },
      }),
    ],
    true,
  );
  assert.equal(runningFile, "正在检查 callback.ts");

  const completedMixed = burstHeadline(
    [
      makeOp({ id: 1, data: { label: "MCP · context7/query-docs" } }),
      makeOp({ id: 2, data: { label: "Read src/auth/login.ts" } }),
      makeOp({ id: 3, data: { label: "Read src/auth/callback.ts" } }),
      makeOp({ id: 4, data: { label: "运行 pnpm test · ." } }),
    ],
    false,
  );
  assert.ok(completedMixed.includes("核对 2 个文件"));
  assert.equal(completedMixed.includes("pnpm test"), false);
});

test("splitOutputErrorLines tints only actual failure lines and leaves context neutral", () => {
  const lines = splitOutputErrorLines(
    [
      "running 4 tests",
      "test auth::sso_login ... ok",
      "test auth::legacy_fallback ... FAILED",
      "thread 'auth::legacy_fallback' panicked at crates/auth/src/lib.rs:42:9",
      "SQLite Error: UNIQUE constraint failed: users.email",
      "test result: 3 passed; 1 failed",
    ].join("\n"),
  );
  assert.equal(lines.length, 6);
  assert.equal(lines[0].isError, false);
  assert.equal(lines[1].isError, false);
  assert.equal(lines[2].isError, true);
  assert.equal(lines[3].isError, true);
  assert.equal(lines[4].isError, true);
  assert.equal(lines[5].isError, false);
});

test("extractThinkingTrace coalesces thinking_delta chunks and computes duration", () => {
  const trace = extractThinkingTrace(
    [
      { id: "1", node_id: "n1", kind: "thinking_delta", label: "Thinking", detail: "先检查目录", created_at: 1000 },
      { id: "2", node_id: "n1", kind: "thinking_delta", label: "Thinking", detail: "，再核对依赖。", created_at: 4200 },
      { id: "3", node_id: "n1", kind: "tool_started", label: "Read", path: "Cargo.toml", created_at: 4500 },
    ],
    true,
  );
  assert.equal(trace.hasThinking, true);
  assert.equal(trace.text, "先检查目录，再核对依赖。");
  assert.equal(trace.seconds, 3);
  assert.equal(trace.thinkingNow, false);
});

test("classifyV2Activity and formatV2BurstHeadline map real v2 RunActivityEvents to 7 primitives", () => {
  const rows = [
    classifyV2Activity(
      { id: "a", node_id: "n1", kind: "tool_finished", label: "mcp__context7__query-docs", status: "ok", created_at: 100 },
      true,
    ),
    classifyV2Activity(
      { id: "b", node_id: "n1", kind: "tool_finished", label: "Read", path: "/Users/me/dev/legato/ui/chat.tsx", status: "ok", created_at: 200 },
      true,
    ),
    classifyV2Activity(
      { id: "c", node_id: "n1", kind: "file_changed", label: "Modified ui/chat.tsx", path: "ui/chat.tsx", additions: 14, deletions: 6, status: "changed", created_at: 300 },
      true,
    ),
    classifyV2Activity(
      { id: "d", node_id: "n1", kind: "tool_finished", label: "bash", command: "cargo test -p legato-daemon", status: "failed", detail: "Exited 101", created_at: 400 },
      true,
    ),
  ];
  assert.equal(rows[0].kind, "mcp");
  assert.equal(rows[0].target, "context7/query-docs");
  assert.equal(rows[1].kind, "analyzed");
  assert.equal(rows[1].target, "legato/ui/chat.tsx");
  assert.equal(rows[2].kind, "edited");
  assert.equal(rows[2].add, 14);
  assert.equal(rows[2].del, 6);
  assert.equal(rows[3].kind, "ran");
  assert.equal(rows[3].failed, true);
  assert.equal(rows[3].exitCode, 101);

  const headline = formatV2BurstHeadline(rows, false, false);
  assert.ok(headline.includes("调用 context7"));
  assert.ok(headline.includes("检查 chat.tsx"));

  // Regression: filenames like Cargo.toml must be Analyzed, never misclassified as Ran.
  const cargoToml = classifyV2Activity(
    { id: "e", node_id: "n1", kind: "tool_finished", label: "Cargo.toml", path: "/Users/me/dev/legato/Cargo.toml", status: "completed", created_at: 500 },
    true,
  );
  assert.equal(cargoToml.kind, "analyzed");
  assert.equal(cargoToml.verb, "Analyzed");
  assert.equal(cargoToml.fullPath, "/Users/me/dev/legato/Cargo.toml");
});
