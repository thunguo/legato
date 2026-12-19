import {open,test,expect} from "nsh/test";
async function capture(app:Awaited<ReturnType<typeof open>>,tag:string){await app.wait(270);await app.screenshot("../"+tag+".png")}

async function executionExample(activity:object[],harness="codex",state="done",error=""){
  const fixture={activity,turns:[{turn:8,harness,state,options:{access:"read"},prompt:"检查本机工具，告诉我结果。",error}],
    messages:state==="done"?[{turn:8,seq:1,role:"assistant",body:"已检查完毕。可以继续下一步。"}]:[]};
  const app=await open("./App.tsx",{width:1160,height:785,storage:{"demo-execution":JSON.stringify(fixture)}});
  const tap=async(id:string)=>{await app.waitFor("id:"+id);await app.press("id:"+id);await app.wait(180)};
  await tap("session-1");await app.waitFor("id:turn-8");
  return {app,tap};
}

test("P13 · a repaired shell command stays in details and its original output is reachable",async()=>{
  const command="/bin/zsh -lc \"check-tool --version; /bin/zsh -fc '\\nset -o pipefail\\nprintf sample-raw-command\\n'\"".replaceAll("\\n","\n");
  const fixed=command.replace("/bin/zsh -fc '","").replace("'\"","\"");
  const make=(id:number,key:string,label:string,ok:boolean,body:string)=>({id,turn:8,kind:"tool",data:{key,label,ok,via:"Codex 原生",body:label+"\n"+body}});
  const {app,tap}=await executionExample([
    {id:1,turn:8,kind:"action",data:{key:"a",label:command,tail:"sample-tail"}},
    make(2,"a",command,false,"zsh:4: unmatched '"),
    make(3,"b",fixed,true,"通过"),make(4,"c","other",true,"ok")
  ]);
  await app.waitFor("已完成 2 项操作");
  expect(app.texts().some(t=>/sample-raw|sample-tail|未成功|unmatched/.test(t))).toBe(false);
  await capture(app,"execution-clean");
  await tap("details-8");await tap("operation-group-2");await app.waitFor("后续重试成功");
  await tap("operation-2");await app.waitFor("text:zsh:4: unmatched '");
  expect(app.texts().filter(t=>t.includes("sample-raw-command")).length).toBe(1);
  await capture(app,"execution-log");
},45000);

test("P13 · an unrelated success cannot hide a failed tool in another adapter",async()=>{
  const {app,tap}=await executionExample([
    {id:1,turn:8,kind:"tool",data:{key:"a",label:"运行 pnpm test · .",ok:false,body:"运行 pnpm test · . · 未完成\n测试未通过"}},
    {id:2,turn:8,kind:"tool",data:{key:"b",label:"读取 notes",ok:true,body:"notes"}}
  ],"claude");
  await app.waitFor("1 项操作未成功");
  expect(app.texts().some(t=>t.includes("pnpm test"))).toBe(false);
  await capture(app,"execution-warning");
  await tap("details-8");await tap("operation-group-1");await tap("operation-1");
  await app.waitFor("测试未通过");
},35000);

test("P13 · an active long command never spills its tail into chat",async()=>{
  const {app,tap}=await executionExample([{id:1,turn:8,kind:"action",data:{label:"/bin/zsh -lc 'do-not-show'",key:"s",tail:"raw-terminal-output"}}],"codex","running");
  await app.waitFor("正在运行命令");await capture(app,"execution-running");
  expect(app.texts().some(t=>/raw-terminal-output|\/bin\/zsh/.test(t))).toBe(false);
  await tap("details-8");await tap("operation-1");await app.waitFor("raw-terminal-output");
},35000);

