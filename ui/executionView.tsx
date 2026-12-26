import { radii, actionLayout } from "./design";
import { Button as ActionButton } from "nsh-longbridge";
import {Transcript} from "./patterns";
import { View, Text, Scroll, signal, computed, Clipboard, cleanup, effect, type ViewRef } from "nsh";
import {type Client,type Turn} from "./client";
import { Hint, Icon, IconButton, mono, row, tabular, text, muted, theme as t } from "./common";
import { PulseDots } from "./parallelFloatSwitch";
import { tr } from "./i18n/index.ts";
import {classifyOperation,failureTitle,feedbackTitle,operationName,operationTitle,shortTitle,splitOutputErrorLines,outputText,resultLabel,type Operation} from "./execution";

export function StatusIcon(p:{op:Operation}){
  const state=()=>p.op.result;
  const info=()=>classifyOperation(p.op);
  const iconName=()=>{
    if(state()==="failed")return "circle_alert";
    if(state()==="retried")return "rotate_ccw";
    if(state()==="unknown")return "circle_help";
    if(info().kind==="mcp")return "plug";
    if(info().kind==="skill")return "sparkles";
    if(info().kind==="git")return "octicon_git_branch";
    if(info().kind==="edited"||p.op.kind==="diff")return "file_diff";
    if(info().kind==="analyzed")return "files";
    if(info().kind==="ran")return "terminal";
    return "check";
  };
  const iconColor=()=>{
    if(state()==="failed")return t().danger;
    if(info().kind==="mcp")return t().mcp;
    if(info().kind==="skill")return t().skill;
    if(info().kind==="git")return t().gitOpen;
    return t().muted;
  };
  return <If when={state()==="active"} else={<Icon size={13} name={iconName()} color={iconColor()}/>}><PulseDots color={t().muted} size={2.6}/></If>;
}

