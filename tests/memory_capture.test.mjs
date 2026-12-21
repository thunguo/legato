import assert from "node:assert/strict";
import test from "node:test";
import {
  detectRepeatedCorrection,
  findConflictingMemory,
  inferMemoryKind,
  parseQuickMemoryInput,
} from "../ui/memoryLogic.ts";

test("parseQuickMemoryInput captures & <text>, /记住 <text>, /remember <text> without intercepting &&, &mut, URLs, or # refs", () => {
  assert.equal(parseQuickMemoryInput("& 用 pnpm 不要用 npm"), "用 pnpm 不要用 npm");
  assert.equal(parseQuickMemoryInput("/记住 测试命令是 cargo test -p legato-daemon"), "测试命令是 cargo test -p legato-daemon");
  assert.equal(parseQuickMemoryInput("/remember Always reply in Chinese"), "Always reply in Chinese");
  // Must NOT intercept Rust borrows, shell &&, URL query params, or `#` context references
  assert.equal(parseQuickMemoryInput("&mut state"), null);
  assert.equal(parseQuickMemoryInput("&str lifetime"), null);
  assert.equal(parseQuickMemoryInput("&& cargo test"), null);
  assert.equal(parseQuickMemoryInput("https://example.com?a=1&b=2"), null);
  assert.equal(parseQuickMemoryInput("检查 &mut 借用"), null);
  assert.equal(parseQuickMemoryInput("&"), null);
  assert.equal(parseQuickMemoryInput("#README.md 请帮我看这个文件"), null);
  assert.equal(parseQuickMemoryInput("# 用 pnpm 不要用 npm"), null);
  assert.equal(parseQuickMemoryInput("#include <stdio.h>"), null);
  assert.equal(parseQuickMemoryInput("#"), null);
  assert.equal(parseQuickMemoryInput("normal message"), null);
});

test("inferMemoryKind distinguishes imperative rules from factual memories", () => {
  assert.equal(inferMemoryKind("用 pnpm 不要用 npm"), "rule");
  assert.equal(inferMemoryKind("不要自动 git commit"), "rule");
  assert.equal(inferMemoryKind("Always run cargo clippy before finishing"), "rule");
  assert.equal(inferMemoryKind("Never touch legacy runtime/"), "rule");
  assert.equal(inferMemoryKind("本仓库测试命令是 cargo test -p legato-daemon"), "memory");
  assert.equal(inferMemoryKind("Staging server runs on port 8080"), "memory");
});

test("findConflictingMemory identifies conflicting tool choices in scope", () => {
  const active = [
    {
      id: "mem_1",
      scope: "workspace",
      workspace_id: "ws_1",
      kind: "rule",
      storage: "local",
      state: "active",
      content_md: "使用 pnpm，不要使用 npm",
      source: { kind: "manual" },
      last_used_at: null,
      use_count: 1,
      rev: 1,
      created_at: 1,
      updated_at: 1,
    },
  ];
  const hit = findConflictingMemory("本仓库改用 yarn 安装依赖", active, "workspace", "ws_1");
  assert.equal(hit?.id, "mem_1");

  const none = findConflictingMemory("数据库在 SQLite WAL 模式下运行", active, "workspace", "ws_1");
  assert.equal(none, null);
});

test("detectRepeatedCorrection triggers only on 2nd similar correction", () => {
  assert.equal(detectRepeatedCorrection([], "不要用 npm"), null);
  assert.equal(
    detectRepeatedCorrection(["请帮我修一下登录页", "别用 npm，改用 pnpm"], "不要用 npm 了"),
    "不要用 npm 了",
  );
  assert.equal(
    detectRepeatedCorrection(["don't use mock timers"], "Please don't use mock timers here"),
    "Please don't use mock timers here",
  );
});