test("P13 · ACP completion updates a single pending action, turn failures keep recovery",async()=>{
  const {app,tap}=await executionExample([
    {id:1,turn:8,kind:"action",data:{key:"a",label:"扫描文件",status:"in_progress"}},
    {id:2,turn:8,kind:"action",data:{key:"a",label:"原生工具",status:"completed"}},
  ],"opencode","failed","连接中断\nprivate-error-diagnostic");
  await app.waitFor("执行失败");await app.waitFor("连接中断");await app.waitFor("放回输入框");
  expect(app.texts().some(t=>t.includes("private-error-diagnostic"))).toBe(false);
  await app.press("连接中断");await app.waitUntil(()=>app.texts().some(t=>t.includes("private-error-diagnostic")));
  await tap("details-8");await app.waitFor("扫描文件");
  expect(app.shows("id:operation-2")).toBe(false);
},35000);

test("P13 · parallel check summaries can reveal a repaired check without dumping logs",async()=>{
  const {app,tap}=await project(4,1340);
  await tap("candidate-tab-1");await app.waitFor("后续重试成功");
  expect(app.texts().some(t=>t.includes("示例检查失败"))).toBe(false);
  await capture(app,"execution-parallel");
  await tap("candidate-check-1-0");await app.waitFor("示例检查失败");await app.waitFor("pnpm test");
  await capture(app,"execution-parallel-detail");
  await app.press("后续重试成功");await app.waitUntil(()=>!app.shows("示例检查失败"));
},35000);

test("P13 · workflow evidence keeps the failure visible and output folded",async()=>{
  const {app,tap}=await project(1,1360);
  await tap("flow-panel");await tap("history-flow");await app.press("查看运行");
  await tap("node-n2");await app.waitFor("运行 pnpm");
  expect(app.texts().some(t=>t.includes("示例检查失败"))).toBe(false);
  await app.press("未成功");await app.waitFor("示例检查失败");
},35000);

async function closePicker(app:Awaited<ReturnType<typeof open>>){
  await app.press("id:sheet-shield",{position:{x:8,y:30}});
  await app.waitUntil(()=>!app.shows("id:model-picker"));
}

test("P03–05 · draft, instance identity, model scope, cancellation and first message",async()=>{
  const app=await open("./App.tsx",{width:1220,height:790,platform:"macos"});
  const tap=async(id:string)=>{await app.waitFor("id:"+id);await app.press("id:"+id);await app.wait(175)};
  const snap=(tag:string)=>capture(app,tag);
  await app.waitFor("id:composer");
  await snap("blank");
  await app.type("id:composer","保留旧客户端兼容性");
  await tap("target");await tap("toggle-multi");await tap("duplicate-0");await app.keyboard.press("escape");
  expect(app.shows("id:team-summary")).toBe(false);
  await tap("target");await tap("toggle-multi");await tap("duplicate-0");await tap("add-recipient");await tap("add-claude");
  await app.hover("id:recipient-2");
  await app.wait(150);
  expect(app.layout("id:recipient-2")!.width>=136).toBe(true);
  expect(app.layout("id:remove-2")!.clipped).toBe(false);
  await snap("recipients");
  await closePicker(app);await tap("models");await app.hover("id:uniform");await tap("bulk-high");
  await app.hover("id:recipient-1");await app.waitFor("id:model-b");await app.hover("id:model-b");
  await tap("effort-low");
  await snap("models");
  await app.hover("id:uniform");await app.waitFor("id:bulk-high");
  expect(app.texts().join("|")).toContain("Codex 1|模型甲|高|Codex 2|模型乙|低|Claude Code|模型丙|–");
  await closePicker(app);
  await tap("context");await app.waitFor("C · Claude Code · 模型丙");
  await capture(app,"budget");await tap("work");await tap("target");await app.hover("id:team-mode");await tap("mode-talk");
  await snap("discussion");await tap("mode-compare");await closePicker(app);
  await tap("target");await tap("remove-2");await tap("remove-1");await closePicker(app);
  expect(app.value("id:composer")).toBe("保留旧客户端兼容性");
  await tap("send");await app.waitFor("id:turn-1");await snap("thread");
  await tap("details-1");expect(app.shows("本机默认模型 · 强度 · 高")).toBe(true);
  expect(app.shows("id:turn-2")).toBe(false);
},72000);

