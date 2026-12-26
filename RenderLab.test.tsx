import { open, test, expect } from "nsh/test";

test("conversation tabs only expose chat and whiteboard", async () => {
  const app = await open("./App.tsx", {width: 1100, height: 730, platform: "macos"});
  await app.waitFor("id:composer");
  expect(app.shows("id:chat-view-2")).toBe(false);
  await app.clear("id:composer");
  await app.type("id:composer", "保留这个草稿");
  await app.press("id:chat-view-1");
  await app.waitFor("id:run-board");
  expect(app.shows("id:chat-view-2")).toBe(false);
  expect(app.shows("id:render-lab-web")).toBe(false);
  await app.press("id:chat-view-0");
  await app.waitFor("id:composer");
  expect(app.value("id:composer")).toBe("保留这个草稿");
}, 15000);

test("render lab remains available as a standalone fixture", async () => {
  const app = await open("./RenderLab.fixture.tsx", {width: 1100, height: 730, platform: "macos"});
  await app.waitFor("id:render-lab-web");
  expect(app.layout("id:render-lab-web")!.clipped).toBe(false);
  expect(app.shows("id:render-lab-error")).toBe(false);
  expect(app.shows("id:composer")).toBe(false);
  expect(app.shows("id:run-board")).toBe(false);
}, 15000);
