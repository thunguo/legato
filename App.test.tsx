import { open, test, expect } from "nsh/test";
import { money, quotaView, windowName } from "./ui/quota";

test("quota snapshots expire per window and keep account balances in their currency",async()=>{
  const at=Date.parse("2026-12-15T12:00:00Z");
  const plan={state:"ready",quotaAt:at/1000,quota:[
    {minutes:300,remaining:60,reset:"2026-12-15T12:00:10.000000Z"},
    {minutes:10080,remaining:38,reset:at/1000+86400},
    {minutes:10080,remaining:0,group:"Opus"}
  ]};
  expect(quotaView(plan,at).summary.length).toBe(2);
  expect(quotaView(plan,at+10000).summary[0].remaining).toBe(38);
  expect(quotaView(plan,at+10000).refresh).toBe(true);
  expect(quotaView(plan,at+180000).hint).toBe("");
  expect(quotaView({...plan,state:"login"},at).hint).toBe("");
  const grouped=quotaView({...plan,quota:[{minutes:300,remaining:90,group:"Gemini"},plan.quota[2]]},at);
  expect(grouped.summary[0].group).toBe("Opus");
  expect(grouped.groups.length).toBe(2);
  expect(windowName(0)).toBe("月");
  expect(money({amount:0,currency:"CNY"})).toBe("¥0.00");
  expect(money({amount:0.004,currency:"USD"})).toBe("<$0.01");
  const expired=quotaView({state:"ready",quotaAt:at/1000,quotaSource:"DeepSeek",balances:[{amount:2,currency:"CNY"}]},at+180000);
  expect(expired.balances.length).toBe(0);
  expect(expired.hint).toBe("");
});

test("agent list keeps each connection status next to its navigation target",async()=>{
  const app=await open("./App.tsx",{width:1220,height:790});
  await app.waitFor("id:composer");
  await app.press("id:settings");
  await app.press("id:open-hub");
  await app.waitFor("id:refresh-agents");
  for(const id of ["codex","claude","antigravity","opencode","pi","dsh","kimi"]){
    await app.waitFor("id:agent-"+id);
    expect(app.shows("id:status-"+id)).toBe(true);
  }
  expect(app.shows("状态与模型")).toBe(false);
  expect(app.shows("配置")).toBe(false);
  await app.press("id:add-acp");
  expect(app.shows("id:acp-path")).toBe(true);
},15000);

test("unified settings opens the requested section without duplicate tabs or pages",async()=>{
  const app=await open("./App.tsx",{width:1220,height:790});
  await app.waitFor("id:device");
  await app.press("id:device");
  await app.waitFor("id:manage-agents");
  await app.press("id:manage-agents");
  await app.waitFor("id:refresh-agents");
  expect(app.shows("id:settings-search")).toBe(true);
  expect(app.shows("id:open-hub")).toBe(true);
  expect(app.shows("id:hub-执行者配置")).toBe(true);
  expect(app.shows("本机连接")).toBe(false);
  expect(app.shows("模型与权限")).toBe(false);
  expect(app.shows("执行者与扩展")).toBe(false);
  await app.press("id:hub-执行者配置");
  await app.waitFor("id:new-profile");
  await app.press("id:settings-general");
  await app.waitFor("id:settings-theme");
  await app.press("返回会话");
  await app.waitFor("id:settings");
  await app.press("id:settings");
  await app.waitFor("id:settings-theme");
  await app.press("id:open-hub");
  await app.waitFor("id:refresh-agents");
  await app.press("id:refresh-agents");
  await app.wait(350);
  expect(app.shows("id:refresh-agents")).toBe(true);
  expect(app.shows("id:settings-theme")).toBe(false);
},15000);

test("model picker is hover-driven and expands harnesses from outer left sensor",async()=>{
  const app=await open("./App.tsx",{width:1220,height:790,platform:"macos"});
  await app.waitFor("id:models");
  await app.press("id:models");
  await app.wait(150);
  expect(app.shows("id:model-picker")).toBe(false);
  await app.hover("id:models");
  await app.waitFor("id:model-picker");
  await app.waitFor("id:reveal-harnesses");
  await app.hover("id:reveal-harnesses");
  await app.waitFor("id:toggle-multi");
  expect(app.shows("id:toggle-multi")).toBe(true);
  await app.keyboard.press("escape");
  expect(app.shows("id:model-picker")).toBe(false);
},15000);

test("the attachment menu stays separate from sending",async()=>{
  const app=await open("./App.tsx",{width:920,height:680});
  await app.waitFor("id:composer");
  await app.type("id:composer","比较 #123 和 #456");
  await app.press("id:references");
  await app.waitFor("引用会话或结果");
  expect(app.shows("id:mission-settings")).toBe(false);
  await app.keyboard.press("escape");await app.wait(300);
  await app.press("id:send-options");await app.waitFor("id:send-rule");
  expect(app.shows("id:intent-suggestion")).toBe(false);
  await app.keyboard.press("escape");
  expect(app.value("id:composer")).toBe("比较 #123 和 #456");
},15000);

