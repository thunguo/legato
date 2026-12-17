import { View, Scroll, Text, signal, effect } from "nsh";
import { Input, DiffView } from "nsh/base";
import { type Client, type Field, type Question, jobDestination, jobName, nameOf, states, letter } from "./client";
import {fieldFocus, Button, Icon, card, ring, motion, row, theme as t, muted, text } from "./common";

type Props={c:Client;q:Question;inline?:boolean;space?:string};

export function pendingLabel(inbox:Question[],turn:number) {
  const cards=inbox.filter(q=>q.turn===turn);
  const field=(cards.find(q=>q.fields[0].blocking!==false)??cards[0])?.fields[0];
  if(field?.interaction==="confirmation")return {state:"等待授权",action:"去审批"};
  if(field?.interaction==="form")return {state:"等待填写",action:"去填写"};
  if(field?.kind)return {state:"等待审批",action:"去审批"};
  return {state:"等待回答",action:"去回答"};
}

// Keep decisions attached to the request that was on screen, even if the inbox reorders.
function currentRequest(p:Props,q:Question){
  const items=p.space?p.c.elsewhere().find(v=>v.id===p.space)?.questions:p.c.data().inbox;
  return !!items?.some(v=>v.id===q.id&&v.session===q.session&&v.turn===q.turn);
}

export function Request(p:Props) {
  const kind=p.q.fields[0].interaction;
  if(kind==="confirmation"||kind==="form") return <External c={p.c} q={p.q} inline={p.inline} space={p.space}/>;
  return <Questions c={p.c} q={p.q} inline={p.inline} space={p.space}/>;
}

