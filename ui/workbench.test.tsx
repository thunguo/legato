import {test,expect} from "nsh/test";
import {diffSelection,handoffSentence,maskExcerpt,groupTune,modelFor,modelLine,modelSummary,tuneLevel,pushTrail,requestKey,activeAdvice,type Place} from "./workbench";
import type {Instance} from "./client";
import {flowState,emptyWork} from "./flow";

const catalog={
  codex:[{id:"a",title:"A",levels:["low","high"],isDefault:true},{id:"b",title:"B",levels:["low"]}],
  claude:[{id:"s",title:"S",levels:["low","high","max"]}]
};
test("native default has one short label and preserves a real effort",()=>{
 const models={claude:[{id:"default",title:"Default (recommended)",levels:["high"],isDefault:true}]};
 const local:Instance={harness:"claude",model:"",effort:"",access:"read"};
 expect(modelSummary([local],models)).toBe("本机默认");
 expect(modelSummary([{...local,effort:"high"}],models)).toBe("本机默认 · High");
});

const team:Instance[]=[
  {harness:"codex",model:"",effort:"",access:"ask"},
  {harness:"claude",model:"s",effort:"",access:"read",profile:"review"},
  {harness:"codex",model:"b",effort:"low",access:"read"}
];

test("the composer summarizes the whole team and resolves inherited defaults only for display",()=>{
  const source={codex:[{...catalog.codex[0],defaultEffort:"high"},catalog.codex[1]]};
  expect(modelSummary([team[0]],source)).toBe("A · High");
  expect(modelSummary([team[0],{...team[0],model:"a",effort:"high"}],source)).toBe("A · High");
  expect(modelSummary([team[0],{...team[0],effort:"low"}],source)).toBe("A · 强度不同");
  expect(modelSummary(team,catalog)).toBe("3 种模型");
  expect(modelSummary(team,{})).toBe("分别设置");
  expect(team[0].model).toBe("");
  const grok:Instance={harness:"codex",model:"grok/grok-4.7@500k",effort:"medium",access:"read"};
  expect(modelSummary([grok],{codex:[{id:grok.model,title:"Grok 4.7 @ 500k · Grok",levels:["low","medium","high","xhigh"],defaultEffort:"medium"}]})).toBe("Grok 4.7 @ 500k · Medium");
  expect(modelLine(grok,{codex:[{id:grok.model,title:"Grok 4.7 @ 500k · Grok",levels:["low","medium","high","xhigh"],defaultEffort:"medium"}]})).toBe("Grok 4.7 @ 500k Medium");
  expect(modelSummary([{...grok,effort:"xhigh"}],{codex:[{id:grok.model,title:"Grok 4.7 @ 500k · Grok",levels:["low","medium","high","xhigh"],defaultEffort:"medium"}]})).toBe("Grok 4.7 @ 500k · xhigh");
  expect(handoffSentence("pending-compressed")).toBe("早期对话将压缩，最近原文和决定保留");
  expect(handoffSentence("compressed")).toBe("早期对话已压缩，最近原文和决定保留");
  expect(handoffSentence("verbatim",4)).toBe("原文转交 · 4 条");
});
test("bulk effort respects each model, including two instances of the same harness",()=>{
  const group=groupTune(team,"high",catalog);
  expect(group.applied.join("")).toBe("AB");
  expect(group.skipped.join("")).toBe("C");
  expect(group.members.map(m=>m.effort).join()).toBe("high,high,low");
  expect(group.members[0].model).toBe("");
  expect(group.members[0].access).toBe("ask");
  expect(group.members[1].profile).toBe("review");
  expect(tuneLevel(group.members[1],"max",catalog).effort).toBe("max");
  expect(group.members[0].effort).toBe("high");
  expect(team[0].effort).toBe("");
});
test("unknown default is not inferred from list order and reset preserves the model",()=>{
  expect(!!modelFor({...team[1],model:""},catalog)).toBe(false);
  expect(groupTune(team,"high",{}).skipped.length).toBe(3);
  const reset=groupTune(team,"",catalog);
  expect(reset.members[2].model).toBe("b");
  expect(reset.members[2].effort).toBe("");
});
test("return path removes loops and never duplicates the active tool",()=>{
  const flow:Place={tab:"flow",event:0,group:0,member:0,file:"",repo:""};
  const diff:Place={...flow,tab:"diff",change:{flow:2,run:1,node:"A",index:1}};
  const file:Place={...flow,tab:"files",file:"a.ts"};
  let stack=pushTrail([],flow,"diff");
  stack=pushTrail(stack,diff,"files");
  expect(stack[1].change?.node).toBe("A");
  expect(pushTrail(stack,file,"files").length).toBe(2);
  expect(pushTrail(stack,file,"diff").length).toBe(1);
  expect(pushTrail(stack,file,"flow").length).toBe(0);
});
test("inbox groups a run but keeps other runs and individual requests separate",()=>{
  const keys=[{flow:1,run:2,id:11},{flow:1,run:2,id:12,anchor:5},{flow:1,run:3,id:13},{id:5,anchor:5},{id:5}].map(requestKey);
  expect(new Set(keys).size).toBe(4);
  expect(activeAdvice("blocked")).toBe(true);
  expect(activeAdvice("done")).toBe(false);
});
test("a new workflow draft belongs to its originating session",()=>{
  let session=1;
  const a=flowState(()=>emptyWork,()=>session);
  a.add("材料","保留此步骤");
  a.stash();session=2;a.select(0,0,0,true);
  expect(a.graph().nodes.length).toBe(0);
  a.stash();session=1;a.select(0,0,0,true);
  expect(a.graph().nodes[0].title).toBe("保留此步骤");
});

