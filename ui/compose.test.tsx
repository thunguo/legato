import {open,test,expect} from "nsh/test";
import {emptyWork} from "./flow";

const snapshot={rescues:[],reviews:[],desk:{id:"",places:[],projects:[],points:[],links:[],branches:[],advice:[]},
    hub:[],automation:{rules:[],notes:[],login:false,notify:0,paused:0},pendingMemory:[],work:emptyWork,
    decisions:[],sessions:[],active:[],current:null,inbox:[],worker:true,draining:false,
    tools:{codex:true,claude:false,node:false,sdk:false,runtime:true}};

for(const prompt of ["每天跑测试为什么这么慢？","请审查 #123 和 #456 的区别","每周五下午三点检查兼容性","这个项目以后统一使用 pnpm","记住我的偏好","创建工作流先检查再审查"]){
 test("Enter sends one normal message for "+prompt,async()=>{
  const calls:string[]=[];
  const app=await open("../App.tsx",{width:1160,height:780,platform:"macos",modules:{
    "legato-native":{"Runtime.request":(input:string)=>{
      const {op,action,harness,text}=JSON.parse(input);
      if(op==="send"||op==="flow"||op==="auto"&&action==="compose"||op==="memory"&&action==="add"){
        calls.push([op,harness,text].join("|"));
        return JSON.stringify({error:"synthetic stop"});
      }
      const data=op==="snapshot"?snapshot:action==="choices"?{profiles:[],skills:[]}:op==="defaults"?"read":null;
      return JSON.stringify({data});
    }}
  }});
  await app.waitFor("id:composer");
  await app.type("id:composer",prompt);
  await app.waitUntil(()=>app.enabled("id:send"));
  await app.keyboard.press("enter");
  await app.waitUntil(()=>calls.length>0);
  await app.wait(200);
  expect(calls).toEqual(["send|codex|"+prompt]);
  expect(app.value("id:composer")).toBe(prompt);
 },15000);
}

test("editing the composer drops a delayed proposal without saving it",async()=>{
 let polls=0,finished=false;
 const writes:string[]=[];
 const app=await open("../App.tsx",{width:1160,height:780,platform:"macos",modules:{
    "legato-native":{"Runtime.request":(input:string)=>{
      const {op,action}=JSON.parse(input);
      if(op==="auto"&&action==="compose")return JSON.stringify({data:{turn:81}});
      if(op==="auto"&&action==="proposal"){
        polls++;
        return JSON.stringify({data:finished?{state:"done",draft:{kind:"memory",scope:"user",body:"stale"}}:{state:"running"}});
      }
      if(op==="send"||action==="save"||action==="add")writes.push(op);
      const data=op==="snapshot"?snapshot:action==="choices"?{profiles:[],skills:[]}:op==="defaults"?"read":null;
      return JSON.stringify({data});
    }}
 }});
 await app.waitFor("id:composer");
 await app.type("id:composer","记住我的偏好");
 await app.waitFor("id:intent-suggestion");
 await app.press("id:intent-suggestion");
 await app.waitUntil(()=>polls>0);
 await app.type("id:composer","新的问题");
 finished=true;
 await app.wait(920);
 expect(app.shows("id:save-proposal")).toBe(false);
 expect(app.value("id:composer")?.includes("新的问题")).toBe(true);
 expect(writes).toEqual([]);
},15000);
