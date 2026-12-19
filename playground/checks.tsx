import { open, expect, test } from "nsh/test";

const start = (width=1140, height=760) => open("./App.tsx", {width, height, platform:"macos"});

test("shares the production button, stages a failure, then recovers on retry", async()=>{
  const app=await start();
  await app.waitFor("id:preview-action");
  expect(app.shows("测试连接")).toBe(true);
  await app.press("id:preview-action");
  expect(app.shows("测试中…")).toBe(true);
  await app.waitFor("重新测试");
  await app.press("id:preview-action");
  await app.waitFor("再次测试");
  expect(app.requests()).toEqual([]);
  expect(app.openedUrls()).toEqual([]);
  expect(app.storage()).toEqual({});
});

test("step, replay, stop and reset cancel outstanding events", async()=>{
  const app=await start();
  await app.press("id:step");
  expect(app.shows("测试中…")).toBe(true);
  await app.press("id:step");
  expect(app.shows("重新测试")).toBe(true);
  await app.press("id:replay");
  await app.press("id:replay");
  await app.wait(740);
  expect(app.shows("测试连接")).toBe(true);
  await app.press("id:preview-action");
  await app.press("id:reset");
  await app.wait(960);
  expect(app.shows("测试连接")).toBe(true);
  await app.press("id:path-0");
  await app.press("id:replay");
  await app.waitFor("再次测试");
  expect(app.shows("连接超时")).toBe(false);
},12000);

test("manual changes and subject navigation supersede playback",async()=>{
  const app=await start();
  await app.press("id:replay");
  await app.press("id:state-disabled");
  await app.wait(770);
  expect(app.shows("执行者不可用")).toBe(true);
  await app.press("id:state-idle");
  await app.press("id:preview-action");
  await app.press("id:nav-copy");
  await app.wait(1000);
  expect(app.shows("复制命令")).toBe(true);
  await app.press("id:state-done");
  expect(app.shows("已复制")).toBe(true);
  await app.press("id:nav-status");
  await app.press("id:state-failed");
  expect(app.shows("需要登录")).toBe(true);
  await app.press("id:reset");
  expect(app.shows("已发现")).toBe(true);
});

test("catalog, theme and compact viewport use real layout constraints",async()=>{
  const app=await start();
  await app.type("id:find","Colors");
  expect(app.shows("id:nav-button")).toBe(false);
  await app.press("id:nav-palette");
  await app.press("id:theme-2");
  await app.waitFor("#0A0A0A");
  await app.press("id:theme-1");
  await app.waitFor("#FFFFFF");
  await app.press("id:clear");
  await app.press("id:nav-button");
  await app.press("id:width-2");
  await app.waitUntil(()=>app.layout("id:stage")?.width===360);
  await app.press("id:compare");
  await app.waitFor("id:baseline");
  await app.press("id:long");
  await app.setViewport(820,580);
  const sample = app.layout("id:sample")!;
  const action = app.layout("id:preview-action")!;
  expect(action.clipped).toBe(false);
  expect(action.x+action.width<=sample.x+sample.width).toBe(true);
  await app.press("id:fullscreen");
  expect(app.shows("id:nav-button")).toBe(false);
  await app.press("id:fullscreen");
  expect(app.shows("id:nav-button")).toBe(true);
});

test("P01 · menu keeps the selection separate, steps back and closes without click-through",async()=>{
  const app=await start();
  await app.press("id:nav-menu");
  await app.press("id:sample-menu");
  await app.wait(200);
  await app.hover("id:place-1");
  expect(app.viewStyle("id:menu-highlight")?.opacity).toBe(1);
  await app.keyboard.press("down");
  expect(app.viewStyle("id:menu-highlight")?.opacity).toBe(0);
  await app.keyboard.press("enter");
  expect(app.shows("id:menu-surface")).toBe(false);
  await app.press("id:sample-menu");
  await app.press("id:order");
  await app.waitFor("id:sort-1");
  await app.keyboard.press("escape");
  expect(app.shows("id:order")).toBe(true);
  await app.keyboard.press("escape");
  expect(app.shows("id:order")).toBe(false);
  await app.press("id:sample-menu");
  await app.press("id:menu-shield",{position:{x:120,y:210}});
  expect(app.shows("id:sample-menu")).toBe(true);
  expect(app.shows("id:menu-surface")).toBe(false);
});