test("P08 · replying to one question leaves the other draft intact",async()=>{
  const app=await open("./App.tsx",{width:1240,height:930});
  const tap=async(id:string)=>{await app.waitFor("id:"+id);await app.press("id:"+id);await app.wait(160)};
  await app.waitFor("id:composer");await app.press("收件箱");
  await tap("consult-41");await app.type("id:ask-41","是否影响旧版本？");
  await tap("send-consult-41");await app.waitFor("等待执行者回复 · 尚未提交决定");
  await app.type("id:ask-41","待确认的第二个问题");
  await capture(app,"inbox");
  await tap("approve-42");await tap("submit-42");
  await app.waitUntil(()=>!app.shows("id:question-42"));
  await app.waitFor("旧版本可以继续使用。");
  expect(app.value("id:ask-41")).toBe("待确认的第二个问题");
  await tap("reject-41");await tap("submit-41");
  await app.waitFor("id:next-request");
  expect(app.shows("id:question-43")).toBe(false);await capture(app,"receipt");
  await tap("next-request");await app.waitFor("id:question-43");
  await tap("reject-43");await tap("submit-43");
  await app.waitFor("没有待处理的请求");
},45000);

async function project(id:number,width=1230,platform?:"macos"){
  const app=await open("./App.tsx",{width,height:820,platform});
  const tap=async(key:string)=>{await app.waitFor("id:"+key);await app.press("id:"+key);await app.wait(210)};
  await app.waitFor("id:composer");
  if(id)await tap("session-"+id);
  return {app,tap};
}
test("P04 · isolate failed imports, preserve same-name files and unsupported images",async()=>{
  const {app,tap}=await project(0,1230,"macos");
  await app.compose("id:composer","cao");expect(app.shows("id:turn-1")).toBe(false);await app.compose("id:composer","");
  await app.type("id:composer","这是");await app.paste("id:composer",{text:"草稿"});
  await app.paste("id:composer",{uris:["file:///sample/docs/README","file:///sample/api/README","file:///sample/retry.txt","file:///sample/sample.png"]});
  await app.waitFor("id:cite-README (2)");
  await tap("session-1");await app.press("新会话");await app.waitFor("id:retry-import-1");
  expect(app.enabled("id:send")).toBe(false);
  await app.paste("id:composer",{uris:["file:///sample/api/README"]});
  await app.wait(180);expect(app.shows("id:cite-README (3)")).toBe(false);
  await tap("retry-import-1");await app.waitFor("id:cite-retry.txt");
  await tap("all-materials");await tap("material-row-1");await app.waitFor("README (2) · 固定原文");
  await tap("cite-README (2)");
  await tap("models");await app.hover("id:model-b");await app.waitFor("id:effort-low");await tap("effort-default");
  expect(app.shows("id:remove-image-0")).toBe(true);
  expect(app.value("id:composer")).toBe("这是草稿");
  expect(app.enabled("id:send")).toBe(false);
  await capture(app,"attachments");
  await tap("remove-image-0");expect(app.shows("id:remove-image-0")).toBe(false);
},50000);
test("P04 · do not move a pending import to another chat or send half of an oversized selection",async()=>{
  const {app,tap}=await project(0);
  await app.type("id:composer","等待附件");
  await app.paste("id:composer",{uris:["file:///sample/slow.txt"]});
  await app.waitFor("读取本机附件…");await app.press("id:session-1");
  expect(app.enabled("id:send")).toBe(false);
  await app.waitFor("id:cite-slow.txt");
  expect(app.value("id:composer")).toBe("等待附件");
  await app.paste("id:composer",{uris:Array.from({length:9},(_,i)=>"file:///sample/"+i+".txt")});
  await app.waitUntil(()=>app.texts().some(t=>t.includes("每次最多选择 8 个文件")));
  expect(app.enabled("id:send")).toBe(false);
  await app.press("跳过此附件");await tap("session-1");
  expect(app.shows("id:cite-slow.txt")).toBe(false);
},35000);
test("P04 · planning in another session leaves the new chat and attachment intact",async()=>{
  const {app,tap}=await project(0);
  await app.type("id:composer","尚未发送的草稿");
  await app.paste("id:composer",{uris:["file:///sample/docs/README"]});
  await app.waitFor("id:cite-README");
  await tap("session-1");
  await app.type("id:composer","/workflow 生成兼容性检查计划");await tap("send");
  await app.waitFor("id:node-n2");
  await app.press("新会话");await app.waitFor("id:cite-README");
  expect(app.value("id:composer")).toBe("尚未发送的草稿");
},40000);
test("P04 · restore checks image capabilities before opening a menu and blocks skipped imports",async()=>{
  const draft={text:"尚未提交",files:[{image:"sample-image",name:"sample.png",text:"",size:12}],
    choice:{harness:"codex",plan:false},mode:"compare",team:[],index:0,profile:"",config:{model:"b",effort:""},
    exclude:[],permission:"read",issues:[{id:0,name:"missing.txt",message:"未导入，请重新选择或移除"}]};
  const saved={session:1,project:null,side:true,tab:"files",panel:false,graph:null,flow:0,base:0,open:false,texts:{},attachments:{},draftBook:{"1":draft}};
  const app=await open("./App.tsx",{width:1220,height:790,storage:{"demo-restore":JSON.stringify(saved)}});
  await app.waitFor("id:remove-image-0");
  await app.waitUntil(()=>app.texts().some(s=>s.includes("模型乙 暂不支持图片")));
  expect(app.enabled("id:send")).toBe(false);
  await app.press("id:remove-image-0");
  expect(app.enabled("id:send")).toBe(false);
  await app.press("跳过此附件");await app.waitUntil(()=>app.enabled("id:send"));
},35000);
test("P04 · material changes refresh compression and dispatch preserves member windows",async()=>{
  const {app,tap}=await project(0,1230,"macos");
  await app.type("id:composer","比较容量");
  await tap("target");await tap("toggle-multi");await tap("duplicate-0");await closePicker(app);
  await tap("models");await app.hover("id:recipient-1");await app.waitFor("id:model-b");await app.hover("id:model-b");await app.waitFor("id:effort-low");await tap("effort-default");await closePicker(app);
  await app.paste("id:composer",{uris:["file:///sample/budget.txt"]});
  await app.waitFor("id:cite-budget.txt");await tap("context");
  await app.waitUntil(()=>app.texts().some(s=>s.includes("早期材料将摘录")));
  await tap("work");await tap("send");await app.waitFor("id:turn-1");
},50000);
test("P06 · prompt mid-task, cancel without submitting, guide once",async()=>{
  const {app,tap}=await project(5);
  await app.type("id:composer","保留旧接口");await tap("send");
  await app.waitFor("id:steer");expect(app.shows("id:run-now")).toBe(true);
  await capture(app,"progress");await tap("cancel-progress");
  expect(app.value("id:composer")).toBe("保留旧接口");
  await tap("send");await tap("steer");
  expect(app.value("id:composer")).toBe("");
},50000);
test("P07 · inspect another candidate and its diff, keep both recipients",async()=>{
  const {app,tap}=await project(4,1340);
  await tap("candidate-tab-0");await tap("candidate-tab-1");await tap("round-diff-1");
  await app.waitFor("id:diff-tab-1");await capture(app,"parallel");
  await app.waitFor("id:team-summary");
  await tap("target");
  await app.waitFor("id:team-mode");
  expect(app.shows("id:recipient-0")).toBe(true);
  expect(app.shows("id:recipient-1")).toBe(true);
  await app.keyboard.press("escape");
  expect(app.shows("id:confirm-merge")).toBe(false);
},50000);
test("P09 · panel round trip restores graph selection and zoom, preview only",async()=>{
  const {app,tap}=await project(1,1360);
  await tap("flow-panel");await tap("zoom-in");await tap("node-n2");
  await app.wait(230);const width=app.layout("id:node-n2")!.width;
  await tap("tool-switch");await tap("tab-files");await app.waitFor("id:file-README.md");
  await tap("tool-back");await app.waitFor("id:node-n2");
  await capture(app,"workflow");
  expect(Math.round(app.layout("id:node-n2")!.width)).toBe(Math.round(width));
  expect(app.shows("id:edit-node")).toBe(true);
  await tap("flow-preview");await app.waitFor("id:flow-apply");await capture(app,"impact");
},60000);
test("P09 · following execution centres the active node until manual zoom",async()=>{
  const {app,tap}=await project(1,1360);
  await tap("flow-panel");await tap("history-flow");await app.press("查看运行");
  await tap("follow-active");await app.waitFor("停止跟随");await capture(app,"follow");
  const canvas=app.layout("id:graph-canvas")!,node=app.layout("id:node-n3")!;
  expect(Math.abs(node.y+node.height/2-canvas.y-(canvas.height-44)/2)<2).toBe(true);
  await tap("zoom-out");await app.waitFor("跟随执行");
},40000);
test("P11 · automation pause does not create recent sessions",async()=>{
  const {app,tap}=await project(0);
  await tap("automation");await tap("pause-all");await app.waitFor("暂停期间不补跑");
  await capture(app,"automation");await tap("pause-all");await app.waitFor("全部规则");
  await tap("rule-1");await tap("run-6");await app.waitFor("id:continue-6");
  expect(app.shows("id:session-6")).toBe(false);
},40000);
test("P12 · share explicit terminal text, hand off and reclaim",async()=>{
  const {app,tap}=await project(1);
  await tap("dock");await tap("start-pty");await tap("pty-share-1");
  await app.type("id:pty-share-text","DEMO-PRIVATE");
  await app.keyboard.press("mod+a");await tap("pty-mask");
  expect(app.value("id:pty-share-text")).toBe("[已遮盖]");
  await app.press("发送给 Codex 并交接");await app.waitFor("收回控制");
  await app.waitFor("id:pty-approve");await app.waitFor("建议先执行兼容性测试，确认旧版 SDK 仍可使用。");
  await app.waitUntil(()=>app.texts().some(t=>t.endsWith("tests-last-argument")));
  expect(app.texts().some(t=>t.includes('"command":'))).toBe(false);
  await capture(app,"terminal");await app.press("收回控制");await app.waitFor("id:pty-retry");await tap("pty-retry");
  await app.waitFor("id:pty-share-1");expect(app.shows("收回控制")).toBe(false);
},50000);
test("S7 · 1000 turns and two active streams, preserve a draft",async()=>{
  const {app}=await project(3);
  await app.waitFor("id:turn-1002");await app.type("id:composer","长记录里的草稿");
  const latest=()=>app.texts().find(t=>t.startsWith("另一条进度 · "));
  const first=latest();
  await app.waitUntil(()=>app.texts().some(t=>/^执行中 · \d+·/.test(t)));
  await app.waitUntil(()=>!!latest()&&latest()!==first);
  await app.scroll("id:history",-2050);await app.waitFor("id:jump-latest");await app.wait(350);
  const anchor=app.texts().map(t=>/^第 (\d+) 轮 · 校验兼容性$/.exec(t)?.[1]).find(id=>{
    if(!id)return false;
    const box=app.layout("id:turn-"+id);
    return !!box&&!box.clipped&&box.y>60&&box.y<480;
  });
  expect(!!anchor).toBe(true);
  const y=app.layout("id:turn-"+anchor)!.y;
  await app.wait(1200);expect(app.shows("id:jump-latest")).toBe(true);
  expect(Math.abs(app.layout("id:turn-"+anchor)!.y-y)<1).toBe(true);
  await capture(app,"history");
  expect(app.value("id:composer")).toBe("长记录里的草稿");
  expect(app.shows("id:turn-1")).toBe(false);
},40000);