import {triggerWord,matchScore} from "./workbench";
test("suggestion boundaries preserve suffixes and favor exact words",()=>{
  expect(triggerWord("a@b.net",7)).toBe(null);
  expect(triggerWord("检查 @src/index 然后提交",7)?.end).toBe(13);
  expect(triggerWord("/pla",4)?.tag).toBe("/");
  expect(triggerWord("查看 /tmp",7)).toBe(null);
  expect(matchScore("claude code","ccd")<Infinity).toBe(true);
  expect(matchScore("claude code","cd")>matchScore("cd","cd")).toBe(true);
  expect(matchScore("README","src")).toBe(Infinity);
});

import {mergeMaterials,revisionPrefs,draftAccess} from "./workbench";
test("revisions keep read-only, plan and profile, without repeating write grants",()=>{
  const opts={profile:"review",model:"a",effort:"high",access:"read" as const};
  const prefs=revisionPrefs("codex",false,true,opts);
  expect(prefs.profile).toBe("review");
  expect(prefs.access).toBe("read");
  expect(prefs.model).toBe("a");
  expect(prefs.effort).toBe("high");
  expect(revisionPrefs("codex",true,true,{access:"auto"}).access).toBe("read");
  expect(revisionPrefs("codex",true,true,opts).plan).toBe(true);
  expect(revisionPrefs("claude",false,true,{access:"full"}).access).toBe("ask");
  expect(revisionPrefs("claude",false,false,{access:"ask"}).access).toBe("read");
});
test("same-name files coexist across drops and never replace an image or citation",()=>{
  const a={name:"notes",text:"a"},b={name:"notes",text:"b"};
  const single=mergeMaterials([a],[b]);
  expect(single[1].name).toBe("notes (2)");
  expect(mergeMaterials(single,[b])).toEqual(single);
  const dirs=mergeMaterials([],[{...a,parent:"first"},{...a,parent:"second"}]);
  expect(mergeMaterials(dirs,[{...a,parent:"second"}])).toEqual(dirs);
  expect(mergeMaterials(dirs,[{...a,parent:"third"}])[2].name).toBe("notes (3)");
  const group=mergeMaterials([{...a,image:"image1"},{...a,id:12}],[a,b]);
  expect(group.length).toBe(4);
  expect(new Set(group.slice(2).map(m=>m.name)).size).toBe(2);
  expect(mergeMaterials(group,[{...a,id:12,text:"new"}])[1].text).toBe("new");
});

