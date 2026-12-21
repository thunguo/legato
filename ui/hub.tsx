import {InsetGroup, PageHeading} from "./surfaces";
import {AgentChecks,AgentRow,Quiet} from "./agentChecks";
import { View, signal, computed } from "nsh";

import {type Client} from "./client";
import {tr} from "./i18n/index.ts";
import {v2ProbeAgents} from "./v2Bridge";
import { row, theme as t } from "./common";

type Props={c:Client};

function Agents(p:Props){
 const selected=signal("");
 const agent=computed(()=>p.c.data().hub.find(a=>a.id===selected()));
 return <If when={agent()} else={<AgentList c={p.c} open={id=>selected.set(id)}/>}>
   {a=><AgentChecks c={p.c} agent={a()} back={()=>selected.set("")}/>}
 </If>;
}

function AgentList(p:Props&{open:(id:string)=>void}){
 const {c}=p,width=signal(640);
 const readyCount=computed(()=>c.data().hub.filter(a=>a.state==="ready").length);
 return <View style={{gap:16}} onLayout={e=>width.set(e.bounds.size.width)}>
   <View style={{...row,gap:8,flexWrap:"wrap",alignItems:"flex-start"}}>
    <View style={{flex:1,minWidth:160}}>
     <PageHeading
      title={tr("本机执行者","Ensemble Roster")}
      subtitle={tr(`${readyCount()}/${c.data().hub.length} 个执行者已就绪 · 进程级注入，绝不修改本机 CLI 全局配置`,`${readyCount()}/${c.data().hub.length} ready · Per-process injection with zero global CLI mutation`)}
     />
    </View>
    <Quiet id="refresh-agents" label={tr("重新检测","Re-probe")} icon="rotate_ccw" action={()=>void v2ProbeAgents().then(()=>c.refresh(true))}/>
   </View>
   <InsetGroup>
    <Each of={c.data().hub} key={a=>a.id}>{(a,idx)=>
     <View style={{borderTopWidth:idx()>0?1:0,borderColor:t().line}}>
      <AgentRow agent={a()} width={width()} open={()=>p.open(a().id)}/>
     </View>
    }</Each>
   </InsetGroup>
 </View>;
}

export function HubSection(p:Props&{tab?:string}){
 return <Agents c={p.c}/>;
}
