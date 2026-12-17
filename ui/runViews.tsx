import {radii} from "./design";
import { Spinner, Badge, Button as ActionButton } from "nsh-longbridge";
import { actionLayout } from "./design";

import { View, Text, signal, computed, effect } from "nsh";
import { Icon, text, muted, row, theme as t, design } from "./common";
import {Segments} from "./controls";
import {reveal} from "./surfaces";
import type {Ticket} from "./coordination";

const kinds:Record<string,string>={main:"主任务",node:"工作流",check:"项目检查",review:"独立审查",repair:"修复",clarify:"澄清",continue:"继续执行",consult:"咨询"};
const labels:Record<string,string>={running:"执行中",waiting:"待确认",queued:"排队中",blocked:"已暂停",done:"已返回",cancelled:"已取消",failed:"失败",interrupted:"中断",unknown:"未确认"};
const state=(s:string)=>Object.hasOwn(labels,s)?labels[s]:"未确认";
const ink=(s:string)=>s==="failed"?t().danger:s==="done"?t().success:s==="running"?t().primary:["waiting","blocked","unknown","interrupted"].includes(s)?t().warning:t().muted;
const role=(v:Ticket)=>(kinds[v.kind]||"步骤")+(v.node?" · "+v.node:"");
const actor=(v:Ticket)=>v.kind==="check"?"本机":v.harness==="codex"?"Codex":v.harness==="claude"?"Claude Code":v.harness;
const clock=(n:number|null)=>n==null?"—":new Date(n*1000).toLocaleTimeString();
const seconds=(n:number)=>n<1?"<1 秒":n<60?n+" 秒":Math.floor(n/60)+" 分 "+n%60+" 秒";
const active=(v:Ticket)=>v.start!=null&&v.end==null&&["running","waiting"].includes(v.state);
const end=(v:Ticket,now:number)=>v.end??(active(v)?now:null);
export function timing(s:Ticket[],now:number){
  const starts=s.flatMap(v=>v.start==null?[]:[v.start]);
  const base=starts.length?Math.min(...starts):0;
  const duration=Math.max(1,...s.map(v=>Math.max(v.start??base,end(v,now)??base)-base));
  return {base,duration,span:(v:Ticket)=>{
    const last=end(v,now);
    if(v.start==null||last==null||last<v.start)return null;
    return {left:100*(v.start-base)/duration,width:100*(last-v.start)/duration,seconds:last-v.start};
  }};
}

export function PhaseMark(p:{state:string}){
 return <Badge variant={p.state==="failed"?"destructive":p.state==="waiting"?"warning":p.state==="done"?"success":"secondary"}>
   <If when={p.state==="running"}><Spinner size="xs"/></If>
   <Text>{state(p.state)}</Text>
 </Badge>;
}

