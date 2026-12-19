// No native module, filesystem calls, shell commands or network requests.
import {Storage} from "nsh";
const tools={codex:true,claude:true,sdk:true,node:true,runtime:true};
const hub=["codex","claude"].map(id=>({id,title:id==="codex"?"Codex":"Claude Code",state:"ready",usable:true,models:[],skills:[],mcp:[]}));
const session={session:1,title:"兼容旧客户端",cwd:"/sample/Legato",updated:1};
const current={...session,turns:[] as object[],messages:[] as object[],guidance:[],kept:[],capacities:[],bindings:[],activity:[],versions:[],queue:{entries:[],token:""},tasks:{items:[],rev:1},policy:{mode:"manual",target:"",rev:1}};
const sessions=[session,...["历史与进度","对照两个回答","运行中的任务"].map((title,i)=>({...session,title,session:i+3}))];
const team=hub.map(h=>({harness:h.id,model:"",effort:"",access:"read"}));
const evidence=(ok:number)=>({kind:"tool",label:"运行 pnpm test · .",body:"运行 pnpm test · . · "+(ok?"完成\n通过":"未完成\n示例检查失败"),ok});
const members=team.map((prefs,slot)=>({slot,prefs,session:10+slot,kind:"original",turn:10+slot,state:"done",
  reply:(slot?"建议保留旧响应，并在新协议下切换。":"建议独立维护两个版本。")+"\n\n```ts\nconst version = "+(slot+1)+"\n```",
  patches:[{path:"client.ts",patch:"--- a/client.ts\n+++ b/client.ts\n@@ -1 +1 @@\n-old\n+v"+(slot+1)}],checks:slot?[evidence(0),evidence(1)]:[]}));
