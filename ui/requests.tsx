import { Card, Button as ActionButton, Kbd } from "nsh-longbridge";
import { actionLayout } from "./design";

import {MissionCard,DecisionCard} from "./mission";
import {StateLine,reveal} from "./surfaces";
import {Recovery} from "./continuity";
import {requestKey,flowKey} from "./workbench";
import {ReviewCard} from "./review";
import { View, Text, Scroll, effect, computed, keymap, windowSize } from "nsh";
import { Request, pendingLabel } from "./interaction";
import { PendingMemory } from "./memory";
import { Human } from "./workflow";
import { RoundView } from './team';
import { type Client, jobDestination, jobName, folderName,nameOf, states, letter } from "./client";
import { tr } from "./i18n/index.ts";
import { reflow, Button, Empty, Icon, IconButton, column, row, theme as t, muted, text } from "./common";

type Props={c:Client};

export function Inbox(p:Props){
  const {c}=p;
  const items=computed(()=>{
    const list=new Map<string,{key:string;title:string;source:string;count:number;pending:number;waiting:boolean}>();
    function append(key:string,title:string,source:string,waiting=false){
      const old=list.get(key);
      list.set(key,{key,title:old?.title||title,source:old?.source||source,count:(old?.count||0)+1,pending:(old?.pending||0)+(waiting?0:1),waiting:waiting&&(old?.waiting??true)});
    }
    for(const m of c.attention())append("mission-"+m.id,m.title,m.reason);
    for(const d of c.coordination().pending)append("decision-"+d.id,d.topic,"确认决定 · "+d.body);
    for(const r of c.data().rescues||[])append("rescue-"+r.turn,r.title,"待接管 · "+nameOf(r.harness)+" → "+nameOf(r.target));
    for(const q of c.data().inbox)append(requestKey(q),
      q.outcome==="check"?q.prompt:q.fields[0]?.question||q.title,
      jobName(q)+(q.goalTitle?" · "+q.goalTitle:"")+(q.task?" · #"+q.task:"")+" · "+q.title,c.asking(q.id));
    for(const q of c.data().work.inbox)append(flowKey(q),q.step.title,q.title,!!q.step.consult);
    for(const m of c.data().pendingMemory)append("memory-"+m.id,m.body,"确认个人记忆");
    for(const r of c.decisions())append("review-"+r.id,r.reason||"审查结果","持续审查 · "+folderName(r.root));
    for(const g of c.data().decisions)append("team-"+g.anchor,g.title,g.mode==="talk"?"讨论已暂停 · "+g.members.length+" 位参与者":"选择候选 · "+g.members.length+" 份结果");
    for(const place of c.elsewhere())append("space-"+place.id,place.name,"其他工作空间 · "+place.waiting+" 项待处理");
    return [...list.values()].sort((a,b)=>Number(a.waiting)-Number(b.waiting));
  });
  // Pin the initial choice once so a refresh never swaps cards under the pointer.
  type Selection={requested:string;key:string};
  const selection=computed<Selection>((previous:Selection|undefined)=>{
    const requested=c.inboxKey();
    if(previous?.key&&previous.requested===requested)return previous;
    const list=items();
    return {requested,key:list.find(i=>i.key===requested)?.key||list[0]?.key||""};
  });
  const active=()=>selection().key;
  function select(key:string){
    if(c.pending()||!key)return;
    c.inboxResult.set("");c.inboxKey.set(key);
  }
  function step(delta:number){
    const list=items();
    if(!list.length)return;
    const idx=list.findIndex(i=>i.key===active());
    const next=list[(idx<0?0:idx+delta+list.length)%list.length];
    if(next)select(next.key);
  }
  function resolveActive(approve:boolean,similar=false){
    const q=c.data().inbox.find(item=>requestKey(item)===active());
    if(!q||c.pending())return;
    void c.act("answer",{id:q.id,decision:approve?(similar?"同类放行":"允许"):"拒绝",similar},()=>{
      c.inboxResult.set(approve?(similar?"已放行本会话同类操作":"已允许本次操作"):"已拒绝本次操作");
    });
  }
  effect(()=>{
    if(c.page()!=="inbox"||c.launcher())return;
    return keymap.bind({
      j:()=>step(1),
      down:()=>step(1),
      k:()=>step(-1),
      up:()=>step(-1),
      "mod+enter":()=>resolveActive(true,false),
      "mod+shift+enter":()=>resolveActive(true,true),
      r:()=>resolveActive(false,false),
    },{when:"notEditing"});
  });
  function Receipt(){
    const appear=reveal(140,3);
    return <View style={{...row,...appear(),paddingHorizontal:22,gap:9,marginBottom:6}}>
      <Icon name="check" color={t().success}/><Text style={{...muted(13),flex:1,numberOfLines:1}}>{c.inboxResult()}</Text>
      <IconButton label="关闭处理结果" icon="x" action={()=>c.inboxResult.set("")}/>
    </View>;
  }
  let body:import("nsh").ViewRef|undefined,lastGroup="",lastCount=0;
  effect(()=>{
    const key=active(),count=items().find(i=>i.key===key)?.count||0;
    if(key===lastGroup&&count>0&&count!==lastCount)reflow(body);
    lastGroup=key;lastCount=count;
  });
  const wide=()=>windowSize().width-(c.visibleSide()?244:0)>=786;
  return <View style={{flex:1,minHeight:0}}>
    <If when={c.inboxResult()}><Receipt/></If>
    <If when={items().length} else={<Empty title={tr("没有待处理的请求","No pending requests")} icon="inbox" detail={tr("需要你回答的问题和审批会出现在这里。","Questions, approvals, and workflow gates appear here.")}/>}>
    <View style={{flex:1,flexDirection:wide()?"row":"column"}}>
      <Scroll style={{width:wide()?254:"100%",maxHeight:wide()?"100%":123,borderRightWidth:wide()?1:0,borderBottomWidth:wide()?0:1,borderColor:t().line}} contentStyle={{paddingHorizontal:12,paddingVertical:10,gap:4}}>
        <If when={wide()}>
          <View style={{...row,gap:6,paddingHorizontal:6,paddingBottom:8,flexWrap:"wrap"}}>
            <Kbd>J</Kbd><Kbd>K</Kbd><Text style={muted(11)}>{tr("切换","Nav")}</Text>
            <Kbd>⌘↵</Kbd><Text style={muted(11)}>{tr("允许","Allow")}</Text>
            <Kbd>⇧⌘↵</Kbd><Text style={muted(11)}>{tr("同类","Similar")}</Text>
            <Kbd>R</Kbd><Text style={muted(11)}>{tr("拒绝","Reject")}</Text>
          </View>
        </If>
        <Each of={items()} key={i=>i.key}>{i=>
          <ActionButton variant="ghost" size="sm" testID={"request-"+i().key} onPress={()=>select(i().key)} selected={active()===i().key}
      style={[actionLayout.stack, {padding:12,gap:6,backgroundColor:active()===i().key?t().faint:"transparent"}]}>
            <Text style={{...text(14,530),numberOfLines:wide()?2:1,lineHeight:20}}>{i().count>1?(i().pending<i().count?i().pending+" / "+i().count+" 待答":i().count+" 项")+" · "+i().title:i().title}</Text>
            <View style={{...row,gap:6}}>
             <Icon name={i().waiting?"clock_3":i().key.startsWith("mission-")?"git_branch":i().key.startsWith("decision-")?"layers":"inbox"} size={13} color={active()===i().key?t().primary:t().muted}/>
             <Text style={{...muted(12),numberOfLines:1,flex:1}}>{i().waiting?"等待回复 · ":""}{i().source}</Text>
            </View>
          </ActionButton>
        }</Each>
      </Scroll>
      <If when={!items().some(i=>i.key===active())}>
        <View style={{flex:1,alignItems:"center",justifyContent:"center",gap:14,padding:18}}>
          <Text style={muted(14)}>{c.inboxResult()?"本组已处理完毕":"原请求已更新或移除"}</Text>
          <Button id="next-request" label="查看下一项" disabled={c.pending()} action={()=>select(items()[0]?.key||"")}/>
        </View>
      </If>
      <Each of={items().some(i=>i.key===active())?[active()]:[]} key={key=>key}>{key=>
      <Scroll style={{flex:1,minWidth:0}} contentStyle={{padding:wide()?24:14,paddingTop:12}}>
      <View ref={v=>body=v} style={{...column,gap:14}}>
        <Each of={c.elsewhere().filter(i=>key()==="space-"+i.id)} key={p=>p.id}>{p=>
         <View style={{gap:10}}><View style={{...row,gap:8}}><Icon name="layers"/><Text style={{...text(14,550),flex:1}}>{p().name} · {p().waiting} 项待处理</Text><Button label="进入空间" action={()=>void c.switchSpace(p().id,"inbox")}/></View>
          <Each of={p().questions||[]} key={q=>[q.session,q.turn,q.id].join("/")}>{q=><Request c={c} q={q()} space={p().id}/>}</Each>
         </View>
        }</Each>
        <If when={(items().find(i=>i.key===key())?.count||0)>1}><StateLine icon="inbox" tone="waiting" title={"同组 "+items().find(i=>i.key===key())?.count+" 项请求"} detail="可逐项处理。追问会保留原请求，等待你的决定。"/></If>
        <Each of={c.attention().filter(r=>key()==="mission-"+r.id)} key={r=>r.id}>{r=><MissionCard c={c} run={r()} inbox/>}</Each>
        <Each of={c.coordination().pending.filter(d=>key()==="decision-"+d.id)} key={d=>d.id}>{d=><DecisionCard c={c} item={d()} inbox/>}</Each>
        <Each of={(c.data().rescues||[]).filter(r=>key()==="rescue-"+r.turn)} key={r=>r.turn}>{r=>
          <Card style={{padding:16,gap:10}}>
            <Text style={text(15,550)}>{r().prompt}</Text>
            <Text style={muted(13)}>{nameOf(r().harness)} · {r().reason}</Text>
            <Recovery c={c} session={r().session} turn={r().turn} harness={r().harness} target={r().target} access={r().access}/>
          </Card>
        }</Each>
        <Each of={c.data().inbox.filter(q=>requestKey(q)===key())} key={q=>[q.session,q.turn,q.id].join("/")}>{q=><Request c={c} q={q()}/>}</Each>
        <Each of={c.data().pendingMemory.filter(m=>key()==="memory-"+m.id)} key={m=>m.id}>{m=><PendingMemory c={c} m={m()}/>}</Each>
        <Each of={c.data().work.inbox.filter(q=>key()===flowKey(q))} key={q=>q.node}>{q=><Human c={c} q={q()}/>}</Each>
        <Each of={c.decisions().filter(r=>key()==="review-"+r.id)} key={r=>r.id}>{r=><ReviewCard c={c} r={r()} inbox/>}</Each>
        <Each of={c.data().decisions.filter(g=>key()==="team-"+g.anchor)} key={g=>g.anchor}>{g=>
          <Card style={{gap:12,padding:16}}><RoundView c={c} g={g()} inbox/></Card>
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
          <Card style={{padding:16,gap:12,...row}}><Icon name="git_branch" color={t().primary}/>
            <View style={{flex:1,gap:4}}>
              <Text style={{...text(14,550),numberOfLines:1}}>{w().title}</Text>
              <Text style={muted()}>工作流 · {status(w().flow,w().paused)}</Text>
            </View>
            <If when={c.data().inbox.some(q=>q.flow===w().flow)}><Button label="去处理" action={()=>c.openInbox({turn:c.data().inbox.find(q=>q.flow===w().flow)?.turn})}/></If>
            <Button label="查看画布" action={()=>{c.switchTo(w().session);c.openFlow(w().flow)}}/>
          </Card>
        }</Each>
        <Each of={c.data().active.filter(j=>!j.flow)} key={j=>j.turn}>{j=>
          <Card style={{padding:16,gap:12,...row}}>
            <Icon name={j().outcome==="check"?"terminal":j().harness} size={23}/>
            <ActionButton variant="ghost" size="sm" onPress={()=>c.openJob(j())}
      style={[actionLayout.stack, {gap:4,flex:1}]}>
              <Text style={{...text(14,550),numberOfLines:1}}>{c.data().sessions.find(s=>s.session===j().session)?.title}</Text>
              <If when={j().staged&&j().preview}><Text style={{...muted(12),numberOfLines:1}}>{j().preview}</Text></If>
              <Text style={muted()}>{j().slot!=null?letter(j().slot!)+" · ":""}{jobName(j())}{j().task?" · #"+j().task:""} · {!c.data().worker&&j().state==="running"?"本地服务已停止":j().state==="waiting"?pendingLabel(c.data().inbox,j().turn).state:states[j().state]}</Text>
            </ActionButton>
            <If when={c.data().inbox.some(q=>q.turn===j().turn)} else={<Button label={"查看"+jobDestination(j())} action={()=>c.openJob(j())}/>}>
              <Button label={pendingLabel(c.data().inbox,j().turn).action} primary action={()=>c.openInbox({turn:j().turn})}/>
            </If>
            <If when={j().staged&&(j().state==="queued"||j().state==="blocked")} else={
              <Button label={j().state==="queued"||j().state==="blocked"?"取消":"停止"} disabled={c.pending()} action={()=>void c.act("cancel",{id:j().turn})}/>
            }>
              <Button label="查看队列" action={()=>{c.switchTo(j().session);c.organizer.set("queue")}}/>
            </If>
          </Card>
        }</Each>
      </View>
    </Scroll>
  </If>;
}
