import { open, test, expect } from "nsh/test";

test("whiteboard opens on demand and preserves the draft",async()=>{
  const app=await open("./App.tsx",{width:1220,height:790,platform:"macos"});
  await app.waitFor("id:composer");
  expect(app.shows("id:run-board")).toBe(false);
  await app.clear("id:composer");
  await app.type("id:composer","保留草稿");
  await app.press("id:chat-view-1");
  await app.waitFor("id:run-board");
  expect(app.value("id:composer")).toBe("保留草稿");
  await app.clear("id:composer");
  await app.type("id:composer","白板里的草稿");
  await app.press("id:chat-view-0");
  await app.waitFor("id:composer");
  expect(app.value("id:composer")).toBe("白板里的草稿");
},15000);

for(const width of [308,880]){
  test("whiteboard mixed card and evidence at "+width,async()=>{
    const app=await open("./RunBoard.fixture.tsx",{width,height:640,platform:"macos",colorScheme:width<400?"dark":"light"});
    await app.waitFor("id:board-object-n5");
    expect(app.layout("id:board-object-n5")!.x>app.layout("id:board-object-n1")!.x).toBe(true);
    await app.press("id:board-fact-t1");
    await app.waitFor("id:board-evidence");
    expect(app.shows("cargo test")).toBe(true);
    await app.press("id:board-fact-t1");
    expect(app.shows("id:board-evidence")).toBe(false);
  },15000);
}