import {terminalReply,zoomOffset,runningTotal} from "./workbench";
test("terminal transcript and approval share the original argument string",()=>{
  const command="pnpm run test  --filter sdk";
  expect(terminalReply(JSON.stringify({command,reason:"核对兼容性"}))).toEqual({command,reason:"核对兼容性"});
  expect(terminalReply('{"command":"git status --short"}')?.command).toBe("git status --short");
  for(const command of ["git push","echo hello; pwd","pnpm run test\\nnext","a".repeat(4097),["pwd"]])
    expect(terminalReply(JSON.stringify({command}))===undefined).toBe(true);
});
test("pinch preserves the cursor position after panning and zooming back",()=>{
  const offset={x:60,y:-10},anchor={x:90,y:25};
  const next=zoomOffset(offset,anchor,2);
  expect(next).toEqual({x:30,y:-45});
  expect(zoomOffset(next,anchor,.5)).toEqual(offset);
  expect(zoomOffset(offset,{x:0,y:0},.5)).toEqual({x:30,y:-5});
});
test("activity counts execution only, grouped by workflow and gated on a live worker",()=>{
  expect(runningTotal([{state:"waiting"},{flow:4,state:"waiting"},{flow:5,state:"queued"}],true)).toBe(0);
  const running=[{flow:1,state:"running" as const},{flow:1,state:"running" as const},{state:"running" as const}];
  expect(runningTotal(running,true)).toBe(2);
  expect(runningTotal(running,false)).toBe(0);
});

import {activityGroups} from "./workbench";
import {burstIcon,burstSummary,executionIndex,feedbackTitle,outputText,placedCuts,progressLabel,replyBlocks,replyPieces,replySource,shortTitle} from "./execution";
import type {Activity} from "./client";

function event(id:number,label:string,ok:boolean,turn=1,kind:Activity["kind"]="tool",key="",status?:string):Activity{
  return {id,turn,kind,data:{key,label,ok,status,path:"",body:""}};
}

test("execution · retry attribution stays inside the same successful turn, project and adapter",()=>{
  const batch=[event(1,"运行 cargo test",false),event(2,"运行 cargo test",true)];
  const show=()=>executionIndex(batch,[{turn:1,state:"done"},{turn:2,state:"done"}]).byTurn.get(1)!;
  expect(feedbackTitle(show())).toBe("已完成 1 项操作");
  expect(show().items[0].result).toBe("retried");
  expect(batch[0].data.ok).toBe(false);
  expect(executionIndex(batch,[{turn:1,state:"failed"}]).byTurn.get(1)?.failed).toBe(1);
  batch[1].data.via="other";
  expect(show().failed).toBe(1);
  batch[1].data.via="";
  batch[1].data.root="/other";
  expect(show().failed).toBe(1);
  batch[1].data.root="";
  batch[1].turn=2;
  expect(show().failed).toBe(1);
});

test("execution · different arguments, a failed read and a later success are independent",()=>{
  const batch=[event(1,"/bin/bash -c 'check alpha'",false),event(2,"/bin/bash -c 'check beta'",true),
    event(3,"原生读取 a",false),event(4,"原生读取 a",true)];
  batch[0].data.body="bash: syntax error";
  const report=executionIndex(batch,[{turn:1,state:"done"}]).byTurn.get(1)!;
  expect(feedbackTitle(report)).toBe("2 项操作未成功");
  expect(report.success).toBe(2);
  expect(shortTitle("/bin/zsh -lc '/opt/bin/git status --short'")).toBe("运行 git");
  expect(shortTitle("运行 pnpm test · .")).toBe("运行 pnpm");
  expect(progressLabel(batch[2].data.label)).toBe("正在读取文件");
  expect(outputText("运行 test","运行 test · 未完成\n失败")).toBe("失败");
});

test("execution · a late ACP update cannot reopen a closed call or consume the next turn",()=>{
  const batch=[event(1,"读取 a",false,1,"action","x","in_progress"),
    event(2,"原生工具",false,1,"action","x","completed"),event(3,"原生工具",false,1,"action","x","in_progress"),
    event(4,"检查",false,2,"action","x","failed"),event(5,"读取 b",false,2,"action")];
  const {events,byTurn}=executionIndex(batch,[{turn:1,state:"done"},{turn:2,state:"running"}]);
  expect(events.length).toBe(3);
  expect(events[0].data.label).toBe("读取 a");
  expect(byTurn.get(1)?.success).toBe(1);
  expect(byTurn.get(2)?.failed).toBe(1);
  expect(byTurn.get(2)?.active.length).toBe(1);
});