test("P10 · ask about a line then restore the original composer",async()=>{
  const {app,tap}=await project(1,1340);
  await app.type("id:composer","待恢复的草稿");
  await tap("work");
  if(!app.shows("id:file-README.md")){await tap("tool-switch");await tap("tab-files")}
  await tap("file-README.md");await app.waitFor("id:code");await tap("line-ai");
  await capture(app,"editor");await tap("editor-tools-1");
  await app.waitFor("返回草稿");await app.press("返回草稿");
  expect(app.value("id:composer")).toBe("待恢复的草稿");
},45000);
test("P05 · desktop light appearance and compact width",async()=>{
  const {app,tap}=await project(0,1160);
  await tap("settings");await tap("settings-theme");await tap("appearance-light");
  await tap("back");await app.waitFor("id:composer");
  await capture(app,"light");await tap("target");await tap("toggle-multi");await tap("duplicate-0");await closePicker(app);await capture(app,"light-multi");await app.setViewport(838,580);await app.wait(320);
  await capture(app,"compact");expect(app.layout("id:send")!.clipped).toBe(false);
},45000);

for(const immediate of [false,true]){
  test("P06 · "+(immediate?"parallel, then unknown receipt":"queue behind existing work"),async()=>{
    const {app,tap}=await project(5);
    await app.type("id:composer","补充要求");await tap("send");
    await tap(immediate?"run-now":"queue-progress");
    await app.waitFor((immediate?"并行":"排队")+" · 1");
    expect(app.shows("id:turn-7")).toBe(false);
    if(immediate){await app.waitFor("结果待核实");await app.wait(450);expect(app.shows("id:turn-7")).toBe(false)}
  },30000);
}

