import assert from "node:assert/strict";
import test from "node:test";
import {
  addEntityReference,
  createInitialComposerState,
  deriveRunShape,
  detectComposerTrigger,
  MAX_COMPOSER_AGENTS,
  removeEntityReference,
  shouldSubmitOnEnter,
  toggleAgentSelection,
  updateAgentModel,
  updateAgentReasoningEffort,
} from "../ui/stores/composerLogic.ts";
import { chipSpans, composeMessage, isFalsePositiveChipToken } from "../ui/composerText.ts";

test("the title receives only the user draft, never attached or referenced files", () => {
  const files = [{ name: "private.txt", text: "sensitive document" }];
  for (const planning of [false, true]) {
    const input = composeMessage(" 你好 ", files, planning);
    assert.equal(input.text, " 你好 \n\n[" + (planning ? "引用" : "Legato 附件") + " · private.txt]\nsensitive document");
    assert.equal(input.titleInput, "你好");
    assert.equal(composeMessage("", files, planning).titleInput, "");
  }
});

test("polymorphic RunShape derives cleanly from explicit UI state", () => {
  const base = createInitialComposerState();
  assert.equal(deriveRunShape(base), "single");

  const twoAgents = {
    ...base,
    selectedAgents: [
      { agent_id: "claude" },
      { agent_id: "codex" },
    ],
  };
  assert.equal(deriveRunShape({ ...twoAgents, multiMode: "compare" }), "compare");
  assert.equal(deriveRunShape({ ...twoAgents, multiMode: "discuss" }), "discuss");
  assert.equal(deriveRunShape({ ...twoAgents, dagEnabled: true }), "dag");
});

test("click-first agent picker enforces 1..4 selection bounds and model updates", () => {
  let list = [{ agent_id: "claude", model: "claude-sonnet-4-6" }];

  // Cannot deselect the last remaining agent
  const keepOne = toggleAgentSelection(list, "claude");
  assert.equal(keepOne.next.length, 1);

  for (const id of ["codex", "agy", "opencode"]) {
    const res = toggleAgentSelection(list, id, "default");
    assert.equal(res.hitLimit, false);
    list = res.next;
  }
  assert.equal(list.length, MAX_COMPOSER_AGENTS);

  // 5th agent hits limit cleanly
  const fifth = toggleAgentSelection(list, "kimi", "kimi-k2");
  assert.equal(fifth.hitLimit, true);
  assert.equal(fifth.next.length, MAX_COMPOSER_AGENTS);

  // Model & reasoning effort updates affect only the targeted agent
  const updated = updateAgentModel(list, "claude", "claude-opus-4-6");
  assert.equal(updated.find((a) => a.agent_id === "claude")?.model, "claude-opus-4-6");
  assert.equal(updated.find((a) => a.agent_id === "codex")?.model, "default");

  const withEffort = updateAgentReasoningEffort(updated, "claude", "high");
  assert.equal(withEffort.find((a) => a.agent_id === "claude")?.reasoning_effort, "high");
  assert.equal(withEffort.find((a) => a.agent_id === "codex")?.reasoning_effort, undefined);

  // Explicit @ entity chips deduplicate & remove cleanly
  let refs = addEntityReference([], {
    kind: "file",
    id: ".github/workflows/ci.yml",
    label: ".github/workflows/ci.yml",
  });
  refs = addEntityReference(refs, {
    kind: "file",
    id: ".github/workflows/ci.yml",
    label: ".github/workflows/ci.yml",
  });
  assert.equal(refs.length, 1);
  refs = removeEntityReference(refs, "file", ".github/workflows/ci.yml");
  assert.equal(refs.length, 0);
});

test("safe composer trigger never chipifies code tokens (#include, $PATH, @types/node, emails)", () => {
  const safeInputs = [
    "#include <stdio.h>",
    "echo $PATH && echo $HOME",
    "Install @types/node for TypeScript",
    "Contact alice@example.com for access",
    "Fix issue #123 in src/lib.rs",
    "帮我对比一下两个方案的区别",
  ];
  for (const input of safeInputs) {
    assert.equal(
      detectComposerTrigger(input, input.length),
      null,
      `must not trigger on: ${input}`,
    );
  }

  // Valid @ reference at start or after whitespace
  const atStart = detectComposerTrigger("@src", 4);
  assert.deepEqual(atStart, { sigil: "@", query: "src", start: 0, end: 4 });

  const afterSpace = detectComposerTrigger("Check @crates", 13);
  assert.deepEqual(afterSpace, { sigil: "@", query: "crates", start: 6, end: 13 });

  // Valid slash command at start only
  const slash = detectComposerTrigger("/workflow", 9);
  assert.deepEqual(slash, { sigil: "/", query: "workflow", start: 0, end: 9 });

  // Slash in the middle of a path is NOT a slash command
  assert.equal(detectComposerTrigger("open /usr/bin", 13), null);
});

test("plain Enter submits prose cleanly in any language unless Shift or IME composing", () => {
  assert.equal(shouldSubmitOnEnter("请帮我分析这份代码并给出建议", false, false), true);
  assert.equal(shouldSubmitOnEnter("Compare these two designs", false, false), true);
  assert.equal(shouldSubmitOnEnter("Line 1", true, false), false);
  assert.equal(shouldSubmitOnEnter("中文输入法组合中", false, true), false);
  assert.equal(shouldSubmitOnEnter("   ", false, false), false);
});

test("RichEditor chipSpans ignores code/shell/npm/hex tokens while preserving real mentions", () => {
  for (const tok of ["#include", "#define", "#pragma", "#123", "#ff00aa", "$PATH", "$HOME", "$1", "$100", "@types/node"]) {
    assert.equal(isFalsePositiveChipToken(tok), true, `expected false positive: ${tok}`);
  }
  const doc = {
    type: "doc",
    content: [
      {
        type: "paragraph",
        content: [
          {
            type: "text",
            text: "Fix #include and $PATH with @types/node for #123 using @Codex @mcp:github #src/a.ts $plan",
          },
        ],
      },
    ],
  };
  assert.deepEqual(
    chipSpans(doc, 1000).map((s) => s.token),
    ["@Codex", "@mcp:github", "#src/a.ts", "$plan"],
  );
  // Wave 2 tightened `$skill` filter rejects lowercase shell vars ($path, $dir, $tmp, $foo)
  // unless explicitly registered in knownSkills, while preserving hyphenated/real skills.
  for (const shellTok of ["$path", "$dir", "$tmp", "$foo", "$bar", "$msg"]) {
    assert.equal(isFalsePositiveChipToken(shellTok), true, `expected shell var filtered: ${shellTok}`);
  }
  assert.equal(isFalsePositiveChipToken("$path", new Set(["path"])), false);
  assert.equal(isFalsePositiveChipToken("$code-review"), false);
  assert.equal(isFalsePositiveChipToken("$mac-design"), false);
});