test("execution · disjoint actions without a result stay unknown, diffs and interaction requests stay separate",()=>{
  const batch=[event(1,"原生写入 a",false,1,"action","x"),event(2,"修改 a",true,1,"diff","x"),
    event(3,"未回执",false,1,"action"),event(4,"未回执",false,1,"action")];
  const {events,byTurn}=executionIndex([...batch,{kind:"interaction",turn:1,id:5,data:{label:"询问",request:1,phase:"waiting"}}],[{turn:1,state:"done"}]);
  expect(events[0].kind).toBe("diff");
  expect(events.length).toBe(3);
  expect(feedbackTitle(byTurn.get(1))).toBe("2 项未收到结果");
});

test("a tool stays between the markdown that ran around it",()=>{
  const pieces=replyPieces("先看文件",[{id:7,at:2}],[7,8]);
  expect(pieces.map(p=>p.text||p.id).join("|")).toBe("先看|7|文件|8");
  expect(replySource({partial:"先看文件",cuts:[{id:7,at:2}],deltaChars:4},"别的").text).toBe("先看文件");
  expect(replySource({deltaChars:4,cuts:[{id:7,at:2}]},"先看文件").cuts?.[0].at).toBe(2);
  expect(replySource({deltaChars:3,streamText:"先看文件",cuts:[{id:7,at:2}]},"完成").text).toBe("先看文件");
  expect(replySource({deltaChars:3},"完成").cuts).toBe(undefined);
  const stayed=placedCuts([{id:10,at:2},{id:12,at:4}],[{id:10,turn:1,kind:"action",data:{key:"a"}},{id:12,turn:1,kind:"tool",data:{key:"a"}}],[{id:12,turn:1,data:{key:"a"}}]);
  expect(replyPieces("先看文件",stayed,[12]).map(p=>p.text||p.id).join("|")).toBe("先看|12|文件");
});

test("consecutive reply tools collapse to one phrase while a single call stays separate",()=>{
  const pieces=replyPieces("先看文件",[{id:1,at:2},{id:2,at:2}],[1,2,3]);
  expect(replyBlocks(pieces).map(block=>block.text||(block.ids||[]).join("+")).join("|")).toBe("先看|1+2|文件|3");
  expect(replyBlocks(replyPieces("只有一段",undefined,[4])).map(block=>block.ids?.length||block.text).join("|")).toBe("只有一段|1");
  expect(burstSummary([{label:"读取 README.md"},{label:"运行 git status"}])).toBe("已读取文件运行了命令");
  expect(burstSummary([{label:"搜索 src"},{label:"修改 login.ts"},{label:"Git · status"},{label:"MCP · 查询"}])).toBe("已读取文件已修改文件执行了 Git使用了工具");
  expect(burstSummary([{label:"看看这个"}])).toBe("使用了工具");
  expect(burstIcon([{label:"读取 a"},{label:"运行 git status"}])).toBe("files");
  expect(burstIcon([{label:"运行 git status"}])).toBe("terminal");
  expect(burstIcon([{label:"修改 a",kind:"diff"}])).toBe("file_diff");
});

test("adjacent tool calls group only across confirmed successes",()=>{
  const events=["读取 a","搜索 b","读取失败","读取 c","读取 d","运行 test","运行 build"].map((label,id)=>({
    id,kind:id===4?"action":"tool",data:{label,ok:id!==2},
  }));
  const groups=activityGroups(events);
  expect(groups.map(g=>g.items.length).join(",")).toBe("2,1,1,1,2");
  expect(groups[1].label).toBe("");
  expect(groups[3].items[0].kind).toBe("action");
});

test("a line question and restored team draft cannot revive one-shot access",()=>{
  expect(draftAccess("full")).toBe("ask");
  expect(draftAccess("auto")).toBe("ask");
  expect(draftAccess("ask")).toBe("ask");
  expect(draftAccess("read")).toBe("read");
});

