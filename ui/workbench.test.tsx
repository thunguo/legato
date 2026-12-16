import {test,expect} from "nsh/test";
import {groupTune,modelFor,tuneLevel,pushTrail,requestKey,activeAdvice,type Place} from "./workbench";
import type {Instance} from "./client";
import {flowState,emptyWork} from "./flow";

const catalog={
  codex:[{id:"a",title:"A",levels:["low","high"],isDefault:true},{id:"b",title:"B",levels:["low"]}],
  claude:[{id:"s",title:"S",levels:["low","high","max"]}]
};
const team:Instance[]=[
  {harness:"codex",model:"",effort:"",access:"ask"},
  {harness:"claude",model:"s",effort:"",access:"read",profile:"review"},
  {harness:"codex",model:"b",effort:"low",access:"read"}
];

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
  const group=mergeMaterials([{...a,image:"image1"},{...a,id:12}],[a,b]);
  expect(group.length).toBe(4);
  expect(new Set(group.slice(2).map(m=>m.name)).size).toBe(2);
  expect(mergeMaterials(group,[{...a,id:12,text:"new"}])[1].text).toBe("new");
});

import {runningTotal} from "./workbench";
test("activity counts execution only, grouped by workflow and gated on a live worker",()=>{
  expect(runningTotal([{state:"waiting"},{flow:4,state:"waiting"},{flow:5,state:"queued"}],true)).toBe(0);
  const running=[{flow:1,state:"running" as const},{flow:1,state:"running" as const},{state:"running" as const}];
  expect(runningTotal(running,true)).toBe(2);
  expect(runningTotal(running,false)).toBe(0);
});

import {activityGroups} from "./workbench";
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