test("P03 · keyboard selects an installed recipient and model",async()=>{
  const {app,tap}=await project(0);
  await tap("target");await app.keyboard.press("down");await app.keyboard.press("enter");
  await app.waitUntil(()=>!app.shows("id:toggle-multi"));
  await app.wait(410);
  expect(app.shows("id:model-picker")).toBe(false);
  expect(app.shows("Claude Code")).toBe(true);
  await tap("target");await tap("pick-codex");
  await tap("models");await app.waitFor("id:model-a");await app.wait(250);
  await app.keyboard.press("down");await app.keyboard.press("right");await app.keyboard.press("enter");
  expect(app.shows("id:model-picker")).toBe(false);
  expect(app.shows("模型甲")).toBe(true);
},35000);

test("P11 · settings search preserves separate memory and conversation drafts",async()=>{
  const {app,tap}=await project(0);
  await app.type("id:composer","给执行者的草稿");
  await tap("settings");await app.waitFor("id:settings-search");
  await app.type("id:settings-search","个人偏好");await tap("settings-memory");
  await tap("new-user");await app.type("id:memory-body","保留用词偏好");
  await tap("settings-general");await capture(app,"settings");
  await tap("settings-memory");await app.waitFor("id:memory-body");
  expect(app.value("id:memory-body")).toBe("保留用词偏好");
  await capture(app,"memory");await tap("back");await app.waitFor("id:composer");
  expect(app.value("id:composer")).toBe("给执行者的草稿");
},40000);

