import { test, expect } from "nsh/test";
import { openComposer } from "./composerFixture";

test("opening a folder switches the composer to the selected project", async () => {
  const app = await openComposer({ pick: () => "/tmp/legato-project" }).app;
  await app.waitFor("id:select-project");
  await app.press("id:select-project");
  await app.waitFor("legato-project");
  expect(app.shows("id:workspace-dock")).toBe(true);
});

test("cancelling the folder picker keeps the active session and draft", async () => {
  let picked = false;
  const app = await openComposer({ session: true, pick: () => { picked = true; return null; } }).app;
  await app.waitFor("id:session-1");
  await app.press("id:session-1");
  await app.waitFor("id:dock-project");
  await app.type("id:composer", "原会话草稿");
  await app.press("id:dock-project");
  await app.press("id:open-folder");
  await app.waitUntil(() => picked);
  expect(app.shows("id:dock-project")).toBe(true);
  expect(app.shows("id:select-project")).toBe(false);
  expect(app.value("id:composer")).toBe("原会话草稿");
});

test("the header can retry a failed folder pick", async () => {
  let attempts = 0;
  const app = await openComposer({ pick: () => ++attempts === 1 ? new Error("无法打开目录选择器") : "/tmp/retry-project" }).app;
  await app.waitFor("id:select-project");
  await app.press("id:select-project");
  const errorVisible = () => app.texts().some(text => text.includes("无法打开目录选择器"));
  await app.waitUntil(errorVisible);
  await app.press("id:select-project");
  await app.waitFor("retry-project");
  expect(attempts).toBe(2);
  expect(errorVisible()).toBe(false);
});