function External(p:Props){
  const {c,q}=p;
  const head=q.fields[0], form=head.interaction==="form";
  const expanded=signal(false), sending=signal(false);
  const key=[p.space||c.desk().id,q.session,q.id,q.turn,"form"].join("/");
  const values=signal<Record<string,string>>(c.answers.get(key)?.typed||{});
  const get=(f:Field)=>Object.hasOwn(values(),f.id)?values()[f.id]:undefined;
  function set(f:Field,v:string|undefined){
    const next={...values()};
    if(v===undefined)delete next[f.id];else next[f.id]=v;
    values.set(next);
    c.answers.set(key,{typed:next,feedback:"",picked:{},ask:false,consult:""});
  }
  function choices(f:Field){
    return f.type==="boolean"?["是","否"]:f.options?.map(o=>o.label)??[];
  }
  function constraints(f:Field) {
    const hints:string[]=[];
    if(f.minimum!=null)hints.push("最小值 "+f.minimum);
    if(f.maximum!=null)hints.push("最大值 "+f.maximum);
    if(f.minLength!=null)hints.push("至少 "+f.minLength+" 个字符");
    if(f.maxLength!=null)hints.push("最多 "+f.maxLength+" 个字符");
    return hints.join(" · ");
  }
  function valid(f:Field){
    const value=get(f);
    if(value===undefined||!value.trim())return !f.required;
    if(f.type==="number"||f.type==="integer"){
      const n=Number(value);
      return Number.isFinite(n)&&(f.type!=="integer"||Number.isSafeInteger(n))
        &&(f.minimum==null||n>=f.minimum)&&(f.maximum==null||n<=f.maximum);
    }
    const length=Array.from(value).length;
    return length>=(f.minLength??0)&&length<=(f.maxLength??8192);
  }
  const busy=()=>sending()||c.pending();
  async function reply(action:"accept"|"decline"|"cancel"){
    if(busy()||!currentRequest(p,q))return;
    const data:Record<string,number|string|boolean>={};
    if(action==="accept"&&form){
      if(!q.fields.every(valid))return;
      for(const f of q.fields){
        const v=get(f);
        if(v!=null&&v.trim())data[f.id]=f.type==="boolean"?v==="是":f.type==="string"?v:Number(v);
      }
    }
    sending.set(true);
    const answer=JSON.stringify({action,content:action==="accept"?data:null});
    const done=()=>{c.answers.delete(key);c.inboxResult.set(nameOf(q.harness)+" · 已提交决定 · "+q.title)};
    if(p.space)await c.act("desk",{session:c.sid(),action:"answerSpace",source:p.space,id:q.id,turn:q.turn,answer},done);
    else await c.act("answer",{id:q.id,answer},done);
    if(c.error())sending.set(false);
  }
  return <View style={{...card(),gap:10}} testID={"question-"+q.id}>
    <View style={{...row,gap:7}}>
      <Icon name="codex" size={18}/>
      <Text style={{...text(13,600),flex:1}}>{nameOf(q.harness)} · {head.computerUse?"Computer Use":"外部工具"}</Text>
      <Text style={text(12,550,t().orange)}>{sending()?"提交中":form?"等待填写":"等待授权"}</Text>
    </View>
    <If when={!p.inline||q.flow||q.slot!=null}>
      <View style={{...row,gap:8}}>
        <Text style={{...muted(),flex:1,numberOfLines:2}}>{q.goalTitle?q.goalTitle+" · ":""}{q.title}{q.flow?" · 工作流 "+q.flow+" · "+(q.node||"拟图"):""}{q.slot!=null?" · 候选 "+letter(q.slot):""}</Text>
        <If when={!p.inline}><Button label={p.space?"进入空间":"查看"+jobDestination(p.q)} action={()=>p.space?void c.switchSpace(p.space,"inbox"):c.openJob(q)}/></If>
      </View>
    </If>
    <View selectable style={{gap:5}}>
      <Text style={{...text(16,600),lineHeight:22}}>{head.target?"允许本次访问 "+head.target+" 吗？":form?"外部工具请求填写信息":"外部工具请求确认"}</Text>
      <Text style={muted(12)}>服务来源 · {head.source}</Text>
      <If when={!head.target||expanded()}><Text style={{...text(14,400,t().copy),lineHeight:20}}>服务说明 · {head.message}</Text></If>
      <Text style={{...text(13,400,t().copy),lineHeight:20}}>{head.computerUse?"授权后工具可能读取界面内容并操作应用。":"外部工具可能在项目之外执行操作。"}项目只读设置不限制外部操作。</Text>
      <If when={expanded()}><Text style={muted(12)}>本次决定仅回复当前请求。实际访问范围和持续时间由服务决定。</Text></If>
    </View>
    <View role="button" focusVisibleStyle={ring(true)} hoverStyle={{backgroundColor:t().hover}} accessibilityState={{expanded:expanded()}} onPress={()=>expanded.set(!expanded())} style={{...row,...motion(90),gap:5,padding:5,borderRadius:8}}>
      <Icon name={expanded()?"chevron_down":"chevron_right"} size={13} color={t().blue}/>
      <Text style={text(13,500,t().blue)}>{expanded()?"收起详情":"查看请求详情"}</Text>
    </View>
    <Each of={form?q.fields:[]} key={f=>f.id}>{f=>
      <View style={{gap:6}}>
        <Text style={text(14,550)}>{f().question}{f().required?"（必填）":"（可选）"}</Text>
        <If when={f().description}><Text style={muted()}>{f().description}</Text></If>
        <If when={constraints(f())}><Text style={muted(12)}>{constraints(f())}</Text></If>
        <If when={choices(f()).length>0} else={
          <Input focusStyle={fieldFocus()} testID={"field-"+q.id+"-"+f().id} placeholder={f().type==="string"?"输入内容":f().type==="integer"?"输入整数":"输入数字"}
            value={get(f())??""} onChange={e=>set(f(),e.value)}
            style={{...text(14),height:38,padding:9,borderColor:t().border,borderWidth:1,borderRadius:9,backgroundColor:t().paper,placeholderColor:t().muted}}/>
        }>
          <View style={{...row,gap:8,flexWrap:"wrap"}}>
            <Each of={choices(f())}>{v=>
              <Button label={v()} primary={get(f())===v()} action={()=>set(f(),get(f())===v()?undefined:v())}/>
            }</Each>
          </View>
        </If>
        <If when={get(f())!=null&&!valid(f())}><Text style={text(12,500,t().orange)}>请检查输入类型和范围</Text></If>
      </View>
    }</Each>
    <View style={{...row,justifyContent:"flex-end",flexWrap:"wrap",gap:7,paddingTop:4}}>
      <Button id={"cancel-request-"+q.id} label="取消请求" disabled={busy()} action={()=>void reply("cancel")}/>
      <Button id={"decline-"+q.id} label="拒绝" danger disabled={busy()} action={()=>void reply("decline")}/>
      <Button id={"accept-"+q.id} label={form?"提交并允许":"允许本次请求"} primary disabled={busy()||(form&&!q.fields.every(valid))} action={()=>void reply("accept")}/>
    </View>
  </View>;
}