import {conversationOrder} from "./workbench";
test("queue drafts stay out of recall and started instructions follow execution order",()=>{
  const rows=[
    {turn:1,state:"done" as const,options:{}},
    {turn:2,state:"failed" as const,options:{staged:true},dispatchOrder:36},
    {turn:3,state:"done" as const,options:{staged:true},dispatchOrder:18},
    {turn:4,state:"cancelled" as const,options:{staged:true}},
    {turn:5,state:"blocked" as const,options:{staged:true}},
    {turn:6,state:"cancelled" as const,options:{moved:true}},
    {turn:7,state:"cancelled" as const,options:{staged:true},dispatchOrder:72}
  ];
  expect(conversationOrder(rows).map(t=>t.turn).join(",")).toBe("1,3,2,7");
  expect(rows[1].turn).toBe(2);
});

test("terminal selection masks only the chosen UTF-16 range",()=>{
  const excerpt="就绪 🔒 CODE-17 正常";
  const from=excerpt.indexOf("CODE");
  expect(maskExcerpt(excerpt,from+7,from)).toBe("就绪 🔒 [已遮盖] 正常");
  expect(maskExcerpt(excerpt,from,from)).toBe(excerpt);
});

test("same content with different parent folders stays separately removable",()=>{
  const a={name:"README",text:"v1",parent:"api"},b={...a,parent:"docs"};
  expect(mergeMaterials([a],[b]).map(x=>x.parent)).toEqual(["api","docs"]);
});

import {arrange} from "./graphCanvas";
test("graph ordering remains stable for fan-out, joins and pinned positions",()=>{
  const nodes=["a","b","c","d"].map((id,i)=>({id,title:id,kind:"read" as const,prompt:"",harness:"codex",deps:i===3?["b","c"]:i?["a"]:[]}));
  const layout=arrange({title:"graph",nodes});
  expect(layout[1].y).toBe(layout[2].y);
  expect(layout[1].x<layout[2].x).toBe(true);
  expect(layout[3].y>layout[2].y).toBe(true);
  expect(arrange({title:"pinned",nodes:[{...nodes[0],x:109,y:12}]})[0].x).toBe(109);
});

test("diff selection preserves the original side, range and revision",()=>{
 const file={path:"login.py",turn:4,written:17};
 const d={before:"zero\none\ntwo\nthree\nfour",after:"a\nb\nc\n"};
 const old=diffSelection(file,d,{side:"old",start:1,end:3});
 expect(old?.body).toBe("one\ntwo\nthree");
 expect(old?.label).toBe("login.py · #4 版本 17 · 修改前 L2–4");
 expect(diffSelection(file,d,{side:"new",start:1,end:1})?.body).toBe("b");
 expect(diffSelection(file,d,{side:"new",start:1,end:4})).toBe(undefined);
});

import {parseSeats,seatIntent,seatChoices,resolveMentions} from "./workbench";
test("mentions name a seat, keep its model, and distinguish a new one",()=>{
  const names=[{id:"claude",label:"Claude Code"},{id:"codex",label:"Codex"}];
  expect(parseSeats("和 @Claude 讨论",names)[0].harness).toBe("claude");
  expect(parseSeats("@Claude 2 继续",names)[0].n).toBe(2);
  expect(parseSeats("a@claude.net",names)).toEqual([]);
  expect(seatIntent("你和 @Claude 各自出一版")).toBe("compare");
  expect(seatIntent("和 @Claude 讨论一下")).toBe("talk");
  expect(seatIntent("写完之后再审查")).toBe("sequence");
  expect(seatIntent("@Claude 看看")).toBe("ask");
  const choices=seatChoices(names,"codex",[], "@", {}, "");
  expect(choices.some(item=>item.token==="@Claude "&&item.help==="新的一位")).toBe(true);
  expect(choices.some(item=>item.harness==="claude"&&item.help==="再开一个")).toBe(false);
  expect(choices.some(item=>item.harness==="codex"&&item.token==="@Codex 2 ")).toBe(true);
  const again=seatChoices(names,"claude",[], "", {}, "");
  expect(again.some(item=>item.token==="@Claude 2 "&&item.help==="再开一个")).toBe(true);
  const resolved=resolveMentions("@Claude",names,"codex",[],()=>({model:"opus",effort:"high"}),(h,n)=>h==="claude"&&n===1?{model:"sonnet",effort:"low",once:true}:undefined);
  expect(resolved[0].model).toBe("sonnet");
  expect(resolved[0].once).toBe(true);
  expect(resolved[0].ambiguous).toBe(false);
});

