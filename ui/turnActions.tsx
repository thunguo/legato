import {View,Text,Scroll,computed,signal,type JSX} from "nsh";
import {DiffView} from "nsh/base";
import {type Client,type Turn,nameOf,accessName} from "./client";
import {revisionPrefs} from "./workbench";
import {Button,Icon,IconButton,muted,text,row,theme as t} from "./common";

type Part={key:string;conflict:boolean;diff:string};
type Change={path:string;manual:string;parts:Part[];linked?:string[]};
type Preview={point?:number;token:string;files:Change[];checks:{label:string;ok:number;stale:boolean}[]};
type Mode="retry"|"undo"|"edit";
export function TurnActions(p:{c:Client;turn:Turn;children:JSX.Element}){
 const c=p.c,turn=()=>p.turn.turn;
 const data=signal<Preview|null>(null),mode=signal<Mode>("retry"),chosen=signal<string[]>([]);
 const agent=signal(""),reset=signal(false),showAgents=signal(false),note=signal("");
 const files=computed(()=>data()?.files||[]);
 const parts=computed(()=>files().flatMap(f=>f.parts));
 const safe=computed(()=>parts().filter(h=>!h.conflict).map(h=>h.key));
 const original=()=>p.turn.harness;
 const canRetry=()=>p.turn.state==="done";
 const prefs=computed(()=>revisionPrefs(agent(),agent()==="codex"&&!!p.turn.plan_mode,!!c.cwd(),
    agent()===original()?p.turn.options:{access:p.turn.options.access==="read"?"read":"ask",...(agent()===c.target()?c.config():{})}));
 const partial=()=>chosen().length!==parts().length;
 const needsUndo=()=>mode()!=="retry"||reset();
 const noImages=()=>!!p.turn.options.images?.length&&!["codex","claude"].includes(agent());
 const blocked=()=>c.pending()||c.busy()||(needsUndo()&&(!chosen().length||mode()!=="undo"&&partial()))||
    mode()==="retry"&&(noImages()||!!c.unavailable(agent()));
 function open(next:Mode){
    const session=c.sid();
    if(c.editing()){c.error.set("请先完成或取消正在编辑的历史消息");return}
    void c.act("changes",{session,turn:turn()},(v:Preview)=>{
      if(c.sid()!==session)return;
      data.set(v);agent.set(original());mode.set(next);showAgents.set(false);
      reset.set(false);note.set("");chosen.set(v.files.flatMap(f=>f.parts.filter(x=>!x.conflict).map(x=>x.key)));
    });
 }
 function toggle(ids:string[]){
    for(const file of files()){
      if(file.linked?.some(k=>ids.includes(k)))ids=file.linked;
    }
    const set=new Set(chosen()),all=ids.every(id=>set.has(id));
    for(const key of ids)if(all)set.delete(key);else set.add(key);
    chosen.set([...set]);
 }
 function branch(){
    const point=data()?.point;
    if(!point)return;
    c.deskAction("branch",{kind:"history",point,name:"修改前 · "+p.turn.prompt.slice(0,32)},v=>{
        data.set(null);c.switchTo(v.session);
    });
 }
 function go(){
    if(blocked())return;
    const session=c.sid(),space=c.desk().id,origin=turn(),next=mode(),settings=prefs(),prompt=p.turn.prompt,images=p.turn.options.images;
    const restore={token:data()?.token,keys:chosen()};
    if(next==="retry"){
      // Validate and queue the new version in the same transaction as undo.
      void c.act("send",{session,text:prompt,images,...settings,exclude:c.excluded(),
        edit:{turn:origin,kind:"dialog",restore:reset()?restore:undefined}},v=>{
          data.set(null);setTimeout(()=>{if(session===c.sid()&&space===c.desk().id)c.jumpTurn(v.session,v.turn)},0);
      });
      return;
    }
    void c.act("changes",{session,turn:origin,action:"restore",...restore},()=>{
      if(session!==c.sid()||space!==c.desk().id)return;
      data.set(null);note.set("已撤销所选修改，原始记录保留");
      if(next==="edit"){
        c.editing.set({session,turn:origin,text:(p.turn.options.submitted||prompt).split("\n\n[Legato 附件 · ")[0],restored:true});
        setTimeout(()=>{if(session===c.sid()&&space===c.desk().id)c.jumpTurn(session,origin)},0);
      }
    });
 }
 return <View style={{gap:8}}>
  <View style={{...row,gap:5,flexWrap:"wrap"}}>
   {p.children}
   <If when={canRetry()}><IconButton id={"retry-"+turn()} icon="rotate_ccw" size={14} label="重新生成或更换执行者" action={()=>data()?data.set(null):open("retry")}/></If>
   <If when={["done","failed","unknown","cancelled"].includes(p.turn.state)&&!!(p.turn.written||p.turn.checks)}>
    <View role="button" testID={"turn-changes-"+turn()} accessibilityLabel="查看本轮改动与命令" onPress={()=>data()?data.set(null):open(p.turn.written?"undo":"retry")} style={{...row,gap:5}}>
     <Text style={muted(12,500)}>{[p.turn.written?p.turn.written+" 个文件":"",p.turn.checks?"执行时 "+p.turn.passed+"/"+p.turn.checks+" 条命令成功":""].filter(Boolean).join(" · ")}</Text>
     <Icon name={data()?"chevron_down":"chevron_right"} size={12}/>
    </View>
   </If>
   <If when={note()}><Text style={muted(12)}>{note()}</Text></If>
  </View>
  <If when={data()}>{info=>
    <View style={{gap:10,borderRadius:14,borderColor:t().border,borderWidth:1,padding:12}}>
      <View style={{...row,gap:6,flexWrap:"wrap"}}>
       <If when={canRetry()}><Button id="mode-retry" label="重新生成" primary={mode()==="retry"} action={()=>{if(reset())chosen.set(safe());mode.set("retry")}}/></If>
       <If when={parts().length}>
        <Button id="mode-undo" label="撤销本轮" primary={mode()==="undo"} action={()=>mode.set("undo")}/>
        <If when={canRetry()}><Button label="撤销并编辑" primary={mode()==="edit"} action={()=>{chosen.set(safe());mode.set("edit")}}/></If>
       </If>
       <View style={{flex:1}}/><IconButton icon="x" label="关闭" action={()=>data.set(null)}/>
      </View>
      <If when={mode()==="retry"&&canRetry()}>
        <View style={{...row,gap:6,flexWrap:"wrap"}}>
         <Button id="retry-agent" icon={agent()} label={nameOf(agent())+" · 换执行者"} action={()=>showAgents.update(v=>!v)}/>
         <Text style={muted(12)}>{accessName[prefs().access]} · {prefs().model||"默认模型"}</Text>
        </View>
        <If when={showAgents()}><View style={{...row,gap:5,flexWrap:"wrap"}}>
          <Each of={c.agents()}>{h=><Button id={"retry-"+h()} label={nameOf(h())} primary={h()===agent()} disabled={!!c.unavailable(h())} action={()=>{agent.set(h());showAgents.set(false)}}/>}</Each>
        </View></If>
        <If when={noImages()}><Text style={text(12,500,t().orange)}>原提问含图片，请选择支持图片的执行者。</Text></If>
        <Text style={muted(12)}>从原提问创建新版本，保留原附件和此前对话。旧回答与后续消息不会带入。</Text>
        <If when={files().length}><View style={{...row,gap:5,flexWrap:"wrap"}}>
          <Button label="保留当前代码" primary={!reset()} action={()=>reset.set(false)}/>
          <Button id="retry-restore" label="先撤销本轮修改" primary={reset()} action={()=>{chosen.set(safe());reset.set(true)}}/>
        </View></If>
      </If>
      <Each of={info().checks}>{check=>
       <Text style={text(12,500,check().stale||!check().ok?t().orange:t().green)}>{check().stale?"已过期 · "+(check().ok?"曾成功 · ":"曾失败 · "):check().ok?"成功 · ":"失败 · "}{check().label}</Text>
      }</Each>
      <If when={needsUndo()&&parts().length}>
        <Text style={muted(12)}>仅撤销选中的受管文本修改。命令副作用、目录和暂存区保持不变。</Text>
        <Scroll style={{maxHeight:320}}>
         <Each of={files()}>{f=>{
           const ids=()=>f().parts.filter(h=>!h.conflict).map(h=>h.key);
           return <View style={{gap:7,paddingVertical:6}}>
            <Button label={f().path} disabled={mode()!=="undo"||!ids().length} action={()=>toggle(ids())}/>
            <If when={f().linked?.length}><Text style={muted(12)}>移动前后的文件一起撤销</Text></If>
            <If when={f().manual}><View selectable style={{gap:4}}>
             <Text style={text(12,500,t().orange)}>本轮结束后又有变化 · 保留这些内容</Text>
             <Text style={{...muted(11),fontFamily:"Menlo"}}>{f().manual}</Text>
            </View></If>
            <Each of={f().parts}>{part=>
             <View style={{gap:4}}>
              <View role="button" testID={"part-"+part().key} disabled={part().conflict||mode()!=="undo"} onPress={()=>toggle([part().key])} style={{...row,gap:6,paddingVertical:4}}>
                <Icon name={part().conflict?"circle_alert":chosen().includes(part().key)?"check":"minus"} color={part().conflict?t().orange:t().blue} size={14}/>
                <Text style={muted(12)}>{part().conflict?"改动重叠或无法确认归属 · 需手动核对":chosen().includes(part().key)?"将撤销此处":"保留此处"}</Text>
              </View>
              <If when={part().diff.startsWith("@@")||part().diff.startsWith("--- ")} else={<Text style={muted(12)}>{part().diff}</Text>}>
              <DiffView patch={part().diff.startsWith("@@")?"--- a/"+f().path+"\n+++ b/"+f().path+"\n"+part().diff:part().diff} fontFamily="Menlo" lineNumbers layout="unified" fontSize={12} lineHeight={20} softWrap style={{height:Math.min(210,Math.max(74,part().diff.split("\n").length*22)),borderRadius:8}}/>
              </If>
             </View>
            }</Each>
           </View>
         }}</Each>
        </Scroll>
        <If when={partial()&&mode()!=="undo"}><Text style={text(12,500,t().orange)}>无法完整撤销。可在独立分支中尝试，或保留当前代码。</Text></If>
      </If>
      <If when={!files().length&&mode()!=="retry"}><Text style={muted(12)}>没有剩余的可撤销修改。</Text></If>
      <View style={{...row,gap:6,flexWrap:"wrap"}}>
       <If when={info().point}><Button id="retry-branch" label="从修改前创建分支" action={branch}/></If>
       <Button label="重新核对" action={()=>open(mode())}/>
       <View style={{flex:1}}/>
       <If when={mode()!=="retry"||canRetry()}><Button id="retry-commit" primary disabled={blocked()} label={mode()==="undo"?"确认撤销 "+chosen().length+" 处":mode()==="edit"?"撤销并打开草稿":reset()?"撤销并重新生成":"发送新版本"} action={go}/></If>
      </View>
    </View>
  }</If>
 </View>
}