test("filter a long execution by evidence without losing the other actions",async()=>{
 const {app,tap}=await executionExample(["读取文档","运行 pnpm test","修改 login.ts","检查入口"].map((label,i)=>({
  id:i+1,turn:8,kind:i===2?"diff":"tool",data:{key:"t"+i,label,ok:i!==1,path:"login.ts",body:"record"}
 })));
 await tap("details-8");await tap("activity-filter-8-2");
 expect(app.shows("id:operation-index-2")).toBe(true);
 expect(app.shows("id:operation-index-3")).toBe(false);
 await tap("activity-filter-8-1");
 expect(app.shows("id:operation-index-3")).toBe(true);
 expect(app.shows("id:operation-index-2")).toBe(false);
 await tap("activity-filter-8-0");
 expect(app.shows("id:operation-index-2")).toBe(true);
 await capture(app,"execution-trail");
},30000);

test("Gallery · run controls stay reachable and cancel without applying",async()=>{
  const {app,tap}=await project(0,900,"macos");
  await app.type("id:composer","保留我的草稿");
  await tap("send-options");await tap("mission-settings");
  expect(app.shows("id:mission-independent")).toBe(true);
  expect(app.shows("id:mission-background")).toBe(false);
  await tap("mission-independent");
  await tap("advanced-run");
  await tap("mission-mode");await app.waitFor("手动调度");await app.press("手动调度");
  await app.waitFor("每次委派都由你指定执行者。");
  await tap("mission-background");
  expect(app.layout("id:mission-save")!.clipped).toBe(false);
  await capture(app,"run-controls");
  await tap("mission-close");
  expect(app.shows("id:mission-edit")).toBe(false);
  expect(app.value("id:composer")).toBe("保留我的草稿");
},30000);

