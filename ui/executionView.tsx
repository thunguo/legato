import {View,Text,Scroll,signal,computed,Clipboard,cleanup,effect,type ViewRef} from "nsh";
import {type Client,type Turn} from "./client";
import {Icon,IconButton,row,ring,motion,text,muted,theme as t} from "./common";
import {failureTitle,feedbackTitle,operationName,operationTitle,shortTitle,outputText,resultLabel,type Operation} from "./execution";

export function StatusIcon(p:{op:Operation}){
  const state=()=>p.op.result;
  return <Icon size={14} name={state()==="failed"?"circle_alert":state()==="retried"?"rotate_ccw":state()==="active"?"activity":state()==="unknown"?"circle_help":p.op.kind==="diff"?"file_diff":"check"}
    color={state()==="failed"?t().orange:state()==="active"?t().blue:state()==="success"?t().green:t().muted}/>;
}

// One disclosure below the reply doubles as the operation summary.
export function ExecutionToggle(p:{c:Client;turn:Turn}){
  const {c}=p,id=p.turn.turn;
  const info=()=>c.feedback(id),title=()=>feedbackTitle(info()),open=()=>!!c.expanded()[id];
  const problem=()=>!!info()?.failed;
  return <View focusVisibleStyle={ring(true)} role="button" accessibilityLabel={title()==="执行详情"?title():"执行详情 · "+title()} accessibilityState={{expanded:open()}}
    testID={"details-"+id} onPress={()=>c.expanded.update(all=>({...all,[id]:!all[id]}))}
    style={{...row,maxWidth:"100%",gap:5,paddingHorizontal:6,minHeight:28,borderRadius:8,...motion(95)}} hoverStyle={{backgroundColor:t().hover}}>
    <If when={info()&&title()!=="执行详情"}>
      <Icon name={problem()?"circle_alert":info()?.unknown?"circle_help":"check"} size={13} color={problem()?t().orange:t().muted}/>
    </If>
    <Text style={{...muted(12,500),flexShrink:1,numberOfLines:1}}>{title()}</Text>
    <Icon name={open()?"chevron_down":"chevron_right"} size={12}/>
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
      <If when={failed()}><Text style={text(11,480,t().orange)}>复制失败</Text></If>
      <IconButton icon={copied()?"check":"copy"} confirmed={copied()} size={13} label={copied()?"已复制":"复制"+p.label} action={()=>void copy()}/>
    </View>
    <Scroll style={{maxHeight:242,borderRadius:8,backgroundColor:t().paper}} contentStyle={{padding:10}}>
      <View selectable><Text style={{...text(12,400,t().copy),fontFamily:"Menlo",lineHeight:19}}>{p.value}</Text></View>
    </Scroll>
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
      return <View style={{backgroundColor:t().fill,borderRadius:10,padding:10,gap:6}}>
        <View ref={v=>headers.set(id,v)} focusVisibleStyle={ring(true)} role="button" testID={"log-"+e().id} accessibilityState={{expanded:open()}}
          onPress={()=>c.focusEvent.set(open()?0:e().id)} style={{...row,gap:7,padding:4,borderRadius:7,...motion(90)}} hoverStyle={{backgroundColor:t().hover}}>
          <StatusIcon op={e()}/>
          <Text style={{...text(12,500),numberOfLines:1,flex:1}}>{operationTitle(e())}</Text>
          <Text style={muted(11)}>{resultLabel[e().result]} · #{e().turn}</Text>
          <Icon name={open()?"chevron_down":"chevron_right"} size={13}/>
        </View>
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
    <View role="button" testID={p.id} focusVisibleStyle={ring(true)} accessibilityState={{expanded:open()}} onPress={()=>open.update(x=>!x)}
      style={{...row,gap:6,minHeight:26,paddingHorizontal:4,borderRadius:7,...motion(90)}} hoverStyle={{backgroundColor:t().hover}}>
      <Icon name={p.retried?"rotate_ccw":p.ok===false?"circle_alert":p.ok?"check":"activity"} color={!p.retried&&p.ok===false?t().orange:t().muted} size={13}/>
      <Text style={{...muted(12,500),flexShrink:1,numberOfLines:1}}>{title()}</Text>
      <If when={p.status}><Text style={muted(11)}>{p.retried?resultLabel.retried:p.status}</Text></If>
      <Icon name={open()?"chevron_down":"chevron_right"} size={12}/>
    </View>
    <If when={open()}><ExecutionRecord label={p.label} body={p.body} command={command()}/></If>
  </View>;
}

export function FailureDetail(p:{error:string}){
  const visible=signal(false);
  return <View style={{gap:6}}>
    <View role="button" focusVisibleStyle={ring(true)} accessibilityState={{expanded:visible()}} onPress={()=>visible.update(v=>!v)}
      style={{...row,gap:6,padding:4,borderRadius:7,...motion(90)}} hoverStyle={{backgroundColor:t().hover}}>
      <Icon name="circle_alert" color={t().orange} size={13}/>
      <Text style={{...muted(12),numberOfLines:1,flexShrink:1}}>{failureTitle(p.error)}</Text>
      <Icon name={visible()?"chevron_down":"chevron_right"} size={12}/>
    </View>
    <If when={visible()}><Code label="错误详情" value={p.error}/></If>
  </View>;
}
