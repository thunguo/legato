import { open, test, expect } from "nsh/test";

test("draft survives switching harness and checking the inbox",async()=>{
  const app=await open("./App.tsx",{width:1220,height:790});
  await app.waitFor("id:composer");
  await app.clear("id:composer");
  await app.type("id:composer","请审查这段逻辑");
  await app.press("id:target");
  await app.press("id:pick-claude");
  expect(app.texts()).toContain("Claude Code");
  await app.press("收件箱");
  await app.press("返回会话");
  expect(app.value("id:composer")).toBe("请审查这段逻辑");
  await app.press("id:target");
  await app.press("id:pick-codex");
  await app.press("id:target");
  await app.press("id:plan");
  expect(app.value("id:composer")).toBe("请审查这段逻辑");
},15000);

test("blank messages stay disabled and navigation restores the composer",async()=>{
  const app=await open("./App.tsx",{width:850,height:575});
  await app.waitFor("id:composer");
  // A previous window can have a saved draft.
  await app.clear("id:composer");
  expect(app.enabled("id:send")).toBe(false);
  await app.type("id:composer","  ");
  expect(app.enabled("id:send")).toBe(false);
  await app.press("id:search");
  await app.type("id:query","查询");
  await app.press("结束搜索");
  await app.press("运行中");
  await app.press("新会话");
  expect(app.shows("id:composer")).toBe(true);
},15000);