// The macOS host removes a dismissed popover from the tree before its
// window finishes closing. Let it detach before opening the next one.
function composerControls(app:Awaited<ReturnType<typeof open>>){
  return async(name:string)=>{
    if(name==="close-picker"){
      const send=app.layout("id:send")!;
      await app.press("id:sheet-shield",{position:{x:send.x+send.width/2,y:send.y+send.height/2}});
      await app.waitUntil(()=>!app.shows("id:model-picker"));
      return;
    }
    if(name==="target"){
      await app.waitUntil(()=>!app.shows("id:toggle-multi"));
      await app.wait(250);
    }
    await app.waitFor("id:"+name);
    const wasSingle=name==="toggle-multi"&&app.shows("id:pick-codex");
    await app.press("id:"+name);
    if(name.startsWith("pick-")){
      await app.waitUntil(()=>!app.shows("id:toggle-multi"));
    }
    if(name==="target"||name==="toggle-multi"){
      await app.waitFor("id:toggle-multi");
      if(name==="toggle-multi")await app.waitFor(wasSingle?"id:uniform":"id:pick-codex");
      await app.wait(250);
    }
  };
}

test("draft survives switching harness and checking the inbox",async()=>{
  const app=await open("./App.tsx",{width:1220,height:790});
  const id=composerControls(app);
  await app.waitFor("id:composer");
  await app.clear("id:composer");
  await app.type("id:composer","请审查这段逻辑");
  await id("target");
  if(app.shows("id:recipient-0"))await id("toggle-multi");
  await id("pick-claude");
  expect(app.texts()).toContain("Claude Code");
  await app.press("收件箱");
  await app.press("返回会话");
  expect(app.value("id:composer")).toBe("请审查这段逻辑");
  await id("target");
  if(app.shows("id:recipient-0"))await id("toggle-multi");
  await id("pick-auto");
  await app.waitFor("跟随路由");
  await id("send-options");
  await id("plan");
  await app.waitFor("id:exit-plan");
  await app.waitFor("id:models");
  expect(app.texts().includes("跟随路由")).toBe(false);
  expect(app.texts()).toContain("Codex");
  await id("exit-plan");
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
  await app.waitFor("id:query");
  await app.type("id:query","查询");
  await app.press("结束搜索");
  await app.waitUntil(()=>!app.shows("id:query"));
  await app.press("活动");
  await app.waitFor("id:activity-notifications");await app.press("id:activity-notifications");
  await app.waitFor("id:activity-running");await app.press("id:activity-running");
  await app.press("新会话");
  expect(app.shows("id:composer")).toBe(true);
},15000);

test("a narrow split keeps the model control and composer inside the conversation",async()=>{
  const app=await open("./App.tsx",{width:1220,height:790,platform:"macos"});
  const id=composerControls(app);
  await app.waitFor("id:composer");
  await app.press("新会话");
  if(app.shows("id:close-panel"))await app.press("id:close-panel");
  await app.clear("id:composer");
  await app.type("id:composer","未发送的分工草稿");
  await id("target");
  if(app.shows("id:recipient-0"))await id("toggle-multi");
  await id("pick-codex");
  await app.press("id:flow-panel");
  await app.waitFor("id:flow-board");
  expect(app.shows("id:tool-back")).toBe(false);
  for(const width of [1220,1090,1089,930,820]){
    await app.setViewport(width,width===820?540:790);
    await app.wait(90);
    const input=app.layout("id:composer")!,send=app.layout("id:send")!,model=app.layout("id:models")!,panel=app.layout("id:flow-board")!;
    expect(input.width>280).toBe(true);
    expect(send.x+send.width<=panel.x).toBe(true);
    expect(model.width>=40&&!model.clipped).toBe(true);
  }
  const left=app.layout("id:show-sidebar")!.x;
  expect(left>=92).toBe(true);
  async function chooseTool(name:string){
    await app.waitUntil(()=>!app.shows("id:move-panel"));
    await app.wait(250);
    await app.press("id:tool-switch");
    await app.waitFor("id:"+name);
    await app.press("id:"+name);
    await app.waitUntil(()=>!app.shows("id:move-panel"));
  }
  await chooseTool("move-panel");
  await app.waitUntil(()=>app.layout("id:tool-switch")?.x===left);
  expect(app.layout("id:tool-switch")!.x).toBe(left);
  await chooseTool("move-panel");
  await app.waitUntil(()=>app.layout("id:tool-switch")!.x!==left);
  await chooseTool("tab-context");
  await app.press("id:expand-panel");
  expect(app.layout("id:tool-back")!.x).toBe(left);
  await app.press("id:expand-panel");
  await app.press("id:tool-back");
  expect(app.shows("id:flow-board")).toBe(true);
  await app.press("id:close-panel");
  expect(app.shows("id:tool-switch")).toBe(false);
  expect(app.value("id:composer")).toBe("未发送的分工草稿");
},45000);