test("P01 · menus flip at all four window edges and the footer remains reachable",async()=>{
  const app=await start(820,580);
  await app.press("id:nav-menu");await app.press("id:corners");
  for(let i=0;i<4;i++){
    await app.press("id:corner-"+i);await app.wait(220);
    const anchor=app.layout("id:corner-"+i)!,menu=app.layout("id:menu-surface")!;
    expect(menu.x>=11&&menu.x+menu.width<=809).toBe(true);
    expect(i<2?menu.y>=anchor.y+anchor.height:menu.y+menu.height<=anchor.y).toBe(true);
    expect(app.layout("id:manage")!.clipped).toBe(false);
    await app.keyboard.press("escape");
  }
  await app.press("id:exit-corners");
});

test("segments preserve sibling geometry and fall back to a menu when the names grow",async()=>{
  const app=await start();
  await app.press("id:nav-segments");
  const slot=app.layout("id:effort-2")!;
  await app.press("id:effort-3");
  expect(app.layout("id:effort-2")?.x).toBe(slot.x);
  expect(app.shows("高")).toBe(true);
  await app.press("id:tabs-2");
  expect(app.shows("8 项检查全部通过")).toBe(true);
  await app.press("id:width-2");await app.press("id:long");
  await app.waitFor("id:effort-menu");
  await app.press("id:effort-menu");
  await app.press("id:effort-menu-option-1");
  expect(app.shows("更快响应")).toBe(true);
});

test("object preview opens by press, can be dismissed and exposes unavailable sources",async()=>{
  const app=await start();
  await app.press("id:nav-preview");
  await app.press("id:reference");
  await app.waitFor("id:reference-card");
  await app.keyboard.press("escape");await app.wait(230);
  expect(app.shows("id:reference-card")).toBe(false);
  await app.press("id:missing");
  expect(app.shows("原版本不可用")).toBe(true);
  await app.press("id:reference");await app.waitFor("查看来源");
  await app.press("id:reference-open");await app.wait(200);
  expect(app.shows("id:reference-card")).toBe(false);
});

test("P02 · composing, narrowing and clearing leave input and selection under user control",async()=>{
  const app=await start();
  await app.press("id:nav-search");await app.press("id:start-search");
  await app.keyboard.press("down");
  await app.compose("id:sample-query","jian");
  expect(app.value("id:sample-query")).toBe("");
  await app.compose("id:sample-query","");
  await app.type("id:sample-query","兼容");
  await app.waitFor("匹配的消息 · 兼容");
  await app.submit("id:sample-query");
  expect(app.shows("打开 兼容性审查")).toBe(true);
  await app.press("id:start-search");
  await app.type("id:sample-query","找不到");
  await app.waitFor("没有匹配结果");
  await app.press("id:clear-search");
  expect(app.value("id:sample-query")).toBe("");
  await app.keyboard.press("escape");
  expect(app.shows("id:start-search")).toBe(true);
});

test("P02 · old responses cannot replace a newer result or an error, retry preserves the query",async()=>{
  const app=await start();
  await app.press("id:nav-search");await app.press("id:race");
  await app.waitFor("匹配的消息 · 兼容");await app.wait(1030);
  expect(app.shows("之前的查询 · 审查")).toBe(false);
  expect(app.shows("之前的查询 · 审查 返回")).toBe(true);
  expect(app.shows("匹配的消息 · 兼容")).toBe(true);
  await app.keyboard.press("escape");await app.press("id:fail-search");
  await app.waitFor("id:retry-search");expect(app.shows("兼容性审查")).toBe(true);
  await app.press("id:retry-search");await app.waitFor("匹配的消息 · 兼容");
  expect(app.value("id:sample-query")).toBe("兼容");
  expect(app.requests()).toEqual([]);
});

test("P02 · search scope is a separate keyboard layer",async()=>{
  const app=await start(820,580);
  await app.press("id:nav-search");await app.press("id:start-search");
  await app.press("id:search-scope");
  await app.keyboard.press("escape");
  expect(app.shows("id:sample-query")).toBe(true);
  expect(app.shows("id:menu-surface")).toBe(false);
  await app.press("id:search-scope");
  await app.press("id:search-scope-option-2");
  expect(app.shows("id:palette-1")).toBe(false);
  await app.type("id:sample-query","兼容");
  await app.waitFor("没有匹配结果");
  await app.press("id:reset-search");
  expect(app.shows("本周发布清单")).toBe(true);
  await app.keyboard.press("escape");
  expect(app.shows("id:start-search")).toBe(true);
});

