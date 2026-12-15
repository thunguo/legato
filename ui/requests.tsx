import {ReviewCard} from "./review";
import { View, Text, Scroll, signal } from "nsh";
import { Input, DiffView } from "nsh/base";
import { PendingMemory } from "./memory";
import { Human } from "./workflow";
import { RoundView } from './team';
import { type Client, type Field, type Question, nameOf, states, letter } from "./client";
import { Button, Empty, Icon, card, column, row, theme as t, muted, text } from "./common";

type Props={c:Client};
type Answers=Record<string,string[]>;
function Request(p:Props & {q:Question;space?:string}) {
  const {c}=p;
  const consult=signal(""),ask=signal(false);
  const feedback=signal(""),full=signal(false);
  const picked=signal<Answers>({}),typed=signal<Record<string,string>>({});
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
    if(!complete()||c.pending())return;
    const result=Object.fromEntries(p.q.fields.map(f=>[f.id,f.multi?answers(f):answers(f)[0]]));
    if(p.q.fields[0].kind&&feedback().trim())result.feedback=feedback();
    if(p.space){c.deskAction("answerSpace",{source:p.space,id:p.q.id,turn:p.q.turn,answer:JSON.stringify(result)});return;}
    void c.act("answer",{id:p.q.id,answer:JSON.stringify(result)});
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
          <Text style={muted(12)}>{f().cwd}</Text>
          <If when={f().kind==="write"} else={<Text style={{...text(13,450,t().orange),lineHeight:20}}>{f().patch}</Text>}>
            <DiffView patch={f().patch} fontFamily="Menlo" lineNumbers layout="unified" fontSize={12} lineHeight={21} softWrap
              style={{height:Math.max(112,Math.min(270,(f().patch?.split("\n").length??5)*22)),borderRadius:9}}/>
          </If>
        </If>
        <Each of={f().options}>{o=>
          <View testID={f().kind?(o().label==="批准"?"approve-":"reject-")+p.q.id:undefined} role="button" onPress={()=>toggle(f(),o().label)} accessibilityLabel={o().label}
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
    <If when={ask()}><View style={{...row,gap:8}}>
      <Input value={consult()} placeholder="只读追问，原请求继续等待" onChange={e=>consult.set(e.value)} style={{...text(),flex:1,height:34,backgroundColor:t().fill,borderRadius:9,paddingHorizontal:10}}/>
      <Button label={"询问 "+nameOf(p.q.harness)} disabled={!consult().trim()} action={()=>c.deskAction("consult",{question:p.q.id,text:consult(),harness:p.q.harness},()=>consult.set(""))}/>
    </View></If>
    <View style={{...row,justifyContent:"flex-end",gap:8}}><If when={!p.space}><Button label={ask()?"收起":"追问"} action={()=>ask.set(!ask())}/></If><Button label={p.q.fields[0].kind?"确认决定":"提交回答"} id={"submit-"+p.q.id} primary disabled={!complete()||c.pending()} action={submit}/></View>
  </View>;
}

export function Inbox(p:Props){
  const {c}=p;
  return <If when={c.badge()>0} else={<Empty title="没有待处理的请求" icon="inbox" detail="需要你回答的问题和审批会出现在这里。"/>}>
    <Scroll style={{flex:1}} contentStyle={{padding:28}}>
      <View style={{...column,gap:16}}>
        <Each of={c.elsewhere()} key={p=>p.id}>{p=>
         <View style={{gap:10}}><View style={{...row,gap:8}}><Icon name="layers"/><Text style={{...text(14,550),flex:1}}>{p().name} · {p().waiting} 项待处理</Text><Button label="进入空间" action={()=>void c.switchSpace(p().id,"inbox")}/></View>
          <Each of={p().questions||[]} key={q=>q.id}>{q=><Request c={c} q={q()} space={p().id}/>}</Each>
         </View>
        }</Each>
        <If when={c.desk().places.length>1}><Text style={muted(13,550)}>{c.here()}</Text></If>
        <Each of={[...new Set(c.data().inbox.map(q=>q.flow?"workflow-"+q.flow+"-"+q.run:String(q.anchor??-q.id)))]} key={k=>k}>{key=>
          <View style={{gap:9}}>
            <If when={!key().startsWith("-")}><Text style={muted(12,550)}>同组请求 · 可逐项批准或拒绝</Text></If>
            <Each of={c.data().inbox.filter(q=>(q.flow?"workflow-"+q.flow+"-"+q.run:String(q.anchor??-q.id))===key())} key={q=>q.id}>{q=><Request c={c} q={q()}/>}</Each>
          </View>
        }</Each>
        <Each of={c.data().pendingMemory} key={m=>m.id}>{m=><PendingMemory c={c} m={m()}/>}</Each>
        <Each of={c.data().work.inbox} key={q=>[q.flow,q.run,q.node].join("-")}>{q=><Human c={c} q={q()}/>}</Each>
        <Each of={c.decisions()} key={r=>r.id}>{r=><ReviewCard c={c} r={r()} inbox/>}</Each>
        <Each of={c.data().decisions} key={g=>g.anchor}>{g=>
          <View style={card()}><RoundView c={c} g={g()} inbox/></View>
        }</Each>
      </View>
    </Scroll>
  </If>;
}
export function Running(p:Props){
  const {c}=p;
  return <If when={c.runningCount()} else={<Empty title="没有运行中的任务" icon="activity" detail="执行、排队和等待回答的任务会出现在这里。"/>}>
    <Scroll style={{flex:1}} contentStyle={{padding:28}}>
      <View style={{...column,gap:10}}>
        <Each of={c.data().work.running} key={w=>w.flow}>{w=>
          <View style={{...card(),...row}}><Icon name="git_branch" color={t().blue}/>
            <Text style={{...text(14,550),flex:1}}>{w().title}</Text>
            <Button label="查看画布" action={()=>{c.switchTo(w().session);c.openFlow(w().flow)}}/>
          </View>
        }</Each>
        <Each of={c.data().active.filter(j=>!j.flow)} key={j=>j.turn}>{j=>
          <View style={{...card(),...row}}>
            <Icon name={j().harness} size={23}/>
            <View role="button" onPress={()=>c.switchTo(j().session)} style={{gap:4,flex:1}}>
              <Text style={{...text(14,550),numberOfLines:1}}>{c.data().sessions.find(s=>s.session===j().session)?.title}</Text>
              <Text style={muted()}>{j().slot!=null?letter(j().slot!)+" · ":""}{j().review?"持续审查 · ":j().extract?"提取记忆 · ":""}{nameOf(j().harness)} · {states[j().state]}</Text>
            </View>
            <If when={j().state==="waiting"} else={<Button label="查看会话" action={()=>c.switchTo(j().session)}/>}>
              <Button label="去回答" primary action={()=>c.go("inbox")}/>
            </If>
            <Button label={j().state==="queued"||j().state==="blocked"?"取消":"停止"} disabled={c.pending()} action={()=>void c.act("cancel",{id:j().turn})}/>
          </View>
        }</Each>
      </View>
    </Scroll>
  </If>;
}

