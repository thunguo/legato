import {Recovery} from "./continuity";
import {requestKey,flowKey} from "./workbench";
import {ReviewCard} from "./review";
import { View, Text, Scroll, signal, effect,computed,windowSize } from "nsh";
import { Input, DiffView } from "nsh/base";
import { PendingMemory } from "./memory";
import { Human } from "./workflow";
import { RoundView } from './team';
import { type Client, type Field, type Question, folderName,nameOf, states, letter } from "./client";
import { Button, Empty, Icon, IconButton, card, column, row, theme as t, muted, text } from "./common";

type Props={c:Client};
type Answers=Record<string,string[]>;
function Request(p:Props & {q:Question;space?:string}) {
  const {c}=p;
  const key=[p.space,p.q.id,p.q.turn].join("/"),old=c.answers.get(key);
  const consult=signal(old?.consult||""),ask=signal(old?.ask||false);
  const waiting=()=>!p.space&&c.asking(p.q.id);
  const feedback=signal(old?.feedback||""),full=signal(false);
  const picked=signal<Answers>(old?.picked||{}),typed=signal<Record<string,string>>(old?.typed||{});
  effect(()=>{c.answers.set(key,{feedback:feedback(),consult:consult(),ask:ask(),typed:typed(),picked:picked()})});
  const selected=(f:Field,label:string)=>!!picked()[f.id]?.includes(label);
  function toggle(f:Field,label:string) {
    const prev=picked()[f.id]??[];
    const next=selected(f,label)?prev.filter(o=>o!==label):f.multi?[...prev,label]:[label];
    picked.set({...picked(),[f.id]:next});
    if(!f.multi) typed.set({...typed(),[f.id]:""});
  }
  function edit(f:Field,value:string) {
    typed.set({...typed(),[f.id]:value});
    if(!f.multi&&value.trim())picked.set({...picked(),[f.id]:[]});
  }
  function answers(f:Field){
    const extra=typed()[f.id]?.trim();
    const list=picked()[f.id]??[];
    return extra?[...list,extra]:list;
  }
  const complete=()=>p.q.fields.every(f=>answers(f).length>0);
  function submit() {
    if(!complete()||c.pending()||waiting())return;
    const result=Object.fromEntries(p.q.fields.map(f=>[f.id,f.multi?answers(f):answers(f)[0]]));
    if(p.q.fields[0].kind&&feedback().trim())result.feedback=feedback();
    const done=()=>{c.answers.delete(key);c.inboxResult.set(nameOf(p.q.harness)+" · "+(p.q.fields[0].kind?"已提交决定":"已提交回答")+" · "+p.q.title)};
    if(p.space){c.deskAction("answerSpace",{source:p.space,id:p.q.id,turn:p.q.turn,answer:JSON.stringify(result)},done);return;}
    void c.act("answer",{id:p.q.id,answer:JSON.stringify(result)},done);
  }
  return <View style={card()} testID={"question-"+p.q.id}>
    <View style={{...row,gap:8}}>
      <Icon name={p.q.harness} size={19}/><Text style={text(13,600)}>{p.q.slot!=null?letter(p.q.slot)+" · ":""}{nameOf(p.q.harness)}</Text>
      <Text style={{...muted(12),flex:1,numberOfLines:1}}>{p.q.flow?"工作流 "+p.q.flow+" · 运行 "+p.q.run+" · "+(p.q.node||"拟图"):p.q.title}</Text>
      <View role="button" onPress={()=>p.space?void c.switchSpace(p.space,"inbox"):c.switchTo(p.q.session)} style={{...row,gap:4,padding:4}}>
        <Text style={text(12,500,t().blue)}>{p.space?"进入空间":"查看会话"}</Text><Icon name="arrow_right" size={13} color={t().blue}/>
      </View>
    </View>
    <If when={p.q.prompt!==p.q.title}><View selectable style={{paddingVertical:10,paddingHorizontal:12,backgroundColor:t().fill,borderRadius:10}}>
      <Text style={{...text(13,400,t().copy),lineHeight:20,numberOfLines:p.q.flow&&!full()?4:undefined}}>{p.q.prompt}</Text>
      <If when={p.q.flow}><View role="button" style={{paddingTop:6}} onPress={()=>full.set(!full())}>
        <Text style={text(12,500,t().blue)}>{full()?"收起":"完整上下文"}</Text>
      </View></If>
    </View></If>
    <Each of={p.q.fields} key={f=>f.id}>{f=>
      <View style={{gap:7}}>
        <View selectable style={{marginVertical:5}}>
          <Text style={{...text(15,600),lineHeight:22}}>{f().question}{f().multi?"（可多选）":""}</Text>
        </View>
        <If when={f().kind}>
          <If when={f().kind==="command"&&f().project&&f().argv} else={<Text style={muted(12)}>{f().cwd}</Text>}>
            <View selectable style={{gap:5,padding:10,borderRadius:9,backgroundColor:t().fill}}>
              <Text style={{...muted(12),lineHeight:18}}>{f().project===f().cwd?"项目根目录":"项目"} · {f().project}</Text>
              <If when={f().project!==f().cwd}><Text style={{...muted(12),lineHeight:18}}>工作目录 · {f().cwd}</Text></If>
              <Text style={{...text(12),fontFamily:"Menlo",lineHeight:18}}>{f().argv?.map(arg=>JSON.stringify(arg)).join("  ")}</Text>
            </View>
          </If>
          <If when={f().kind==="write"&&f().patch?.startsWith("--- ")} else={<Text style={{...text(13,450,t().orange),lineHeight:20}}>{f().patch}</Text>}>
            <DiffView patch={f().patch} fontFamily="Menlo" lineNumbers layout="unified" fontSize={12} lineHeight={21} softWrap
              style={{height:Math.max(112,Math.min(270,(f().patch?.split("\n").length??5)*22)),borderRadius:9}}/>
          </If>
        </If>
        <Each of={f().options}>{o=>
          <View testID={f().kind?(o().label==="拒绝"?"reject-":o().label==="本次会话允许"?"grant-session-":o().label==="此项目始终允许"?"grant-project-":"approve-")+p.q.id:undefined} role="button" onPress={()=>toggle(f(),o().label)} accessibilityLabel={o().label}
            accessibilityState={{selected:selected(f(),o().label)}} hoverStyle={{backgroundColor:t().hover}}
            style={{...row,gap:10,borderRadius:10,paddingHorizontal:12,paddingVertical:10,borderWidth:1,
              borderColor:selected(f(),o().label)?t().blue:t().border, backgroundColor:selected(f(),o().label)?t().faint:"transparent"}}>
            <View style={{flex:1,gap:4}}><Text style={text(13,550)}>{o().label}</Text>
              <If when={o().description}><Text style={muted(12)}>{o().description}</Text></If>
            </View>
            <If when={selected(f(),o().label)}><Icon name="check" color={t().blue}/></If>
          </View>
        }</Each>
        <If when={f().kind&&selected(f(),"拒绝")}>
          <Input value={feedback()} placeholder="告诉它如何调整（可选）" onChange={e=>feedback.set(e.value)}
            style={{...text(13),height:42,padding:9,borderColor:t().border,borderWidth:1,borderRadius:10,backgroundColor:t().paper,placeholderColor:t().muted}}/>
        </If>
        <If when={f().free||!f().options?.length}>
          <Input testID={"answer-"+p.q.id+"-"+f().id} placeholder="输入你的回答…" value={typed()[f().id]??""}
            onChange={e=>edit(f(),e.value)} multiline submitBehavior="newline"
            style={{...text(14),height:66,padding:11,borderColor:t().border,borderWidth:1,borderRadius:11,backgroundColor:t().paper,placeholderColor:t().muted}}
            focusStyle={{borderColor:t().blue}}/>
        </If>
      </View>
    }</Each>
    <Each of={p.space?[]:c.desk().advice.filter(a=>a.question===p.q.id)}>{a=><View style={{gap:6}}>
      <Text style={muted(12)}>追问 · {a().ask}</Text><Text style={text(13)}>{a().text||states[a().state as keyof typeof states]}</Text>
    </View>}</Each>
    <If when={waiting()}><Text style={muted(12)}>等待执行者回复 · 尚未提交决定</Text></If>
    <If when={ask()}><View style={{...row,gap:8}}>
      <Input testID={"ask-"+p.q.id} value={consult()} placeholder="只读追问，原请求继续等待" onChange={e=>consult.set(e.value)} style={{...text(),flex:1,height:34,backgroundColor:t().fill,borderRadius:9,paddingHorizontal:10}}/>
      <Button label={"询问 "+nameOf(p.q.harness)} disabled={!consult().trim()||waiting()||c.pending()} action={()=>c.deskAction("consult",{question:p.q.id,text:consult(),harness:p.q.harness},()=>consult.set(""))}/>
    </View></If>
    <View style={{...row,justifyContent:"flex-end",gap:8}}><If when={!p.space}><Button label={ask()?"收起":"追问"} action={()=>ask.set(!ask())}/></If><Button label={p.q.fields[0].kind?"确认决定":"提交回答"} id={"submit-"+p.q.id} primary disabled={!complete()||c.pending()||waiting()} action={submit}/></View>
  </View>;
}