// One disclosure below the reply doubles as the operation summary (chevron cleanly on the right).
export function ExecutionToggle(p:{c:Client;turn:Turn}){
  const {c}=p,id=p.turn.turn;
  const info=()=>c.feedback(id),title=()=>feedbackTitle(info()),open=()=>!!c.expanded()[id];
  const problem=()=>!!info()?.failed;
  const fallback=()=>tr("执行详情","Details");
  return <ActionButton variant="ghost" size="sm" expandable accessibilityLabel={title()===fallback()?title():fallback()+" · "+title()} testID={"details-"+id} tooltip={<Hint label={open()?tr("收起本轮执行记录","Hide turn details"):tr("查看本轮执行记录","View turn details")}/>} onPress={()=>c.expanded.update(all=>({...all,[id]:!all[id]}))} expanded={open()}
      style={[actionLayout.row, {...row,maxWidth:"100%",gap:5,paddingHorizontal:6,minHeight:24,backgroundColor:"transparent",scale:1}]}
      hoverStyle={{backgroundColor:"transparent",scale:1}}
      activeStyle={{backgroundColor:"transparent",scale:1}}
      focusStyle={{outlineWidth:0}}
      focusVisibleStyle={{outlineWidth:0}}>
    <If when={problem()}>
      <View style={{width:5.5,height:5.5,borderRadius:radii.round,backgroundColor:t().danger}}/>
    </If>
    <Text style={{...muted(12,480),flexShrink:1,numberOfLines:1}}>{title()}</Text>
    <Icon name={open()?"chevron_down":"chevron_right"} size={11.5} color={t().muted}/>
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
export function OperationLine(p:{op:Operation;waiting?:boolean;onPress:()=>void;testID?:string;inline?:boolean}){
  const info=computed(()=>classifyOperation(p.op));
  const open=signal(false);
  const copied=signal(false);
  let copyTimer=0;
  cleanup(()=>clearTimeout(copyTimer));
  const failed=()=>p.op.result==="failed";
  const unknown=()=>p.op.result==="unknown";
  const retried=()=>p.op.result==="retried";
  const rawOutput=computed(()=>outputText(p.op.data.label,p.op.data.body||"")||p.op.data.tail||"");
  const verbColor=()=>failed()?t().danger:info().kind==="mcp"?t().mcp:info().kind==="skill"?t().skill:t().muted;
  const outputLines=computed(()=>splitOutputErrorLines(rawOutput()));
  async function copyOut(){
    const val=rawOutput()||p.op.data.label;
    try{
      if(await Clipboard.writeText(val)!=="failed"){
        copied.set(true);
        clearTimeout(copyTimer);
        copyTimer=setTimeout(()=>copied.set(false),1400);
      }
    }catch{}
  }
  function handlePress(){
    if(p.inline&&rawOutput()&&p.op.kind!=="diff"){
      open.update(v=>!v);
      return;
    }
    p.onPress();
  }
  return <View ref={v=>{if(v)operationAnchors.set(p.op.id,v)}} style={{width:"100%",borderRadius:radii.field,backgroundColor:markedOp()===p.op.id?t().hover:"transparent"}}>
    <ActionButton variant="ghost" size="sm" expandable={!!(p.inline&&rawOutput()&&p.op.kind!=="diff")} testID={p.testID} onPress={handlePress} expanded={p.inline&&rawOutput()&&p.op.kind!=="diff"?open():undefined}
      style={[actionLayout.row, {...row,gap:8,paddingHorizontal:8,minHeight:27,width:"100%",backgroundColor:"transparent",scale:1,transitionProperty:"backgroundColor",transitionDuration:75}]}
      hoverStyle={{backgroundColor:t().hover,scale:1}}
      activeStyle={{backgroundColor:t().hover,scale:1}}
      focusStyle={{outlineWidth:0}}
      focusVisibleStyle={{outlineWidth:0}}>
      <View style={{width:15,alignItems:"center",justifyContent:"center",flexShrink:0}}>
        <StatusIcon op={p.op}/>
      </View>
      <Text style={text(12,failed()?540:480,verbColor())}>{info().verb}</Text>
      <Text style={{...mono(11.5,400,open()?t().ink:t().copy),numberOfLines:1,flex:1}}>{info().target}</Text>
      <If when={info().add>0||info().del>0}>
        <View style={{...row,gap:4,flexShrink:0}}>
          <Text style={{...mono(11,560,t().success),...tabular}}>+{info().add}</Text>
          <Text style={{...mono(11,560,t().danger),...tabular}}>−{info().del}</Text>
        </View>
      </If>
      <If when={failed()&&info().exitCode!==null}>
        <Text style={{...mono(11,580,t().danger),...tabular}}>Exited {info().exitCode}</Text>
      </If>
      <If when={retried()}>
        <Text style={muted(11,480)}>{resultLabel.retried}</Text>
      </If>
      <If when={unknown()}>
        <Text style={text(11,480,t().warning)}>{resultLabel.unknown}</Text>
      </If>
      <If when={p.op.result==="active"&&p.waiting}>
        <Text style={text(11,480,t().warning)}>{tr("等待审批","Pending")}</Text>
      </If>
      <If when={info().sandboxed&&!failed()&&!retried()&&p.op.result==="success"}>
        <Icon name="shield_check" size={11.5} color={t().muted}/>
      </If>
      <If when={p.op.kind==="diff"}>
        <Text style={muted(11,480)}>{tr("查看 Diff","Diff")}</Text>
      </If>
    </ActionButton>
    <If when={p.inline&&open()&&rawOutput()}>
      <View style={{marginLeft:15,marginRight:8,marginTop:2,marginBottom:8,paddingLeft:14,paddingVertical:1,borderLeftWidth:1.5,borderColor:t().border,gap:4}}>
        <If when={info().kind==="ran"&&p.op.data.label!==info().target}>
          <View selectable>
            <Text style={mono(11,400,t().muted)}>{p.op.data.label.replace(/^运行\s+/,"")}</Text>
          </View>
        </If>
        <Scroll style={{maxHeight:152}}>
          <View selectable style={{gap:1}}>
            <Each of={outputLines()} key={(_,i)=>i}>{(line)=>
              <Text style={{...mono(11.4,line().isError?520:400,line().isError?t().danger:t().muted),lineHeight:18}}>
                {line().text||" "}
              </Text>
            }</Each>
          </View>
        </Scroll>
        <View style={{...row,gap:6,justifyContent:"flex-end"}}>
          <ActionButton variant="ghost" size="xs" onPress={()=>void copyOut()} style={[actionLayout.row,{...row,gap:4,paddingHorizontal:5}]}>
            <Icon name={copied()?"check":"copy"} size={11} color={copied()?t().success:t().muted}/>
            <Text style={muted(11)}>{copied()?tr("已复制","Copied"):tr("复制","Copy")}</Text>
          </ActionButton>
          <ActionButton variant="ghost" size="xs" onPress={p.onPress} style={[actionLayout.row,{paddingHorizontal:5}]}>
            <Text style={muted(11)}>{tr("完整日志","Full Log")}</Text>
          </ActionButton>
        </View>
      </View>
    </If>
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
