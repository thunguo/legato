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
