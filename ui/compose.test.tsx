import { test, expect } from "nsh/test";
import { openComposer } from "./composerFixture";

for (const prompt of ["每天跑测试为什么这么慢？", "请审查 #123 和 #456 的区别", "每周五下午三点检查兼容性",
  "这个项目以后统一使用 pnpm", "记住我的偏好", "请解释创建工作流先检查再审查"]) {
  test("Enter sends one normal message for " + prompt, async () => {
    const fixture = openComposer();
    const app = await fixture.app;
    await app.waitFor("id:launchpad-agent-codex");
    await app.press("id:launchpad-agent-codex");
    await app.type("id:composer", prompt);
    await app.waitUntil(() => app.enabled("id:send"));
    await app.keyboard.press("enter");
    await app.waitUntil(() => app.texts().some(text => text.includes("synthetic stop")));
    expect(fixture.calls).toEqual(["single|codex|" + prompt]);
    expect(app.value("id:composer")).toBe(prompt);
  }, 15000);
}

test("an explicit workflow request only asks for a draft and preserves input on failure", async () => {
  const prompt = "创建工作流先检查再审查";
  const fixture = openComposer();
  const app = await fixture.app;
  await app.waitFor("id:launchpad-agent-codex");
  await app.press("id:launchpad-agent-codex");
  await app.type("id:composer", prompt);
  await app.waitUntil(() => app.enabled("id:send"));
  await app.keyboard.press("enter");
  await app.waitUntil(() => app.texts().some(text => text.includes("synthetic stop")));
  expect(fixture.calls).toEqual(["workflow.plan_from_prompt|" + prompt]);
  expect(app.value("id:composer")).toBe(prompt);
}, 15000);

test("editing the composer dismisses a proposal without saving it", async () => {
  const fixture = openComposer({ analyze: () => ({ suggested_shape: "dag", confidence: 1, reason: "建议", agents: [] }) });
  const app = await fixture.app;
  await app.waitFor("id:composer");
  await app.type("id:composer", "记住我的偏好");
  await app.waitFor("id:intent-shape-bar");
  await app.clear("id:composer");
  await app.type("id:composer", "新的问题");
  await app.waitUntil(() => !app.shows("id:intent-shape-bar"));
  expect(app.value("id:composer")).toBe("新的问题");
  expect(fixture.calls).toEqual([]);
}, 15000);