const round={anchor:9,session:4,mode:"compare",state:"choice",prompt:"对照两个方案",meta:{team,limit:1,steps:1},members,lines:[]};
const read={access:"read",model:"",effort:"",profile:""};
const task=(turn:number,state="done")=>({turn,state,harness:"codex",prompt:"第 "+turn+" 轮 · 校验兼容性",options:read});
const nodes=["梳理调用方","更新接口","复核兼容性"].map((title,i)=>({id:"n"+(i+1),kind:i===1?"write":"read",harness:hub[i%2].id,title,deps:i?["n"+i]:[],prompt:title}));
const graph={title:"接口兼容",nodes};
const flow={id:7,session:1,rev:2,after:0,title:graph.title,versions:[graph,{...graph,title:"兼容性检查"}],requests:[],events:[],runs:[{id:1,version:1,steps:{n1:{state:"done",pass:true},n2:{state:"done",pass:true,version:1,evidence:[evidence(0)]},n3:{state:"active"}},state:"running"}]};
const spec={name:"每日兼容性检查",trigger:"daily",time:"09:00",access:"read",harness:"codex",team:[],cwd:session.cwd,prompt:"检查客户端",dirs:[],commands:[],policy:"merge"};
const terminalCommand="pnpm run test --filter compatibility --filter sdk-legacy --filter service-client --filter tests-last-argument";
let fileAttempt=0,held=false,loseOnce=false,submitted="",actions=0;
const history=Array.from({length:1000},(_,i)=>task(i+1));
const messages=history.map(({turn})=>({turn,seq:turn,role:"assistant",body:"已核对历史记录 "+turn+"。"}));
let ticks=0;
let executionFixture:Partial<typeof current>|null=null;
function snapshot(id:number){
  const active=id===3?hub.map((h,i)=>({session:3,turn:1001+i,harness:h.id,state:"running"})):id===5?[{session:5,turn:5,harness:"codex",state:"running"}]:[];
  const detail={...current,session:id};
  if(executionFixture&&id===1)return {...initial,work:{...initial.work,items:[]},inbox:[],sessions,current:{...detail,...executionFixture}};
  if(id===3){
    const progress=++ticks;
    detail.turns=[...history,{...task(1001,"running"),streamCursor:progress,partial:"执行中 · "+progress},{...task(1002,"running"),harness:"claude",partial:"另一条进度 · "+progress}];
    detail.messages=messages;
  }
  if(id===4)detail.turns=[{...task(9),round}];
  if(id===5){
    detail.turns=[{...task(5,"running"),partial:"正在检查项目中的调用方。",steer:true}];
    if(submitted)detail.turns.push({...task(6,submitted==="并行"?"unknown":"queued"),prompt:submitted+" · "+actions});
  }
  return {...initial,active,desk:{...initial.desk,projects:id&&id!==2?[session.cwd]:[]},
    sessions:current.turns.length?[{session:2,cwd:null,title:"保留旧客户端兼容性",updated:2},...sessions]:sessions,
    current:id?{...detail,cwd:id===2?null:session.cwd}:null};
}
const initial={
  desk:{id:"demo",places:[{id:"demo",name:"个人",waiting:0}],projects:[],points:[],links:[],branches:[],advice:[] as {ask:string;question:number;text:string;state:string}[]},
  hub,tools,worker:true,draining:false,decisions:[],reviews:[],rescues:[],pendingMemory:[],active:[],
  work:{items:[flow],running:[],templates:[],inbox:[]},
  automation:{rules:[{id:1,rev:1,spec,enabled:1,active:0,count:1,waiting:0}],notes:[],login:false,notify:0,paused:0},
  sessions:[session],inbox:[41,42].map((id,i)=>({id,title:"适配客户端",prompt:"允许写入示例目录中的一个文件",turn:id,session:1,anchor:39,slot:i,harness:hub[i].id,state:"waiting",
    fields:[{kind:"write",id:"choice",cwd:session.cwd,question:"更新 "+(i?"说明文档":"接口定义"),patch:"修改示例文件",multi:false,free:false,options:[{label:"仅允许本次"},{label:"拒绝"}]}]}))
};
const model=(id:string,title:string,window:number,levels:string[],isDefault=false)=>({id,title,window,levels,isDefault,modalities:id==="b"?["text"]:["text","image"]});
const levels=["low","medium","high","xhigh"];
function handle(q:any){
  switch(q.op){
    case "snapshot":return snapshot(q.session);
    case "tail":return {cursor:q.cursor+1,text:"·",state:"running"};
    case "flow":if(q.action==="plan")return {session:q.session||1,flow:7};if(q.action==="preview")return {rev:2,preview:{from:1,to:2,affected:[{node:"n2",title:"更新接口",before:"active"}],writes:[],grants:[{node:"n2",title:"更新接口",kind:"write"}]}};return {};
    case "read":return "保留旧客户端兼容性。\n更新接口说明。";
    case "files":return [{path:"README.md",folder:false}];
    case "auto":
      if(q.action==="pauseAll")initial.automation.paused=1;
      if(q.action==="resumeAll")initial.automation.paused=0;
      if(q.action==="detail")return {spec,cause:[],result:"通过",state:"done"};
      if(q.action==="history")return [{session:6,rev:1,started:1,ended:2,cause:[],state:"done",summary:"通过"}];
      return {};
    case "media":
      if(q.name==="retry.txt"&&fileAttempt++===0)throw Error("读取失败");
      return q.name==="sample.png"?{name:q.name,image:"sample-image",text:"",size:12}:{name:q.name,text:q.name||""};
    case "pty":
      if(q.action==="new")return "fake-pty";
      if(q.action==="bind")held=true;
      if(q.action==="reclaim"){held=false;loseOnce=true}
      if(q.action==="poll"&&loseOnce){loseOnce=false;throw Error("终端已离线")}
      return {dir:session.cwd,pid:1,ready:true,held,private:false,cursor:1,done:false,text:""};
    case "steer":return {};
    case "models":return q.harness==="codex"?[model("a","模型甲",100,levels,true),model("b","模型乙",80,levels)]:[model("c","模型丙",0,[],true)];
    case "hub":return {profiles:[],skills:[],mcp:[]};
    case "memory":return {root:"",entries:[],materials:[],native:[],jobs:[],flows:[],bytes:0,compressed:false};
    case "meter":return q.targets.map((p:any,i:number)=>({target:p.harness,counts:[i?92:68,0,0,0],images:0,
      compressed:q.prompt.includes("[Legato 附件 · budget.txt]\nbudget.txt"),earlier:[1]}));
    case "desk":
      if(q.action==="consult")initial.desk.advice.push({ask:q.text,question:q.question,state:"running",text:""});
      return null;
    case "answer":{
      if(q.id===71){
        const result=JSON.parse(q.answer);
        if(result.action!=="accept"||result.content.jobs!==2||result.content.cache!==false)throw Error("表单值或类型不正确");
      }
      const advice=initial.desk.advice[0];
      if(advice&&q.id===42){
        if(JSON.parse(q.answer).choice!=="仅允许本次")throw Error("审批项错误");
        advice.state="done";advice.text="旧版本可以继续使用。";
        initial.inbox.unshift({...initial.inbox[0],id:43,turn:43,anchor:0,title:"另一项任务"});
      }
      if(advice&&q.id===41&&JSON.parse(q.answer).choice!=="拒绝")throw Error("拒绝项错误");
      initial.inbox=initial.inbox.filter(v=>v.id!==q.id);return {};
    }
    case "send":{
      if(q.terminal){
        current.turns.push({...task(88),prompt:q.text,options:{...read,terminal:q.terminal}});current.messages.push({turn:88,seq:88,role:"assistant",body:JSON.stringify({command:terminalCommand,reason:"建议先执行兼容性测试，确认旧版 SDK 仍可使用。"})});
        if(q.text.includes("DEMO-PRIVATE")||!q.text.includes("[已遮盖]"))throw Error("分享文本错误");
        return {session:1,turn:88};
      }
      if(q.text==="比较容量"&&(q.team?.[0]?.window!==100||q.team?.[1]?.window!==80))throw Error("没有按实例传递容量");
      if(q.session===5){actions++;submitted=q.immediate?"并行":q.queue?"排队":"错误";return {session:5,turn:6}}
      const turn=current.turns.length+1;
      const body="第 "+turn+" 次发送 · "+q.harness+" · "+(q.effort||"默认");
      current.turns.push({turn,state:"done",harness:q.harness,prompt:q.text,options:q,activity:[]});
      current.messages.push({turn,seq:turn,role:"assistant",body});
      return {session:2,turn};
    }
    default:return null;
  }
}
export const Runtime={request:async(raw:string)=>{
  const q=JSON.parse(raw);
  if(q.op==="media"&&q.name==="slow.txt")await new Promise(resolve=>setTimeout(resolve,1750));
  if(q.op==="desk"&&q.action==="loadUI"){
    if(await Storage.getItem("demo-form")==="1"){
      const form={...initial.inbox[0],id:71,turn:71,anchor:0,title:"验证项目配置"};
      Object.assign(form,{fields:[
        {interaction:"form",source:"模拟工具",message:"核对构建参数",id:"jobs",question:"并发数量",required:true,type:"integer",minimum:1,maximum:4},
        {interaction:"form",id:"cache",question:"使用缓存",required:true,type:"boolean"}
      ]});
      initial.inbox=[form];
    }
    executionFixture=JSON.parse(await Storage.getItem("demo-execution")||"null");
    const state=await Storage.getItem("demo-restore");
    if(state)return JSON.stringify({data:JSON.parse(state)});
  }
  return JSON.stringify({data:handle(q)});
}};
