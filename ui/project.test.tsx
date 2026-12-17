import { open, test, expect } from "nsh/test";

function openWithPicker(pick:()=>string|null|Error,session=0){
  return open("../App.tsx",{width:1220,height:790,platform:"macos",modules:{
    "legato-native":{"Runtime.request":(input:string)=>{
      if(input==="pickFolder"){
        const result=pick();
        return JSON.stringify(result instanceof Error?{error:result.message}:{data:result});
      }
      const {op,action}=JSON.parse(input);
      if(action==="loadUI"&&session)return JSON.stringify({data:{session,project:null,side:true,texts:{[session]:"原会话草稿"}}});
      if(action==="choices")return JSON.stringify({data:{profiles:[],skills:[]}});
      return JSON.stringify({data:op==="defaults"?"read":null});
    }}
  }});
}

test("opening a folder switches the composer to the selected project",async()=>{
  const app=await openWithPicker(()=>"/tmp/legato-project");
  await app.press("打开文件夹");
  await app.waitFor("legato-project");
  expect(app.shows("id:dock")).toBe(true);
});

test("cancelling the folder picker keeps the active session and draft",async()=>{
  let picked=false;
  const app=await openWithPicker(()=>{picked=true;return null},7);
  await app.waitUntil(()=>app.value("id:composer")==="原会话草稿");
  await app.press("打开文件夹");
  await app.waitUntil(()=>picked);
  expect(app.shows("id:select-project")).toBe(false);
  expect(app.value("id:composer")).toBe("原会话草稿");
});

test("the header can retry a failed folder pick",async()=>{
  let attempts=0;
  const app=await openWithPicker(()=>++attempts===1?new Error("无法打开目录选择器"):"/tmp/retry-project");
  await app.press("id:select-project");
  await app.waitFor("无法打开目录选择器");
  await app.press("id:select-project");
  await app.waitFor("retry-project");
  expect(app.shows("无法打开目录选择器")).toBe(false);
});