import {charBefore,chipRanges,chipSpans,composerDraft,composerSource,documentEnd,mapChipPos,streamingRanges} from "./composerText";
import {explicitFlow,plannerText} from "./flow";
import {defineExtension, StarterKit, createRichEditor, suggestion} from "nsh/base";
test("completed primitives become ranges and a streamed draft keeps its last line",()=>{
  const paragraph=(text:string)=>({type:"paragraph",content:[{type:"text",text}]});
  const doc={type:"doc",content:[paragraph("hi @Codex 2 next")]};
  expect(chipRanges(doc,100)).toEqual([{from:4,to:12}]);
  expect(chipRanges(doc,6)).toEqual([]);
  expect(chipRanges(doc,12)).toEqual([{from:4,to:12}]);
  expect(chipRanges({type:"doc",content:[paragraph("a@claude.net")]},100)).toEqual([]);
  const code={type:"doc",content:[{type:"codeBlock",content:[{type:"text",text:"@Codex"}]}]};
  expect(chipRanges(code,100)).toEqual([]);
  expect(documentEnd(doc)).toBe(17);
  expect(composerDraft("hello\n")).toBe("hello");
  expect(composerDraft("hello\nworld\n")).toBe("hello\nworld");
});

test("an open markdown marker styles only its unfinished tail",()=>{
  const paragraph=(value:string)=>({type:"paragraph",content:[{type:"text",text:value}]});
  const doc={type:"doc",content:[paragraph("say **hello")]};
  expect(streamingRanges(doc)).toEqual([{from:7,to:12,kind:"bold"}]);
  expect(streamingRanges({type:"doc",content:[paragraph("a * b")]})).toEqual([]);
  expect(streamingRanges({type:"doc",content:[paragraph("*word")]} )).toEqual([{from:2,to:6,kind:"italic"}]);
  const code={type:"doc",content:[{type:"codeBlock",content:[{type:"text",text:"**keep"}]}]};
  expect(streamingRanges(code)).toEqual([]);
});

test("composer source keeps mentions and markdown markers",()=>{
  const text=(value:string,marks?:{type:string}[])=>({type:"text",text:value,marks});
  const paragraph=(content:object[])=>({type:"paragraph",content});
  expect(composerSource({type:"doc",content:[paragraph([text("#src/main.ts")])]} )).toBe("#src/main.ts");
  expect(composerSource({type:"doc",content:[paragraph([text("hello "),text("bold",[{type:"bold"}]),text(" tail")])]} )).toBe("hello **bold** tail");
  expect(composerSource({type:"doc",content:[paragraph([text("a * b")])]} )).toBe("a * b");
  expect(composerSource({type:"doc",content:[{type:"bulletList",content:[{type:"listItem",content:[paragraph([text("item")])]}]}]} )).toBe("- item");
  expect(composerSource({type:"doc",content:[paragraph([text("one"),{type:"hardBreak"},text("two")])]} )).toBe("one\ntwo");
  const editor=createRichEditor({
    extensions:[StarterKit.configure({typography:false,trailingNode:false,image:false,link:{autolink:false}})]
  });
  try{
    for(const sample of ["保留旧客户端兼容性","hello @Codex","#src/main.ts","a * b","use a[0]","**bold**","*em*","`code`","line1\nline2","para\n\nnext","- item","# title","```ts\nconst n = 1\n```"]){
      editor.setContent(sample,"markdown");
      expect(composerSource(editor.doc)).toBe(sample);
    }
  }finally{editor.dispose();}
});

