import { Textarea } from "nsh-longbridge";
import { View, Text, signal, computed, effect, untracked, cleanup } from "nsh";

import {type Client,type MemoryEntry,type MemoryData,type ReviewPolicy,nameOf,request} from "./client";
import { Button, IconButton, muted, row, text, theme as t } from "./common";
import {cleanGraph,explicitFlow,type Graph} from "./flow";
import type {Spec} from "./automation";
import { formField } from "./formControls";

const scopes={session:"当前会话",workspace:"当前工作空间",user:"个人 · 跨项目",project:"项目记忆",instruction:"项目指令"};
type Scope=keyof typeof scopes;
type Draft={kind:"memory"|"instruction";scope:Scope;body:string}|{kind:"automation";spec:Spec}|{kind:"workflow";graph:Graph;error?:string}|{kind:"review";reviewer:string;developer?:string;enabled:boolean};
type Reply={state:string;draft?:Draft;error?:string};
const automatic=/^\s*\/auto(?:mation)?\b/i;
export function hint(v:string){
 if(!v.trim()||/[?？]\s*$/.test(v))return "";
 if(/每天|每周|每隔|每次提交|自动化|定时/.test(v))return "自动化";
 if(/持续审查|自动审查|每次修改后|改完都/.test(v))return "审查规则";
 if(/项目指令|项目规范|这个项目以后|本项目统一/.test(v))return "项目指令";
 if(/记住|请记下|记忆|以后都|我的偏好/.test(v))return "记忆";
 if(/工作流|先.+再.+|#(?:codex|claude|kimi|opencode|pi|dsh|antigravity)\b.*#[a-z]/i.test(v))return "工作流";
 return "";
}
export function Proposal(p:{c:Client}){
 const {c}=p;
 const previous=signal<MemoryEntry|null>(null);
 const running=signal(false),note=signal(""),body=signal<string|null>(null),scope=signal<Scope>("session"),saved=signal("");
 const lead=()=>c.multi()&&c.team().length?c.team()[0]:{harness:c.target(),...c.config()};
 const key=computed(()=>JSON.stringify([c.page(),c.importScope(),c.draft(),lead(),c.team(),c.mode(),c.materials().length,c.choice().plan,c.staging(),c.planning(),!!c.policy()]));
 const eligible=()=>c.page()==="chat"&&!c.policy()&&!c.choice().plan&&!c.staging()&&!c.planning()&&!c.materials().length&&!c.inDiscussion()&&!!c.draft().trim();
 const suggestion=()=>eligible()&&c.draft()!==c.autoBypass()&&!running()&&body()===null&&!note()&&!saved()&&(automatic.test(c.draft())||!!hint(c.draft())||c.suggestFlow()&&!/[?？]\s*$/.test(c.draft()));
 let serial=0,timer:number|undefined,seen=c.propose();
 function clear(){
   serial++;clearTimeout(timer);previous.set(null);running.set(false);body.set(null);note.set("");saved.set("");
 }
 cleanup(()=>{serial++;clearTimeout(timer)});
 effect(()=>{key();untracked(clear)});
 effect(()=>{const n=c.propose();if(n!==seen){seen=n;untracked(()=>void start())}});
 async function start(){
   if(running()||c.pending())return;
   if(!eligible()){c.error.set("请在普通消息中输入要拟定的内容，附件不会参与拟定。");return}
   const h=lead(),which=c.desk().id,root=c.cwd()||"",team=c.team().map(m=>m.harness);
   if(!h||h.harness==="auto"){c.error.set("请先选定负责拟定的执行者。");return}
   clear();running.set(true);
   const token=serial,source=key(),current=()=>serial===token&&key()===source;
   const failed=(e:unknown)=>{if(current()){running.set(false);note.set((e as Error).message)}};
   async function poll(turn:number){
     if(!current())return;
     try{
       const reply=await request<Reply>("auto",{action:"proposal",_space:which,turn});
       if(!current())return;
       if(["queued","running","waiting"].includes(reply.state)){timer=setTimeout(()=>void poll(turn),420);return}
       if(!reply.draft||reply.state!=="done")throw new Error(reply.error||"未能拟定，请调整要求");
       const d=reply.draft;
       if(d.kind==="review"){
         const prev=await request<ReviewPolicy>("review",{action:"policy",root,_space:which});
         if(!current())return;
         if(c.reviewsDraft.has(root))throw new Error("项目还有未保存的审查设置，请先处理。");
         c.reviewsDraft.set(root,{...prev,enabled:d.enabled,developer:d.developer||prev.developer,reviewer:d.reviewer,approveCheck:false,autoFix:false});
         c.projectTabs.set(root,"持续审查");c.openProject(root);
       }else if(d.kind==="automation"){
         const spec=d.spec;
         if(team.length>1&&!spec.graph){
           if(!spec.team.length){spec.team=team;spec.mode=c.mode()}
           else if(team.length===spec.team.length&&team.every((id,i)=>spec.team[i]===id)&&!spec.mode)spec.mode=c.mode();
         }
         c.createRule(spec);
       }else if(d.kind==="workflow"){
         c.openFlow(0);
         if(c.wf.draft())throw new Error("画布有未保存的草稿，请先保存或放弃后再拟定。");
         c.wf.change(cleanGraph(d.graph));c.wf.tab.set("map");
         if(d.error)note.set(d.error);
         else c.draft.set("");
       }else{
         if(d.scope==="session"&&!c.sid())throw new Error("还没有会话，请在已有会话中添加这条记忆。");
         if(d.scope==="instruction"){
           const library=await request<MemoryData>("memory",{action:"list",_space:which,session:c.sid(),cwd:root});
           if(!current())return;
           previous.set(library.entries.find(m=>m.scope==="workspace"&&m.kind==="rule"&&m.state==="active")||null);
         }
         scope.set(d.scope);body.set(d.body);
       }
       running.set(false);
     }catch(e){failed(e)}
   }
   try{
     const v=await request<{turn:number}>("auto",{action:"compose",_space:which,cwd:root,text:c.draft(),harness:h.harness,model:h.model,effort:h.effort,team,mode:c.mode()});
     await poll(v.turn);
   }catch(e){failed(e)}
 }
 function hide(){clear();c.autoBypass.set(c.draft())}
 function save(){
   const token=serial;
   const before=previous(),value=(body()||"").trim(),where=c.importScope(),what=scopes[scope()];
   c.memory(before?"edit":"add",{scope:scope(),id:before?.id,rev:before?.rev,body:before?before.body+"\n"+value:value},()=>{
     if(serial!==token)return;
     c.draft.set("");clear();
     setTimeout(()=>{if(where===c.importScope()&&!c.draft()&&c.page()==="chat")saved.set("已保存到"+what)},0)
   });
 }
 return <If when={suggestion()||running()||body()!==null||note()||saved()}>
   <View style={{gap:6,paddingHorizontal:8}}>
    <View style={{...row,gap:6,flexWrap:"wrap"}}>
     <If when={suggestion()}>
       <Button id="intent-suggestion" label={"让 "+nameOf(lead().harness)+" 拟定"+(hint(c.draft())||(c.suggestFlow()?"工作流":"自动化"))+"…"} action={()=>void start()}/>
       <Text style={muted(11)}>{automatic.test(c.draft())?"回车只拟定，保存后才生效":explicitFlow(c.draft())?"回车开始拟图":"回车仍发送消息"}</Text>
     </If>
     <If when={running()}><Text style={muted(12)}>{nameOf(lead().harness)} 正在只读拟定 · 修改输入将忽略这次结果</Text></If>
     <If when={note()||saved()}><Text style={{...muted(12),flex:1}}>{note()||saved()}</Text></If>
     <If when={note()}><Button label="重新拟定" action={()=>void start()}/></If>
     <If when={body()!==null}>
       <Text style={{...text(12,540,t().primary),flex:1,numberOfLines:2}}>{previous()?"追加至":"新增至"}{scopes[scope()]}{["project","instruction"].includes(scope())?" · "+c.cwd():""}</Text>
       <Button primary id="save-proposal" label="确认添加" disabled={c.pending()||!(body()||"").trim()} action={save}/>
     </If>
     <IconButton icon="x" label={running()?"忽略本次结果":"关闭建议"} action={hide}/>
    </View>
    <If when={previous()}>{old=><Text style={{...muted(12),numberOfLines:3}}>保留现有指令 · {old().body}</Text>}</If>
    <If when={body()!==null}><Textarea accessibilityLabel="提案内容" testID="proposal-body" submitBehavior="newline" value={body()||""} style={formField(68,true)} onChange={e=>body.set(e.value)}/></If>
   </View>
 </If>
}