test("recipient changes save on outside click, copies are independent and Escape cancels",async()=>{
  const app=await open("./App.tsx",{width:1220,height:790,platform:"macos"});
  await app.waitFor("id:composer");await app.press("新会话");
  const id=composerControls(app);
  const has=(name:string)=>app.shows("id:"+name);
  await app.clear("id:composer");await app.type("id:composer","保留这个草稿");
  await id("target");
  if(has("recipient-0"))await id("toggle-multi");
  await id("pick-codex");await id("target");
  expect(has("add-codex")).toBe(false);
  await id("toggle-multi");
  expect(has("pick-auto")).toBe(false);
  await id("remove-0");expect(has("recipient-0")).toBe(false);
  await app.keyboard.press("escape");expect(has("toggle-multi")).toBe(false);
  await id("target");await id("toggle-multi");await id("duplicate-0");
  expect(has("recipient-1")).toBe(true);expect(has("team-mode")).toBe(true);
  await id("close-picker");expect(has("team-summary")).toBe(true);
  await id("target");await id("duplicate-1");await id("duplicate-0");
  expect(has("recipient-3")).toBe(true);expect(has("duplicate-0")).toBe(false);
  await app.keyboard.press("escape");await id("target");
  expect(has("recipient-1")).toBe(true);expect(has("recipient-2")).toBe(false);
  await id("remove-0");await id("close-picker");
  expect(has("team-summary")).toBe(false);
  expect(app.value("id:composer")).toBe("保留这个草稿");
},45000);

test("composer popovers keep the team and draft when dismissed or changed",async()=>{
  const app=await open("./App.tsx",{width:1220,height:790,platform:"macos",colorScheme:"dark"});
  const id=composerControls(app);
  const has=(name:string)=>app.shows("id:"+name);
  await app.waitFor("id:composer");await app.press("新会话");
  await app.clear("id:composer");await app.type("id:composer","对比方案");
  await id("target");
  if(has("recipient-0"))await id("toggle-multi");
  await id("pick-codex");await id("target");await id("toggle-multi");
  await id("duplicate-0");
  expect(has("mode-talk")).toBe(false);
  await app.hover("id:team-mode");await app.waitFor("id:mode-talk");
  expect(app.texts().some(t=>t.includes("轮流发言"))).toBe(true);
  await id("mode-talk");await id("close-picker");
  const discussing=()=>app.texts().some(t=>t.startsWith("只读讨论 · "));
  expect(discussing()).toBe(true);
  await id("target");await id("team-mode");await id("mode-compare");
  await app.keyboard.press("escape");expect(discussing()).toBe(true);
  await id("target");await id("team-mode");await id("mode-compare");await id("close-picker");
  expect(discussing()).toBe(false);
  await app.hover("id:models");
  await app.waitFor("id:recipient-1");
  await app.hover("id:recipient-0");
  await app.waitFor("id:model-default");
  await app.keyboard.press("escape");
  await id("references");expect(app.texts()).toContain("引用会话或结果");
  await app.keyboard.press("escape");
  expect(app.value("id:composer")).toBe("对比方案");
},45000);

test("search stays outside the sidebar and restores the conversation",async()=>{
  const app=await open("./App.tsx",{width:1220,height:790,platform:"macos"});
  await app.waitFor("id:composer");
  await app.clear("id:composer");await app.type("id:composer","尚未发送");
  const top=app.layout("id:search")!.y;
  await app.press("id:search");
  await app.waitFor("id:query");
  expect(app.layout("id:search")!.y).toBe(top);
  await app.type("id:query","不存在的会话_0902");
  expect(app.shows("id:clear-search")).toBe(true);
  await app.press("id:clear-search");
  expect(app.value("id:query")).toBe("");
  await app.keyboard.press("escape");
  expect(app.shows("id:query")).toBe(false);
  expect(app.value("id:composer")).toBe("尚未发送");
},15000);

test("navigation menus stay anchored, dismiss cleanly and keep the draft",async()=>{
  const app=await open("./App.tsx",{width:1220,height:790,platform:"macos",colorScheme:"dark"});
  const id=(name:string)=>app.press("id:"+name);
  await app.waitFor("id:device");
  await app.press("新会话");await app.clear("id:composer");await app.type("id:composer","保留这份草稿");
  await id("device");await app.waitFor("id:local-service");
  const trigger=app.layout("id:device")!,footer=app.layout("id:local-service")!;
  expect(footer.y+footer.height<=trigger.y).toBe(true);
  await app.keyboard.press("escape");
  expect(app.shows("id:local-service")).toBe(false);
  await id("more-options");
  await app.waitFor("id:more-commands");
  await app.keyboard.press("down");await app.keyboard.press("down");await app.keyboard.press("enter");
  await app.waitFor("id:palette-query");
  expect(app.shows("id:more-commands")).toBe(false);
  await app.keyboard.press("escape");
  expect(app.value("id:composer")).toBe("保留这份草稿");
},45000);