test("P01 · keyboard opens a restored trigger, enters a nested menu and commits the intended child",async()=>{
  const app=await start();
  await app.press("id:nav-menu");await app.press("id:sample-menu");
  await app.keyboard.press("escape");
  await app.keyboard.press("enter");await app.waitFor("id:place-0");
  for(let i=0;i<3;i++)await app.keyboard.press("down");
  await app.keyboard.press("right");await app.waitFor("id:sort-1");
  await app.keyboard.press("down");await app.keyboard.press("enter");
  expect(app.shows("id:menu-surface")).toBe(false);
  expect(app.shows("名称")).toBe(true);
});

test("P01 · hover card stays open through the gap, and its keyboard action returns focus",async()=>{
  const app=await start();
  await app.press("id:nav-preview");
  await app.hover("id:reference");await app.wait(550);
  await app.hover("id:reference-open");await app.wait(410);
  expect(app.shows("id:reference-card")).toBe(true);
  await app.keyboard.press("escape");await app.wait(220);
  await app.keyboard.press("enter");await app.waitFor("id:reference-open");
  await app.keyboard.press("enter");await app.wait(230);
  expect(app.shows("id:reference-card")).toBe(false);
  expect(app.shows("查看原文")).toBe(true);
});

test("P02 · refining the query retains the chosen result when new matches arrive",async()=>{
  const app=await start();
  await app.press("id:nav-search");await app.press("id:start-search");
  const y=app.layout("id:sample-query")!.y;
  await app.keyboard.press("down");await app.keyboard.press("down");
  await app.type("id:sample-query","工作流");await app.wait(390);
  expect(app.layout("id:sample-query")!.y).toBe(y);
  await app.submit("id:sample-query");
  expect(app.shows("打开 工作流画布")).toBe(true);
  await app.wait(60);
  await app.keyboard.press("enter");
  expect(app.shows("id:sample-query")).toBe(true);
});

test("capacity, independent decisions and stale version controls",async()=>{
  const app=await start(1240,864);
  const tap=async(id:string)=>{await app.waitFor("id:"+id);await app.press("id:"+id)};
  await tap("nav-compose");await app.type("id:sample-input","保持草稿");
  await tap("sample-capacity-2");expect(app.shows("预计超出 12 tokens")).toBe(true);
  expect(app.value("id:sample-input")).toBe("保持草稿");
  await tap("nav-decisions");await tap("allow-1");await tap("deny-0");
  expect(app.shows("已批准")).toBe(true);expect(app.shows("已拒绝")).toBe(true);
  await tap("nav-versions");await tap("version-preview");await tap("version-new");
  expect(app.enabled("id:version-apply")).toBe(false);
  await tap("version-preview");await tap("version-apply");expect(app.shows("运行中 · V3")).toBe(true);
  expect(app.requests()).toEqual([]);
});

import {timing} from "../ui/runViews";
import type {Ticket} from "../ui/coordination";
test("timeline uses actual overlapping intervals and never invents a missing receipt",()=>{
 const job=(turn:number,start:number|null,end:number|null,state:string):Ticket=>({
  turn,created:10,kind:"node",harness:"codex",state,claimed:1,start,end
 });
 const steps=[job(1,10,20,"done"),job(2,15,30,"done"),job(3,null,null,"queued"),job(4,16,null,"unknown"),job(5,15,null,"running")];
 const clock=timing(steps,30);
 expect(clock.duration).toBe(20);
 expect(clock.span(steps[0])!.width).toBe(50);
 expect(clock.span(steps[1])!.left).toBe(25);
 expect(clock.span(steps[2])).toBe(null);
 expect(clock.span(steps[3])).toBe(null);
 expect(clock.span(steps[4])!.seconds).toBe(15);
 expect(timing([],0).duration).toBe(1);
});
test("a blocked run does not finish on its own and updating the run keeps the selected view",async()=>{
 const app=await start();
 await app.type("id:find","委派树");await app.submit("id:find");
 await app.press("id:sample-state-1");
 await app.waitFor("id:ticket-46");
 await app.waitFor("id:run-view-2");await app.press("id:run-view-2");
 await app.waitFor("尚未开始");
 await app.press("id:sample-state-2");
 expect(app.shows("id:ticket-46")).toBe(false);
 expect(app.shows("id:branch-lead")).toBe(false);
 await app.waitFor("id:run-view-1");await app.press("id:run-view-1");await app.press("id:branch-lead");
 expect(app.shows("id:ticket-42")).toBe(false);
});