// Pure observer. The clock can extend an active bar but never completes a step.
export function RunViews(p:{steps:Ticket[];lead:string;log:{time:number;text:string}[];initial?:number;now?:number}){
 const views=["执行轨迹","委派树","时间线","原始事件"];
 const tab=signal(p.initial??2),selected=signal(0),fold=signal(false),tick=signal(Math.floor(Date.now()/1000));
 const appeared=reveal(design.motion.reveal,2);
 const live=computed(()=>p.now==null&&p.steps.some(active));
 effect(()=>{
   if(!live())return;
   const update=()=>tick.set(Math.floor(Date.now()/1000));
   const id=setInterval(update,1000);return ()=>clearInterval(id);
 });
 const scale=computed(()=>timing(p.steps,p.now??tick()));
 const rows=computed(()=>tab()===1&&fold()?[]:p.steps);
 const byTime=()=>tab()===2;
 const title=(v:Ticket)=>tab()===1?actor(v)+" · "+role(v):role(v)+" · "+actor(v);
 return <View testID="run-views" style={{...appeared(),gap:8,minWidth:0}}>
   <Segments tabs compact id="run-view" label="运行视图" options={views} selected={tab()}
     change={i=>{tab.set(i);selected.set(0)}}/>
   <If when={tab()===3} else={<View style={{gap:3}}>
     <If when={tab()===1}>
       <ActionButton variant="ghost" size="sm" testID="branch-lead" onPress={()=>fold.update(v=>!v)} expanded={!fold()}
      style={[actionLayout.row, {...row,gap:7,padding:6}]}>
        <Icon name={fold()?"chevron_right":"chevron_down"} size={12}/><Icon name={p.lead} size={16}/>
        <Text style={{...text(13,570),flex:1}}>{p.lead==="claude"?"Claude Code":p.lead==="codex"?"Codex":p.lead} · 主持</Text>
        <Text style={muted(11)}>{p.steps.length} 个步骤</Text>
       </ActionButton>
     </If>
     <If when={byTime()&&p.steps.some(v=>v.start!=null)}>
      <View style={{...row,paddingHorizontal:6}}>
        <Text style={{...muted(11),flex:1}}>{clock(scale().base)} 开始</Text>
        <Text style={muted(11)}>+ {seconds(scale().duration)}</Text>
      </View>
     </If>
     <If when={!p.steps.length}><Text style={muted()}>尚无执行记录</Text></If>
     <Each of={rows()} key={v=>v.turn}>{(step,i)=>{
       const open=()=>selected()===step().turn,span=()=>scale().span(step());
       const toggle=()=>selected.set(open()?0:step().turn);
       return <View style={{...row,minWidth:0}}>
        <View style={{width:tab()===1?30:14,alignSelf:"stretch",alignItems:"center"}}>
          <View style={{width:1,position:"absolute",top:i()===0&&tab()!==1?16:0,bottom:i()===rows().length-1?undefined:0,height:i()===rows().length-1?16:undefined,backgroundColor:t().border}}/>
          <If when={tab()===1} else={<View style={{width:7,height:7,borderRadius:radii.round,marginTop:13,backgroundColor:ink(step().state)}}/>}>
           <View style={{width:12,height:1,marginTop:16,marginLeft:12,backgroundColor:t().border}}/>
          </If>
        </View>
        <ActionButton variant="ghost" size="sm" testID={"ticket-"+step().turn} accessibilityLabel={title(step())+" · "+state(step().state)} onPress={toggle} expanded={open()}
      style={[actionLayout.stack, {flex:1,minWidth:0,gap:6,padding:7,backgroundColor:open()?t().faint:"transparent"}]}>
          <View style={{...row,gap:7}}>
            <Icon name={step().kind==="check"?"terminal":step().harness} size={15}/>
            <Text style={{...text(12,520),flex:1,numberOfLines:1}}>{title(step())}</Text>
            <PhaseMark state={step().state}/>
            <Icon name={open()?"chevron_down":"chevron_right"} size={11}/>
          </View>
          <If when={byTime()}>
           <If when={span()} else={<Text style={muted(11)}>{step().start==null?"尚未开始":"没有完整计时"}</Text>}>{bar=>
            <View style={{...row,gap:9}}>
             <View style={{flex:1,height:6,borderRadius:radii.round,overflow:"hidden",backgroundColor:t().border}}>
              <View style={{height:6,borderRadius:radii.round,position:"absolute",left:(Math.min(99,bar().left)+"%") as `${number}%`,width:(Math.max(1,bar().width)+"%") as `${number}%`,backgroundColor:ink(step().state)}}/>
             </View>
             <Text style={muted(11)}>{seconds(bar().seconds)}</Text>
            </View>
           }</If>
          </If>
          <If when={open()}>
            <Text style={text(12,520)}>{title(step())} · #{step().turn}</Text>
            <Text style={muted(11)}>入队 {clock(step().created)}　开始 {clock(step().start)}　结束 {clock(step().end)}</Text>
          </If>
        </ActionButton>
       </View>;
     }}</Each>
   </View>}>
    <If when={!p.log.length}><Text style={muted()}>暂无事件</Text></If>
    <Each of={p.log} key="index">{e=><View style={{...row,gap:9,alignItems:"flex-start",padding:4}}>
      <Text style={muted(11)}>{clock(e().time)}</Text><Text style={{...text(12,450,t().copy),flex:1,lineHeight:18}}>{e().text}</Text>
    </View>}</Each>
   </If>
 </View>;
}