test("a sealed primitive keeps its source and the caret after it",()=>{
  const paragraph=(content:object[])=>({type:"paragraph",content});
  expect(composerSource({type:"doc",content:[paragraph([
    {type:"text",text:"hi "},{type:"chip",attrs:{token:"@Codex"}},{type:"text",text:" and "},
    {type:"chip",attrs:{token:"#src/a.ts"}},{type:"text",text:" "},{type:"chip",attrs:{token:"$plan"}}
  ])]} )).toBe("hi @Codex and #src/a.ts $plan");
  const plain={type:"doc",content:[paragraph([{type:"text",text:"hi @Codex and #src/a.ts $plan"}])]};
  expect(chipSpans(plain,1000).map(span=>span.token)).toEqual(["@Codex","#src/a.ts","$plan"]);
  expect(mapChipPos(15,[{from:4,to:10}])).toBe(10);
  const chip=defineExtension({
    name:"chip",
    node:{group:"inline",inline:true,atom:true,selectable:true,attrs:{token:{default:""}},renderText:"{token}"}
  });
  const editor=createRichEditor({
    extensions:[chip,StarterKit.configure({typography:false,trailingNode:false,image:false,link:{autolink:false}})],
    content:"hi @Codex next",
    format:"markdown"
  });
  try{
    const spans=chipSpans(editor.doc,1000);
    expect(spans.map(span=>span.token)).toEqual(["@Codex"]);
    const head=editor.selection.head??0;
    editor.dispatch({
      steps:spans.map(span=>({stepType:"replace",from:span.from,to:span.to,slice:{content:[{type:"chip",attrs:{token:span.token}}]}})),
      selection:{type:"text",anchor:mapChipPos(head,spans),head:mapChipPos(head,spans)},
      meta:{addToHistory:false}
    });
    expect(composerSource(editor.doc)).toBe("hi @Codex next");
    const node=editor.doc.content?.[0]?.content?.find(item=>item.type==="chip");
    expect(node?.attrs?.token).toBe("@Codex");
    expect(editor.selection.head).toBe(mapChipPos(head,spans));
  }finally{editor.dispose();}
});


test("explicit workflow phrases plan on enter and other requests stay chat",()=>{
  expect(explicitFlow("编排工作流，从牛客拉面经")).toBe(true);
  expect(explicitFlow("  创建工作流")).toBe(true);
  expect(explicitFlow("生成工作流并给出答案")).toBe(true);
  expect(explicitFlow("请帮我编排一下")).toBe(false);
  expect(plannerText("/workflow 审查")).toBe(true);
  expect(plannerText("先写代码再审查")).toBe(false);
});

test("leading slash commands seal only after whitespace while paths and mid-line slashes stay text",()=>{
  const paragraph=(content:object[])=>({type:"paragraph",content});
  const text=(value:string)=>({type:"text",text:value});
  expect(chipSpans({type:"doc",content:[paragraph([text("/workflow 审查 @Codex ")])]},100).map(s=>s.token)).toEqual(["/workflow","@Codex"]);
  expect(chipSpans({type:"doc",content:[paragraph([text("/plan")])]},5)).toEqual([]);
  expect(chipSpans({type:"doc",content:[paragraph([text("/tmp/foo bar")])]},100)).toEqual([]);
  expect(chipSpans({type:"doc",content:[paragraph([text("查看 /plan 详情")])]},100)).toEqual([]);
  expect(chipSpans({type:"doc",content:[paragraph([text("第一行"),{type:"hardBreak"},text("/review 变更")])]},100).map(s=>s.token)).toEqual(["/review"]);
  expect(composerSource({type:"doc",content:[paragraph([{type:"chip",attrs:{token:"/workflow"}},text(" 审查")])]})).toBe("/workflow 审查");
  const mixed={type:"doc",content:[paragraph([text("hi"),{type:"chip",attrs:{token:"@Codex"}},text(" ok")])]};
  expect(charBefore(mixed,1)).toBe("");
  expect(charBefore(mixed,3)).toBe("i");
  expect(charBefore(mixed,4)).toBe("x");
  expect(charBefore(mixed,5)).toBe(" ");
  const editor=createRichEditor({
    extensions:[StarterKit.configure({typography:false,trailingNode:false,image:false,link:{autolink:false}})],
    plugins:[suggestion({key:"at",char:"@",allowedPrefixes:[" "]})]
  });
  try{
    editor.run({command:"insertText",text:"@"});
    expect(editor.suggestion("at")?.active).toBe(true);
  }finally{editor.dispose();}
});
