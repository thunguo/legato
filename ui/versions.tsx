import {radii} from "./design";
import { Textarea } from "nsh-longbridge";
import { View, Text, signal, computed, Scroll } from "nsh";

import {revisionPrefs} from "./workbench";
import {type Client,type Turn,nameOf,accessName} from "./client";
import { motion, muted, text, row, IconButton, Button, theme as t } from "./common";

export function Versions(p:{c:Client;turn:Turn;revealed?:boolean}){
 const c=p.c;
 const id=()=>p.turn.turn;
 const family=computed(()=>{
   const versions=c.current()?.versions||[];
   const key=versions.find(v=>v.turn===id())?.original;
   return key?versions.filter(v=>v.original===key):[];
 });
 const at=()=>family().findIndex(v=>v.turn===id());
 function go(delta:number){
   const next=family()[at()+delta];
   if(next)c.jumpTurn(next.session,next.turn);
 }
 const kind=signal("dialog"),point=signal(0),attachments=signal(true);
 const current=computed(()=>c.editing()?.session===c.sid()&&c.editing()?.turn===id()?c.editing():null);
 const source=()=>(p.turn.options.submitted||p.turn.prompt).split("\n\n[Legato 附件 · ")[0];
 const prior=computed(()=>{
   const m=c.current()?.messages||[];
   const stop=m.find(x=>x.turn===id())?.seq;
   return m.findLast(x=>x.seq<(stop||0)&&x.role==="assistant")?.seq||0;
 });
 const points=computed(()=>c.desk().points.filter(v=>v.seq===prior()));
 function start(){
   if(c.pending())return;
   if(c.editing()){c.error.set("请先完成或取消正在编辑的历史消息");return}
   kind.set("dialog");point.set(0);attachments.set(true);
   c.editing.set({session:c.sid(),turn:id(),text:source()});
 }
 const prefs=computed(()=>c.multi()
   ?revisionPrefs(p.turn.harness,!!p.turn.plan_mode,!!c.cwd(),p.turn.options)
   :revisionPrefs(c.target(),c.choice().plan,!!c.cwd(),{...c.config(),access:c.access()}));
 function submit(){
   const text=current()?.text||"",harness=prefs().harness;
   if(!text.trim()||c.pending())return;
   if(harness==="auto"){c.error.set("请先选择一个具体的执行者");return}
   const m=attachments();
   // A dynamic reference may have changed since it was first attached.
   // Use the material actually sent for this turn, never re-read its source.
   const extras=m?p.turn.prompt.slice(source().length):"";
   void c.act("send",{session:c.sid(),text:text+extras,...prefs(),exclude:c.excluded(),
     images:m?p.turn.options.images:[],
     edit:{turn:id(),kind:current()?.restored?"dialog":kind(),point:point()||undefined}},v=>{
      c.editing.set(null);
      setTimeout(()=>c.jumpTurn(v.session,v.turn),0);
   });
 }
 const showControls=()=>!!p.revealed||!!current()||family().length>1;
 const hasAction=()=>family().length>1||(p.turn.state==="done"&&(!p.turn.round||p.turn.round.state==="done"));
 return <View style={{gap:7,marginTop:-6}}>
   <If when={hasAction()}>
     <View
       style={{
         ...row,
         gap:2,
         justifyContent:"flex-end",
         height:18,
         marginBottom:family().length>1||current()?0:-6,
         opacity:showControls()?1:0,
         pointerEvents:showControls()?"auto":"none",
       }}
     >
       <If when={family().length>1}>
         <If when={at()>0}><IconButton id={"version-prev-"+id()} label="上一版本" icon="chevron_left" size={13} action={()=>go(-1)}/></If>
         <Text style={muted(12,500)}>{at()+1} / {family().length}</Text>
         <If when={at()+1<family().length}><IconButton id={"version-next-"+id()} label="下一版本" icon="chevron_right" size={13} action={()=>go(1)}/></If>
       </If>
       <If when={p.turn.state==="done"&&(!p.turn.round||p.turn.round.state==="done")}><IconButton id={"edit-turn-"+id()} icon="square_pen" label="编辑并创建新版本" size={13} action={start}/></If>
     </View>
   </If>
   <If when={current()}>{e=>
     <View style={{borderColor:t().border,borderWidth:1,borderRadius:radii.sheet,padding:12,gap:9}}>
       <Text style={text(13,600)}>编辑历史消息 · 原对话保留</Text>
       <Textarea accessibilityLabel="编辑消息" testID="edit-text" autoFocus value={e().text} onChange={v=>c.editing.set({...e(),text:v.value})}
          style={{...text(15),...motion(95),height:86,padding:9,borderRadius:radii.sheet,backgroundColor:t().fill,borderWidth:0}}/>
       <If when={e().restored}><Text style={muted(12)}>已撤销本轮修改 · 将基于当前目录发送</Text></If>
       <If when={c.cwd()&&!e().restored}>
        <View style={{...row,gap:5,flexWrap:"wrap"}}>
          <Button id="edit-dialog" primary={kind()==="dialog"} label="当前目录" action={()=>kind.set("dialog")}/>
          <Button id="edit-work" primary={kind()==="work"} label="独立副本" action={()=>kind.set("work")}/>
          <If when={points().length}><Button id="edit-history" primary={kind()==="history"} label="检查点" action={()=>{kind.set("history");point.set(points()[0].id)}}/></If>
        </View>
        <If when={kind()==="history"}><Scroll style={{maxHeight:96}}><Each of={points()}>{v=>
         <Button primary={v().id===point()} id={"edit-point-"+v().id} label={v().title+" · "+v().files+" 个文件"} action={()=>point.set(v().id)}/>
        }</Each></Scroll></If>
        <Text style={muted(12)}>{kind()==="dialog"?"保留当前文件状态。新修改需重新审批。":kind()==="work"?"复制当前项目，原目录不变。":"从这条消息前的检查点恢复受管文件到独立副本。"}</Text>
       </If>
       <If when={p.turn.options.images?.length||p.turn.options.refs?.length||source()!==(p.turn.options.submitted||p.turn.prompt)}>
        <Button label={attachments()?"附带原始快照与图片":"不附带原始快照与图片"} action={()=>attachments.set(!attachments())}/>
       </If>
       <View style={{...row,gap:6}}>
         <Text style={{...muted(),flex:1}}>发给 {nameOf(prefs().harness)} · {prefs().plan?"计划 · ":""}{accessName[prefs().access]}</Text>
         <Button id="edit-cancel" label="取消" action={()=>c.editing.set(null)}/>
         <Button id="edit-submit" primary disabled={!e().text.trim()||c.pending()} label="发送新版本" action={submit}/>
       </View>
     </View>
   }</If>
 </View>;
}
