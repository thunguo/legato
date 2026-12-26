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
    expect("board_enabled" in fixture.starts[0]).toBe(false);
    expect("drawing" in fixture.starts[0]).toBe(false);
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

test("whiteboard enables drawing only when sending from the board", async () => {
  const fixture = openComposer();
  const app = await fixture.app;
  await app.waitFor("id:launchpad-agent-codex");
  await app.press("id:launchpad-agent-codex");
  await app.press("id:chat-view-1");
  await app.waitFor("id:run-board");
  await app.type("id:composer", "说明 API 边界");
  await app.waitUntil(() => app.enabled("id:send"));
  await app.press("id:send");
  await app.press("id:chat-view-0");
  await app.waitUntil(() => fixture.calls.length > 0);
  expect(fixture.calls).toEqual(["single|codex|说明 API 边界"]);
  expect(fixture.starts[0].isolation_mode).toBe("read_only");
  expect(fixture.starts[0].permission_mode).toBe("read_only");
  expect(fixture.starts[0].agents?.[0]?.native_permission).toEqual({
    kind:"dimensions",values:{sandbox:"read-only",approval_policy:"on-request"},
  });
  expect(fixture.starts[0].board_enabled).toBe(true);
  expect(fixture.starts[0].drawing).toEqual({reasoning_effort:"low"});
}, 15000);

test("whiteboard remembers a separate drawing model and effort without changing the worker", async () => {
  const fixture = openComposer({models:["worker","artist"]});
  const app = await fixture.app;
  await app.waitFor("id:launchpad-agent-codex");
  await app.press("id:launchpad-agent-codex");
  expect(app.shows("id:drawing-model")).toBe(false);
  await app.press("id:chat-view-1");
  await app.waitFor("id:drawing-model");
  await app.press("id:drawing-model");
  await app.waitFor("id:drawing-model-artist");
  await app.press("id:drawing-model-artist");
  await app.press("id:drawing-model");
  await app.waitFor("id:drawing-effort");
  await app.press("id:drawing-effort");
  await app.waitFor("id:drawing-effort-high");
  await app.press("id:drawing-effort-high");
  await app.type("id:composer","分析磁盘使用量");
  await app.waitUntil(()=>app.enabled("id:send"));
  await app.press("id:send");
  await app.waitUntil(()=>fixture.starts.length>0);
  const {drawing,agents}=fixture.starts[0];
  expect(drawing).toEqual({model:"artist",reasoning_effort:"high",binding:{mode:"native_official"}});
  expect(agents?.[0].agent_id).toBe("codex");
  expect(agents?.[0].model==="artist").toBe(false);
  expect(agents?.[0].reasoning_effort==="high").toBe(false);
  expect(JSON.parse(app.storage()["legato.board.drawing"])).toEqual({model:"artist",reasoning_effort:"high"});
}, 15000);
