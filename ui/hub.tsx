import { FormEntry, QuietButton as Chip } from "./formControls";
import {PageHeading} from "./surfaces";
import {AgentChecks,AgentRow,Quiet} from "./agentChecks";
import { View, Text, signal, computed } from "nsh";

import {type Client} from "./client";
import {tr} from "./i18n/index.ts";
import {v2ProbeAgents} from "./v2Bridge";
import { Button, row, muted, theme as t } from "./common";

type Props={c:Client};
const wrap={...row,gap:7,flexWrap:"wrap"} as const;
const line=()=>({gap:8,paddingVertical:13,borderBottomWidth:1,borderColor:t().line});

function Help(p:{value:string}){return <Text style={{...muted(12),lineHeight:18}}>{p.value}</Text>}

function Agents(p:Props){
 const selected=signal("");
 const agent=computed(()=>p.c.data().hub.find(a=>a.id===selected()));
 return <If when={agent()} else={<AgentList c={p.c} open={id=>selected.set(id)}/>}>
   {a=><AgentChecks c={p.c} agent={a()} back={()=>selected.set("")}/>}
 </If>;
}

function AgentList(p:Props&{open:(id:string)=>void}){
 const {c}=p,inspect=signal(false),title=signal(""),path=signal(""),args=signal(""),width=signal(640);
 function add(){
  void c.act("hub",{action:"add",title:title(),path:path().trim(),args:args().split("\n").filter(Boolean)},()=>{
    inspect.set(false);title.set("");path.set("");args.set("");
  });
 }
 return <View style={{gap:5}} onLayout={e=>width.set(e.bounds.size.width)}>
   <View style={{...row,gap:8,marginBottom:10,flexWrap:"wrap"}}>
    <View style={{flex:1,minWidth:115}}><PageHeading title={tr("本机执行者","Local Agents")}/></View>
    <Quiet id="refresh-agents" label={tr("重新检测","Re-probe")} icon="rotate_ccw" action={()=>void v2ProbeAgents().then(()=>c.refresh(true))}/>
    <Quiet id="add-acp" label={tr("添加 ACP","Add ACP")} icon="plus" action={()=>inspect.set(!inspect())}/>
   </View>
   <If when={inspect()}>
    <View style={{...line(),gap:10}}>
     <FormEntry id="acp-title" value={title()} change={v=>title.set(v)} placeholder={tr("执行者名称","Agent name")}/>
     <FormEntry id="acp-path" value={path()} change={v=>path.set(v)} placeholder={tr("可执行程序的绝对路径","Absolute path to executable")}/>
     <FormEntry id="acp-args" height={78} value={args()} change={v=>args.set(v)} placeholder={tr("启动参数，每行一个。无需参数时留空","Launch arguments, one per line (optional)")}/>
     <Help value={tr("仅添加可信任的程序。连接时会在本机启动它，可使用本机登录和网络。参数保存在本地，请勿在此填写密钥。","Only add trusted binaries. Arguments are stored locally; do not put secrets here.")}/>
     <View style={wrap}><Button id="confirm-acp" primary label={tr("添加入口","Add Entry")} disabled={!title().trim()||!path().trim()||c.pending()} action={add}/><Chip label={tr("取消","Cancel")} action={()=>inspect.set(false)}/></View>
    </View>
   </If>
   <View style={{height:1,backgroundColor:t().line,marginBottom:2}}/>
   <Each of={c.data().hub} key={a=>a.id}>{a=>
    <AgentRow agent={a()} width={width()} open={()=>p.open(a().id)}/>
   }</Each>
 </View>;
}

export function HubSection(p:Props&{tab?:string}){
 return <Agents c={p.c}/>;
}