export function Inbox(p:Props){
  const {c}=p;
  const items=computed(()=>{
    const list=new Map<string,{key:string;title:string;source:string;count:number;waiting:boolean}>();
    function append(key:string,title:string,source:string,waiting=false){
      const old=list.get(key);
      list.set(key,{key,title:old?.title||title,source:old?.source||source,count:(old?.count||0)+1,waiting:waiting&&(old?.waiting??true)});
    }
    for(const r of c.data().rescues||[])append("rescue-"+r.turn,r.title,"待接管 · "+nameOf(r.harness)+" → "+nameOf(r.target));
    for(const q of c.data().inbox)append(requestKey(q),q.fields[0]?.question||q.title,nameOf(q.harness)+" · "+q.title,c.asking(q.id));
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
            <Button label="查看画布" action={()=>{c.switchTo(w().session);c.openFlow(w().flow)}}/>
          </View>
        }</Each>
        <Each of={c.data().active.filter(j=>!j.flow)} key={j=>j.turn}>{j=>
          <View style={{...card(),...row}}>
            <Icon name={j().harness} size={23}/>
            <View role="button" onPress={()=>c.switchTo(j().session)} style={{gap:4,flex:1}}>
              <Text style={{...text(14,550),numberOfLines:1}}>{c.data().sessions.find(s=>s.session===j().session)?.title}</Text>
              <If when={j().staged&&j().preview}><Text style={{...muted(12),numberOfLines:1}}>{j().preview}</Text></If>
              <Text style={muted()}>{j().slot!=null?letter(j().slot!)+" · ":""}{j().review?"持续审查 · ":j().extract?"提取记忆 · ":""}{nameOf(j().harness)} · {!c.data().worker&&j().state==="running"?"本地服务已停止":states[j().state]}</Text>
            </View>
            <If when={j().state==="waiting"} else={<Button label="查看会话" action={()=>c.switchTo(j().session)}/>}>
              <Button label="去回答" primary action={()=>c.openInbox({turn:j().turn})}/>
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