type Answers=Record<string,string[]>;
function Questions(p:Props) {
  const {c}=p;
  const key=[p.space||c.desk().id,p.q.session,p.q.id,p.q.turn].join("/"),old=c.answers.get(key);
  const consult=signal(old?.consult||""),ask=signal(old?.ask||false);
  const waiting=()=>!p.space&&c.asking(p.q.id);
  function askForAdvice(){
    const text=consult();
    if(!text.trim()||waiting()||c.pending()||!currentRequest(p,p.q))return;
    c.deskAction("consult",{question:p.q.id,text,harness:p.q.harness},()=>{
      if(consult()===text)consult.set("");
    });
  }
  const feedback=signal(old?.feedback||""),full=signal(false);
  const picked=signal<Answers>(old?.picked||{}),typed=signal<Record<string,string>>(old?.typed||{});
  effect(()=>{c.answers.set(key,{feedback:feedback(),consult:consult(),ask:ask(),typed:typed(),picked:picked()})});
  const sending=signal(false);
  const busy=()=>sending()||c.pending()||waiting();
  const valueOf=(f:Field)=>Object.hasOwn(typed(),f.id)?typed()[f.id]:"";
  const chosen=(f:Field)=>Object.hasOwn(picked(),f.id)?picked()[f.id]:[];
  const selected=(f:Field,label:string)=>chosen(f).includes(label);
  function toggle(f:Field,label:string) {
    const prev=chosen(f);
    const next=selected(f,label)?prev.filter(o=>o!==label):f.multi?[...prev,label]:[label];
    picked.set({...picked(),[f.id]:next});
    if(!f.multi) typed.set({...typed(),[f.id]:""});
  }
  function edit(f:Field,value:string) {
    typed.set({...typed(),[f.id]:value});
    if(!f.multi&&value.trim())picked.set({...picked(),[f.id]:[]});
  }
  function answers(f:Field){
    const extra=valueOf(f).trim();
    const list=chosen(f);
    return extra?[...list,extra]:list;
  }
  const complete=()=>p.q.fields.every(f=>answers(f).length>0);
  async function submit() {
    if(!complete()||busy()||!currentRequest(p,p.q))return;
    sending.set(true);
    const result=Object.fromEntries(p.q.fields.map(f=>[f.id,f.multi?answers(f):answers(f)[0]]));
    if(p.q.fields.some(f=>!!f.kind&&selected(f,"拒绝"))&&feedback().trim())result.feedback=feedback();
    const stamp=[p.q.slot!=null?letter(p.q.slot):"",jobName(p.q),p.q.fields[0].kind?answers(p.q.fields[0])[0]:"已提交回答",p.q.title].filter(Boolean).join(" · ");
    const done=()=>{c.answers.delete(key);c.inboxResult.set(stamp)};
    if(p.space)await c.act("desk",{session:c.sid(),action:"answerSpace",source:p.space,id:p.q.id,turn:p.q.turn,answer:JSON.stringify(result)},done);
    else await c.act("answer",{id:p.q.id,answer:JSON.stringify(result)},done);
    if(c.error())sending.set(false);
  }
  return <View style={card()} testID={"question-"+p.q.id}>
    <View style={{...row,gap:8}}>
      <Icon name={p.q.outcome==="check"?"terminal":p.q.harness} size={19}/><Text style={text(13,600)}>{p.q.slot!=null?letter(p.q.slot)+" · ":""}{jobName(p.q)}</Text>
      <Text style={{...muted(12),flex:1,numberOfLines:1}}>{p.q.goalTitle?p.q.goalTitle+" · ":""}{p.q.flow?"工作流 "+p.q.flow+" · 运行 "+p.q.run+" · "+(p.q.node||"拟图"):p.q.title}</Text>
      <If when={!p.inline}><View role="button" focusVisibleStyle={ring(true)} hoverStyle={{backgroundColor:t().hover}} onPress={()=>p.space?void c.switchSpace(p.space,"inbox"):c.openJob(p.q)} style={{...row,gap:4,padding:4}}>
        <Text style={text(12,500,t().blue)}>{p.space?"进入空间":"查看"+jobDestination(p.q)}</Text><Icon name="arrow_right" size={13} color={t().blue}/>
      </View></If>
    </View>
    <If when={p.q.fields[0].blocking===false}><Text style={muted(12)}>可稍后回答，任务仍在执行</Text></If>
    <If when={!p.inline&&p.q.prompt!==p.q.title}><View selectable style={{paddingVertical:10,paddingHorizontal:12,backgroundColor:t().fill,borderRadius:10}}>
      <Text style={{...text(13,400,t().copy),lineHeight:20,numberOfLines:p.q.flow&&!full()?4:undefined}}>{p.q.prompt}</Text>
      <If when={p.q.flow}><View role="button" focusVisibleStyle={ring(true)} hoverStyle={{backgroundColor:t().hover}} accessibilityState={{expanded:full()}} style={{...motion(90),borderRadius:8,padding:6}} onPress={()=>full.set(!full())}>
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
              <Scroll style={{maxHeight:144}}><View selectable><Text style={{...text(12),fontFamily:"Menlo",lineHeight:18}}>{f().argv?.map(arg=>JSON.stringify(arg)).join("  ")}</Text></View></Scroll>
            </View>
          </If>
          <If when={f().kind==="write"&&f().patch?.startsWith("--- ")} else={<Text style={{...text(13,450,t().orange),lineHeight:20}}>{f().patch}</Text>}>
            <DiffView patch={f().patch} fontFamily="Menlo" lineNumbers layout="unified" fontSize={12} lineHeight={21} softWrap
              style={{height:Math.max(112,Math.min(270,(f().patch?.split("\n").length??5)*22)),borderRadius:9}}/>
          </If>
        </If>
        <Each of={f().options}>{o=>
          <View testID={f().kind?(o().label==="拒绝"?"reject-":o().label==="本次会话允许"?"grant-session-":o().label==="此项目始终允许"?"grant-project-":"approve-")+p.q.id:undefined} role="button" focusVisibleStyle={ring()} disabled={sending()} onPress={()=>toggle(f(),o().label)} accessibilityLabel={o().label}
            accessibilityState={{selected:selected(f(),o().label)}} hoverStyle={{backgroundColor:t().hover}}
            style={{...row,gap:10,borderRadius:11,paddingHorizontal:12,paddingVertical:10,borderWidth:1,...motion(100,"backgroundColor, borderColor"),
              borderColor:selected(f(),o().label)?t().blue:t().border, backgroundColor:selected(f(),o().label)?t().faint:"transparent"}}>
            <View style={{flex:1,gap:4}}><Text style={text(13,550)}>{o().label}</Text>
              <If when={o().description}><Text style={muted(12)}>{o().description}</Text></If>
            </View>
            <If when={selected(f(),o().label)}><Icon name="check" color={t().blue}/></If>
          </View>
        }</Each>
        <If when={f().kind&&selected(f(),"拒绝")}>
          <Input focusStyle={fieldFocus()} value={feedback()} placeholder="告诉它如何调整（可选）" onChange={e=>feedback.set(e.value)}
            style={{...text(13),height:42,padding:9,borderColor:t().border,borderWidth:1,borderRadius:10,backgroundColor:t().paper,placeholderColor:t().muted}}/>
        </If>
        <If when={f().free||!f().options?.length}>
          <Input testID={"answer-"+p.q.id+"-"+f().id} placeholder="输入你的回答…" value={valueOf(f())}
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
      <Input focusStyle={fieldFocus()} testID={"ask-"+p.q.id} value={consult()} placeholder="只读追问，原请求继续等待" onChange={e=>consult.set(e.value)} style={{...text(),flex:1,height:34,backgroundColor:t().fill,borderRadius:9,paddingHorizontal:10}}/>
      <Button id={"send-consult-"+p.q.id} label={"询问 "+nameOf(p.q.harness)} disabled={!consult().trim()||waiting()||c.pending()} action={askForAdvice}/>
    </View></If>
    <View style={{...row,justifyContent:"flex-end",gap:8}}><If when={!p.space}><Button id={"consult-"+p.q.id} label={ask()?"收起":"追问"} action={()=>ask.set(!ask())}/></If><Button label={sending()?"提交中":p.q.fields[0].kind?"确认决定":"提交回答"} id={"submit-"+p.q.id} primary busy={sending()} danger={p.q.fields.some(f=>!!f.kind&&selected(f,"拒绝"))} disabled={!complete()||busy()} action={()=>void submit()}/></View>
  </View>;
}
