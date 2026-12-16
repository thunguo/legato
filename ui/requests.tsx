import {Recovery} from "./continuity";
import {requestKey,flowKey} from "./workbench";
import {ReviewCard} from "./review";
import { View, Text, Scroll, effect,computed,windowSize } from "nsh";
import { Request, pendingLabel } from "./interaction";
import { PendingMemory } from "./memory";
import { Human } from "./workflow";
import { RoundView } from './team';
import { type Client, jobDestination, jobName, folderName,nameOf, states, letter } from "./client";
import { Button, Empty, Icon, IconButton, card, column, row, theme as t, muted, text } from "./common";

type Props={c:Client};

export function Inbox(p:Props){
  const {c}=p;
  const items=computed(()=>{
    const list=new Map<string,{key:string;title:string;source:string;count:number;waiting:boolean}>();
    function append(key:string,title:string,source:string,waiting=false){
      const old=list.get(key);
      list.set(key,{key,title:old?.title||title,source:old?.source||source,count:(old?.count||0)+1,waiting:waiting&&(old?.waiting??true)});
    }
    for(const r of c.data().rescues||[])append("rescue-"+r.turn,r.title,"待接管 · "+nameOf(r.harness)+" → "+nameOf(r.target));
    for(const q of c.data().inbox)append(requestKey(q),
      q.outcome==="check"?q.prompt:q.fields[0]?.question||q.title,
      jobName(q)+(q.task?" · #"+q.task:"")+" · "+q.title,c.asking(q.id));
    for(const q of c.data().work.inbox)append(flowKey(q),q.step.title,q.title,!!q.step.consult);
    for(const m of c.data().pendingMemory)append("memory-"+m.id,m.body,"确认个人记忆");
    for(const r of c.decisions())append("review-"+r.id,r.reason||"审查结果","持续审查 · "+folderName(r.root));
    for(const g of c.data().decisions)append("team-"+g.anchor,g.title,g.mode==="talk"?"讨论已暂停 · "+g.members.length+" 位参与者":"选择候选 · "+g.members.length+" 份结果");
    for(const place of c.elsewhere())append("space-"+place.id,place.name,"其他工作空间 · "+place.waiting+" 项待处理");
    return [...list.values()].sort((a,b)=>Number(a.waiting)-Number(b.waiting));
  });
  const active=computed(()=>items().find(i=>i.key===c.inboxKey())?.key||items()[0]?.key);
  effect(()=>{const next=active()||"";if(c.inboxKey()!==next)c.inboxKey.set(next)});
  const wide=()=>windowSize().width-(c.visibleSide()?244:0)>=786;
  return <View style={{flex:1,minHeight:0}}>
    <If when={c.inboxResult()}><View style={{...row,paddingHorizontal:22,gap:9,marginBottom:6}}>
      <Icon name="check" color={t().green}/><Text style={{...muted(13),flex:1,numberOfLines:1}}>{c.inboxResult()}</Text>
      <IconButton label="关闭处理结果" icon="x" action={()=>c.inboxResult.set("")}/>
    </View></If>
    <If when={items().length} else={<Empty title="没有待处理的请求" icon="inbox" detail="需要你回答的问题和审批会出现在这里。"/>}>
    <View style={{flex:1,flexDirection:wide()?"row":"column"}}>
      <Scroll style={{width:wide()?254:"100%",maxHeight:wide()?"100%":123,borderRightWidth:wide()?1:0,borderBottomWidth:wide()?0:1,borderColor:t().line}} contentStyle={{paddingHorizontal:12,paddingVertical:10,gap:4}}>
        <Each of={items()} key={i=>i.key}>{i=>
          <View role="button" testID={"request-"+i().key} accessibilityState={{selected:active()===i().key}} onPress={()=>{c.inboxKey.set(i().key);c.inboxResult.set("")}}
            style={{padding:12,gap:6,borderRadius:10,backgroundColor:active()===i().key?t().faint:"transparent"}} hoverStyle={{backgroundColor:active()===i().key?t().faint:t().hover}}>
            <Text style={{...text(14,530),numberOfLines:wide()?2:1,lineHeight:20}}>{i().count>1?i().count+" 项相关请求":i().title}</Text>
            <Text style={{...muted(12),numberOfLines:1}}>{i().waiting?"等待回复 · ":""}{i().source}</Text>
          </View>
        }</Each>
      </Scroll>
      <Each of={[active()]} key={key=>key}>{key=>
      <Scroll style={{flex:1,minWidth:0}} contentStyle={{padding:wide()?24:14,paddingTop:12}}>
      <View style={{...column,gap:14}}>
        <Each of={c.elsewhere().filter(i=>key()==="space-"+i.id)} key={p=>p.id}>{p=>
         <View style={{gap:10}}><View style={{...row,gap:8}}><Icon name="layers"/><Text style={{...text(14,550),flex:1}}>{p().name} · {p().waiting} 项待处理</Text><Button label="进入空间" action={()=>void c.switchSpace(p().id,"inbox")}/></View>
          <Each of={p().questions||[]} key={q=>q.id}>{q=><Request c={c} q={q()} space={p().id}/>}</Each>
         </View>
        }</Each>
        <If when={(items().find(i=>i.key===key())?.count||0)>1}><Text style={muted(12,550)}>同组请求 · 可逐项批准或拒绝</Text></If>
        <Each of={(c.data().rescues||[]).filter(r=>key()==="rescue-"+r.turn)} key={r=>r.turn}>{r=>
          <View style={{...card(),gap:10}}>
            <Text style={text(15,550)}>{r().prompt}</Text>
            <Text style={muted(13)}>{nameOf(r().harness)} · {r().reason}</Text>
            <Recovery c={c} session={r().session} turn={r().turn} harness={r().harness} target={r().target} access={r().access}/>
          </View>
        }</Each>
        <Each of={c.data().inbox.filter(q=>requestKey(q)===key())} key={q=>q.id}>{q=><Request c={c} q={q()}/>}</Each>
        <Each of={c.data().pendingMemory.filter(m=>key()==="memory-"+m.id)} key={m=>m.id}>{m=><PendingMemory c={c} m={m()}/>}</Each>
        <Each of={c.data().work.inbox.filter(q=>key()===flowKey(q))} key={q=>q.node}>{q=><Human c={c} q={q()}/>}</Each>
        <Each of={c.decisions().filter(r=>key()==="review-"+r.id)} key={r=>r.id}>{r=><ReviewCard c={c} r={r()} inbox/>}</Each>
        <Each of={c.data().decisions.filter(g=>key()==="team-"+g.anchor)} key={g=>g.anchor}>{g=>
          <View style={card()}><RoundView c={c} g={g()} inbox/></View>
        }</Each>
      </View>
      </Scroll>
      }</Each>
    </View>
    </If>
  </View>;
}
export function Running(p:Props){
  const {c}=p;
  function status(flow:number,paused?:boolean){
    const d=c.data(),jobs=d.active.filter(j=>j.flow===flow);
    if(d.worker&&jobs.some(j=>j.state==="running"))return "正在执行";
    if(jobs.some(j=>j.state==="waiting")||d.work.inbox.some(q=>q.flow===flow)||d.decisions.some(q=>q.flow===flow))return "等待决定";
    if(paused||jobs.some(j=>j.state==="blocked"))return "已暂停";
    return d.worker?"排队中":"本地服务已停止";
  }
  return <If when={c.data().work.running.length||c.data().active.some(j=>!j.flow)} else={<Empty title="没有运行中的任务" icon="activity" detail="执行、排队和等待回答的任务会出现在这里。"/>}>
    <Scroll style={{flex:1}} contentStyle={{padding:28}}>
      <View style={{...column,gap:10}}>
        <Each of={c.data().work.running} key={w=>w.flow}>{w=>
          <View style={{...card(),...row}}><Icon name="git_branch" color={t().blue}/>
            <View style={{flex:1,gap:4}}>
              <Text style={{...text(14,550),numberOfLines:1}}>{w().title}</Text>
              <Text style={muted()}>工作流 · {status(w().flow,w().paused)}</Text>
            </View>
            <If when={c.data().inbox.some(q=>q.flow===w().flow)}><Button label="去处理" action={()=>c.openInbox({turn:c.data().inbox.find(q=>q.flow===w().flow)?.turn})}/></If>
            <Button label="查看画布" action={()=>{c.switchTo(w().session);c.openFlow(w().flow)}}/>
          </View>
        }</Each>
        <Each of={c.data().active.filter(j=>!j.flow)} key={j=>j.turn}>{j=>
          <View style={{...card(),...row}}>
            <Icon name={j().outcome==="check"?"terminal":j().harness} size={23}/>
            <View role="button" onPress={()=>c.openJob(j())} style={{gap:4,flex:1}}>
              <Text style={{...text(14,550),numberOfLines:1}}>{c.data().sessions.find(s=>s.session===j().session)?.title}</Text>
              <If when={j().staged&&j().preview}><Text style={{...muted(12),numberOfLines:1}}>{j().preview}</Text></If>
              <Text style={muted()}>{j().slot!=null?letter(j().slot!)+" · ":""}{jobName(j())}{j().task?" · #"+j().task:""} · {!c.data().worker&&j().state==="running"?"本地服务已停止":j().state==="waiting"?pendingLabel(c.data().inbox,j().turn).state:states[j().state]}</Text>
            </View>
            <If when={c.data().inbox.some(q=>q.turn===j().turn)} else={<Button label={"查看"+jobDestination(j())} action={()=>c.openJob(j())}/>}>
              <Button label={pendingLabel(c.data().inbox,j().turn).action} primary action={()=>c.openInbox({turn:j().turn})}/>
            </If>
            <If when={j().staged&&(j().state==="queued"||j().state==="blocked")} else={
              <Button label={j().state==="queued"||j().state==="blocked"?"取消":"停止"} disabled={c.pending()} action={()=>void c.act("cancel",{id:j().turn})}/>
            }>
              <Button label="查看队列" action={()=>{c.switchTo(j().session);c.organizer.set("queue")}}/>
            </If>
          </View>
        }</Each>
      </View>
    </Scroll>
  </If>;
}