test("Gallery · settings search clears in place and model visibility is reversible",async()=>{
  const {app,tap}=await project(0,910,"macos");
  await tap("settings");await app.waitFor("id:settings-search");
  await app.type("id:settings-search","快捷键");
  await tap("settings-clear");
  expect(app.value("id:settings-search")).toBe("");
  await tap("settings-general");await tap("toggle-model-label");
  await tap("back");await app.waitFor("id:composer");
  expect(app.shows("模型甲")).toBe(false);
  expect(app.shows("模型")).toBe(true);
  await tap("settings");await tap("settings-general");await tap("toggle-model-label");
  await tap("back");await app.waitFor("id:composer");
  expect(app.shows("id:models")).toBe(true);
  await app.waitFor("模型甲");
},30000);

test("P08 · required radio answers can be cleared and invalid numeric fields cannot be sent",async()=>{
  const app=await open("./App.tsx",{width:1240,height:930,storage:{"demo-form":"1"}});
  await app.waitFor("id:composer");await app.press("收件箱");
  await app.waitFor("并发数量（必填）");await app.waitFor("使用缓存（必填）");
  await app.waitFor("id:field-71-jobs");await app.type("id:field-71-jobs","9");
  await app.waitFor("请检查输入类型和范围");
  await app.clear("id:field-71-jobs");await app.type("id:field-71-jobs","2");
  await app.waitUntil(()=>!app.shows("请检查输入类型和范围"));
  await app.press("是");await app.waitFor("清除选择");await app.press("清除选择");
  await app.waitUntil(()=>!app.shows("清除选择"));
  await app.press("否");await app.waitFor("清除选择");
  await capture(app,"external-form");
  await app.press("id:accept-71");await app.waitUntil(()=>!app.shows("id:question-71"));
},30000);

test("P08 · activity tabs, workspace and automation fields keep drafts local",async()=>{
  const {app,tap}=await project(0,1200,"macos");
  await app.type("id:composer","正在写的消息");
  await app.press("活动");await tap("activity-notifications");
  await capture(app,"notifications");await tap("activity-running");await capture(app,"running");
  await tap("settings");await tap("settings-shortcuts");await capture(app,"shortcuts");
  await tap("settings-about");await capture(app,"about");
  await tap("open-spaces");await app.waitFor("id:space-name");
  await app.type("id:space-name","示例空间");await capture(app,"spaces");
  await tap("automation");await tap("auto-new");await app.waitFor("id:auto-prompt");
  await app.waitFor("任务描述");await app.waitFor("名称");
  await app.type("id:auto-prompt","检查改动");await app.type("id:auto-name","示例任务");
  await tap("rule-options");await capture(app,"automation-form");
  expect(app.value("id:auto-prompt")).toBe("检查改动");
  expect(app.value("id:auto-name")).toBe("示例任务");
},40000);

test("P08 · desk tabs expose branch and checkpoint forms without creating anything",async()=>{
  const {app,tap}=await project(1,1160,"macos");
  await tap("more-options");await tap("more-link");
  await tap("desk-1");await app.waitFor("id:branch-name");await app.type("id:branch-name","示例分支");
  await capture(app,"branch-form");
  await tap("desk-2");await app.waitFor("id:point-name");
  expect(app.value("id:point-name")).toBe("");
  await app.type("id:point-name","示例检查点");await capture(app,"checkpoint-form");
  await tap("desk-0");await capture(app,"linked-projects");
  expect(app.shows("id:point-name")).toBe(false);
},30000);
