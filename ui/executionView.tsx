import { radii, actionLayout } from "./design";
import { Button as ActionButton, Spinner } from "nsh-longbridge";
import {Transcript} from "./patterns";
import { View, Text, Scroll, signal, computed, Clipboard, cleanup, effect, type ViewRef } from "nsh";
import {type Client,type Turn} from "./client";
import { Hint, Icon, IconButton, row, text, muted, theme as t } from "./common";
import { tr } from "./i18n/index.ts";
import {failureTitle,feedbackTitle,operationName,operationTitle,shortTitle,outputText,resultLabel,type Operation} from "./execution";

export function StatusIcon(p:{op:Operation}){
  const state=()=>p.op.result;
  return <If when={state()==="active"} else={<Icon size={14} name={state()==="failed"?"circle_alert":state()==="retried"?"rotate_ccw":state()==="active"?"activity":state()==="unknown"?"circle_help":p.op.kind==="diff"?"file_diff":"check"}
    color={state()==="failed"?t().warning:state()==="active"?t().primary:state()==="success"?t().success:t().muted}/>}><Spinner size="sm"/></If>;
}

// One disclosure below the reply doubles as the operation summary.
export function ExecutionToggle(p:{c:Client;turn:Turn}){
  const {c}=p,id=p.turn.turn;
  const info=()=>c.feedback(id),title=()=>feedbackTitle(info()),open=()=>!!c.expanded()[id];
  const problem=()=>!!info()?.failed;
  const fallback=()=>tr("执行详情","Details");
  return <ActionButton variant="ghost" size="sm" accessibilityLabel={title()===fallback()?title():fallback()+" · "+title()} testID={"details-"+id} tooltip={<Hint label={open()?tr("收起本轮执行记录","Hide turn details"):tr("查看本轮执行记录","View turn details")}/>} onPress={()=>c.expanded.update(all=>({...all,[id]:!all[id]}))} expanded={open()}
      style={[actionLayout.row, {...row,maxWidth:"100%",gap:5,paddingHorizontal:6,minHeight:28}]}>
    <If when={info()&&title()!==fallback()}>
      <Icon name={problem()?"circle_alert":info()?.unknown?"circle_help":"check"} size={13} color={problem()?t().warning:t().muted}/>
    </If>
    <Text style={{...muted(12,500),flexShrink:1,numberOfLines:1}}>{title()}</Text>
    <Icon name={open()?"chevron_down":"chevron_right"} size={12}/>
  </ActionButton>;
}


const operationAnchors=new Map<number,ViewRef>();
const burstOf=new Map<number,number>();
const burstOpen=signal<Record<number,boolean>>({});
const markedOp=signal(0);
export function rememberBurst(id:number,burst:number){burstOf.set(id,burst)}
export function burstOpened(id:number){return !!burstOpen()[id]}
export function closeBurst(id:number){burstOpen.update(all=>{if(!all[id])return all;const next={...all};delete next[id];return next})}
export function revealOperation(id:number){
  const burst=burstOf.get(id);
  if(burst)burstOpen.update(all=>all[burst]?all:{...all,[burst]:true});
  markedOp.set(id);
  requestAnimationFrame(()=>operationAnchors.get(id)?.reveal({vertical:"center",animated:true}));
  setTimeout(()=>{if(markedOp()===id)markedOp.set(0)},1400);
}
export function OperationLine(p:{op:Operation;waiting?:boolean;onPress:()=>void;testID?:string}){
  const problem=()=>p.op.result==="failed"||p.op.result==="unknown";
  return <View ref={v=>{if(v)operationAnchors.set(p.op.id,v)}} style={{alignSelf:"flex-start",maxWidth:"100%",borderRadius:radii.inner,backgroundColor:markedOp()===p.op.id?t().fill:"transparent"}}>
    <ActionButton variant="ghost" size="sm" testID={p.testID} onPress={p.onPress}
      style={[actionLayout.row, {...row,gap:7,paddingHorizontal:4,paddingVertical:2,maxWidth:"100%"}]}>
      <StatusIcon op={p.op}/>
      <Text style={{...text(12,500,t().copy),numberOfLines:1,flexShrink:1}}>{operationTitle(p.op)}</Text>
      <Text style={text(11,480,problem()?t().warning:t().muted)}>{p.op.kind==="diff"?tr("查看 Diff","View Diff"):p.op.result==="active"&&p.waiting?tr("等待审批","Pending"):resultLabel[p.op.result]}</Text>
      <Icon name="chevron_right" size={12}/>
    </ActionButton>
  </View>;
}

function Code(p:{label:string;value:string;directory?:string}){
  const copied=signal(false),failed=signal(false);
  let timer=0;
  cleanup(()=>clearTimeout(timer));
  async function copy(){
    try{failed.set(await Clipboard.writeText(p.value)==="failed")}catch{failed.set(true)}
    copied.set(!failed());clearTimeout(timer);
    timer=setTimeout(()=>{copied.set(false);failed.set(false)},1500);
  }
  return <View style={{gap:3}}>
    <View style={{...row,gap:6}}>
      <Text style={{...muted(11,520),flex:1,numberOfLines:1}}>{p.label}{p.directory&&p.directory!=="."?" · "+p.directory:""}</Text>
      <If when={failed()}><Text style={text(11,480,t().warning)}>复制失败</Text></If>
      <IconButton icon={copied()?"check":"copy"} confirmed={copied()} size={13} label={copied()?"已复制":"复制"+p.label} action={()=>void copy()}/>
    </View>
    <Transcript value={p.value}/>
  </View>;
}

