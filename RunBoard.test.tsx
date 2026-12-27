import { open, test, expect } from "nsh/test";

test("whiteboard opens on demand and preserves the draft",async()=>{
  const app=await open("./App.tsx",{width:1220,height:790,platform:"macos"});
  await app.waitFor("id:composer");
  expect(app.shows("id:run-board")).toBe(false);
  await app.clear("id:composer");
  await app.type("id:composer","保留草稿");
  await app.press("id:chat-view-1");
  await app.waitFor("id:run-board");
  await app.waitFor("边做，边画给你看");
  const board=app.layout("id:run-board")!, slogan=app.layout("id:board-slogan")!, box=app.layout("id:composer-box")!;
  expect(Math.abs(slogan.x+slogan.width/2-board.x-board.width/2)<1).toBe(true);
  expect(slogan.y+slogan.height<box.y).toBe(true);
  expect(Math.abs(box.y+box.height/2-board.y-board.height/2)<board.height/8).toBe(true);
  expect(app.viewStyle("id:board-slogan")!.opacity).toBe(0.75);
  expect(app.viewStyle("id:composer-box")!.effectiveOpacity).toBe(1);
  expect(app.value("id:composer")).toBe("保留草稿");
  await app.clear("id:composer");
  await app.type("id:composer","白板里的草稿");
  await app.press("id:chat-view-0");
  await app.waitFor("id:composer");
  expect(app.shows("id:board-slogan")).toBe(false);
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