export function ExecutionRecord(p:{label:string;body?:string;tail?:string;command?:boolean;path?:string}){
  // Keep the managed command's display prefix and working directory out of the clipboard.
  const parts=computed(()=>{
    if(!p.command||!p.label.startsWith("运行 "))return {value:p.label};
    const raw=p.label.slice(3),dir=p.path==null?raw.split(" · ").at(1):p.path||".";
    const suffix=" · "+dir;
    return dir&&raw.endsWith(suffix)?{value:raw.slice(0,-suffix.length),directory:dir}:{value:raw};
  });
  const output=computed(()=>outputText(p.label,p.body||"")||p.tail||"");
  return <View style={{gap:6}}>
    <Code label={p.command?"命令":"操作"} value={parts().value} directory={parts().directory}/>
    <If when={output()}><Code label={p.body?"输出":"实时输出"} value={output()}/></If>
  </View>;
}

export function ExecutionLog(p:{c:Client}){
  const {c}=p;
  const records=computed(()=>c.events().slice().reverse());
  // A pending call is replaced by a separate result event when it finishes.
  const focus=computed(()=>{
    const id=c.focusEvent();
    if(!id||records().some(e=>e.id===id))return id;
    const old=c.current()?.activity.find(e=>e.id===id);
    if(old?.kind!=="action"||!old.data.key)return id;
    return records().find(e=>e.turn===old.turn&&e.data.key===old.data.key)?.id??id;
  });
  const headers=new Map<number,ViewRef>();
  effect(()=>{
    const id=focus();
    if(!id)return;
    const frame=requestAnimationFrame(()=>headers.get(id)?.reveal({vertical:"nearest",animated:false}));
    return ()=>cancelAnimationFrame(frame);
  });
  return <Scroll style={{flex:1}} contentStyle={{padding:12,gap:8}}>
    <Each of={records()} key={e=>e.id}>{e=>{
      const id=e().id,open=()=>focus()===id;
      cleanup(()=>headers.delete(id));
      return <View style={{backgroundColor:t().fill,borderRadius:radii.sheet,padding:10,gap:6}}>
        <ActionButton variant="ghost" size="sm" ref={v=>headers.set(id,v)} testID={"log-"+e().id} onPress={()=>c.focusEvent.set(open()?0:e().id)} expanded={open()}
      style={[actionLayout.row, {...row,gap:7,padding:4}]}>
          <StatusIcon op={e()}/>
          <Text style={{...text(12,500),numberOfLines:1,flex:1}}>{operationTitle(e())}</Text>
          <Text style={muted(11)}>{resultLabel[e().result]} · #{e().turn}</Text>
          <Icon name={open()?"chevron_down":"chevron_right"} size={13}/>
        </ActionButton>
        <If when={open()}>
          <ExecutionRecord label={e().data.label} path={e().data.path} body={e().data.body} tail={e().data.tail} command={operationName(e().data.label,e().data.via)==="运行命令"}/>
        </If>
      </View>
    }}</Each>
  </Scroll>;
}

// Parallel jobs and graph nodes carry their evidence locally, outside c.events().
export function Evidence(p:{id?:string;label:string;body?:string;ok?:boolean;retried?:boolean;status?:string;summary?:string}){
  const open=signal(false);
  const command=()=>operationName(p.label)==="运行命令";
  const title=()=>p.summary||shortTitle(p.label);
  return <View style={{gap:5,flexShrink:1,minWidth:0}}>
    <ActionButton variant="ghost" size="sm" testID={p.id} onPress={()=>open.update(x=>!x)} expanded={open()}
      style={[actionLayout.row, {...row,gap:6,minHeight:26,paddingHorizontal:4}]}>
      <Icon name={p.retried?"rotate_ccw":p.ok===false?"circle_alert":p.ok?"check":"activity"} color={!p.retried&&p.ok===false?t().warning:t().muted} size={13}/>
      <Text style={{...muted(12,500),flexShrink:1,numberOfLines:1}}>{title()}</Text>
      <If when={p.status}><Text style={muted(11)}>{p.retried?resultLabel.retried:p.status}</Text></If>
      <Icon name={open()?"chevron_down":"chevron_right"} size={12}/>
    </ActionButton>
    <If when={open()}><ExecutionRecord label={p.label} body={p.body} command={command()}/></If>
  </View>;
}

export function FailureDetail(p:{error:string}){
  const visible=signal(false);
  return <View style={{gap:6,minWidth:0,maxWidth:"100%"}}>
    <ActionButton variant="ghost" size="sm" onPress={()=>visible.update(v=>!v)} expanded={visible()}
      style={[actionLayout.row, {...row,gap:6,padding:4,maxWidth:"100%",minWidth:0,overflow:"hidden"}]}>
      <Icon name="circle_alert" color={t().warning} size={13}/>
      <Text style={{...muted(12),numberOfLines:1,flex:1,minWidth:0}}>{failureTitle(p.error)}</Text>
      <Icon name={visible()?"chevron_down":"chevron_right"} size={12}/>
    </ActionButton>
    <If when={visible()}><Code label="错误详情" value={p.error}/></If>
  </View>;
}
