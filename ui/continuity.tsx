import { radii, actionLayout } from "./design";
import { Button as ActionButton, Textarea, Input } from "nsh-longbridge";

import {TaskEditor,TaskSteps} from "./goals";
import { inlineField } from "./formControls";
import { View, Text, Scroll, signal, computed, windowSize } from "nsh";

import {type Client,type QueueItem,type Todo,nameOf,states} from "./client";
import { Icon, IconButton, Button, theme as t, row, text, muted } from "./common";
import {Selector} from "./navigationMenu";
import {levelName,modelFor} from "./workbench";

type Props={c:Client};
const wrap={...row,gap:5,flexWrap:"wrap"} as const;
const field=()=>({...inlineField(),minWidth:90});
const progress=(s:string)=>s==="completed"?"完成":s==="inProgress"?"进行中":"待办";
const modes=["manual","suggest","auto"];
const labels=["手动选择","推荐后确认","按规则自动接管"];
const managed=(entry:QueueItem)=>!!entry.mission||!!entry.options.policy;
const queueTitle=(entry:QueueItem)=>entry.options.submitted||entry.prompt;
const pending=(c:Client)=>(c.current()?.queue?.entries||[]).filter(e=>e.state==="blocked"||e.state==="queued");
const options=(c:Client)=>[...new Set([...c.agents(),"codex","claude"])].filter(h=>h!=="auto");
type Evidence={token:string;observed?:{count:number;paths:string[]};active:boolean;partial:string;files:{path:string;changed:boolean}[];commands:{command:string;ended:boolean;ok?:boolean}[];checks:{ok:boolean;label:string;stale:boolean}[];last?:{tail?:string;body?:string}};

export function Recovery(p:Props&{turn:number;session:number;target:string;harness:string;access?:string}){
  const {c}=p,info=signal<Evidence|null>(null),target=signal(p.target||p.harness),note=signal(""),read=signal(false);
  const run=(action:string,extra={},then?:(r:any)=>void)=>void c.act("continuity",{session:p.session,turn:p.turn,action,...extra},then);
  const inspect=()=>run("inspect",{},r=>info.set(r));
  const locked=()=>!p.access||p.access==="read"||!["codex","claude"].includes(target());
  return <View style={{gap:7}}>
    <View style={wrap}>
      <If when={p.target}><Text style={muted(12)}>建议由 {nameOf(p.target)} 继续 · 会话备用设置</Text></If>
      <Button id={"inspect-"+p.turn} label={info()?"重新核对":"核对并接续"} icon="rotate_ccw" action={inspect}/>
      <Button id={"dismiss-"+p.turn} label="到此结束" action={()=>run("dismiss")}/>
    </View>
    <If when={info()}>{ev=>
      <View style={{padding:12,borderRadius:radii.sheet,borderColor:t().line,borderWidth:1,gap:7}}>
        <Text style={text(13,550)}>中断前的记录</Text>
        <If when={!ev().files.length&&!ev().commands.length&&!ev().checks.length&&!ev().partial&&!ev().last?.tail&&!ev().last?.body}>
          <Text style={muted(12)}>没有收到文件、命令或回复记录。</Text>
        </If>
        <If when={ev().observed}>{obs=>
          <View selectable style={{gap:3}}>
            <Text style={muted(12)}>执行前至今有 {obs().count} 个受管文件变化，归属待核实{obs().count>40?"，仅列前 40 项":""}</Text>
            <Text style={muted(12)}>{obs().paths.join("、")}</Text>
          </View>
        }</If>
        <Each of={ev().files}>{f=><Text style={muted(12)}>{f().path} · {f().changed?"已有后续改动":"有修改记录"}</Text>}</Each>
        <Each of={ev().commands}>{v=><Text style={muted(12)}>{v().command} · {v().ended&&v().ok!=null?(v().ok?"当时成功":"当时失败"):"结果待核实"}</Text>}</Each>
        <Each of={ev().checks}>{v=><Text style={muted(12)}>{v().label} · {v().stale?"文件已变化或无法核实":v().ok?"检查通过":"未通过"}</Text>}</Each>
        <If when={ev().partial||ev().last?.tail||ev().last?.body}><Text style={{...muted(12),numberOfLines:5}}>未完成 · {(ev().partial||ev().last?.tail||ev().last?.body||"").slice(-500)}</Text></If>
        <Text style={text(12,450,t().warning)}>{ev().active?"原命令仍在运行，请稍后重新核对。":"确认前请核对原生记录和外部操作。将发送原提问、历史与部分输出，可能产生费用。不会自动放行后续队列。"}</Text>
        <View style={wrap}>
          <Selector choice id="rescue-target" icon={target()} label={nameOf(target())} options={()=>options(c).map(h=>({label:nameOf(h),checked:h===target(),onSelect:()=>target.set(h)}))}/>
          <Text style={muted(12)}>{target()===p.harness?"沿用模型":"默认模型"}</Text>
          <Button label={locked()||read()?"只读":"询问"} disabled={locked()} action={()=>read.set(!read())}/>
        </View>
        <View style={row}><Input accessibilityLabel="补充要求，例如只审查现有修改" cleanable={false} testID="rescue-note" value={note()} onChange={e=>note.set(e.value)} placeholder="补充要求，例如只审查现有修改" style={field()}/></View>
        <View style={wrap}>
          <Button label="收起" action={()=>info.set(null)}/>
          <Button id="resume-confirm" primary label="已核对，继续" disabled={ev().active||c.pending()} action={()=>run("resume",{target:target(),note:note(),readOnly:read()||locked(),confirmed:true,evidence:ev().token})}/>
        </View>
      </View>
    }</If>
  </View>
}

function Policy(p:Props){
  const {c}=p;
  const policy=()=>c.current()?.policy;
  const target=signal(policy()?.target|| (c.target()==="codex"?"claude":"codex")),mode=signal(policy()?.mode||"manual");
  const rev=policy()?.rev||0;
  return <View style={{gap:9}}>
    <View style={wrap}>
      <Selector choice id="rescue-mode" label={labels[modes.indexOf(mode())]} options={()=>modes.map((m,i)=>({label:labels[i],checked:mode()===m,onSelect:()=>mode.set(m)}))}/>
      <If when={mode()!=="manual"}>
        <Selector choice id="backup-harness" label={nameOf(target())} icon={target()} options={()=>["codex","claude"].map(h=>({label:nameOf(h),checked:target()===h,onSelect:()=>target.set(h)}))}/>
      </If>
    </View>
    <Text style={{...muted(12),lineHeight:18}}>{mode()==="auto"?"仅本会话。只读任务明确因额度被拒或发送前入口不可用，且尚无输出与工具操作时，允许向备用执行者转交材料一次，可能消耗额度。其余失败先询问。":mode()==="suggest"?"失败时在收件箱推荐备用执行者。确认前不向它发送材料。":"任务中断后，由你决定是否继续和交给谁。"}</Text>
    <View style={wrap}><Button id="save-rescue" label={mode()==="auto"?"授权自动接管":"保存策略"} primary action={()=>void c.act("continuity",{session:c.sid(),revision:rev,action:"policy",mode:mode(),target:mode()==="manual"?"":target(),allow:mode()==="auto"},()=>c.organizer.set(""))}/></View>
  </View>
}

function Tasks(p:Props){
  const {c}=p,draft=signal(""),edit=signal(""),rev=signal(0),history=signal<{rev:number;source:string;items:Todo[]}[]>([]);
  const doc=()=>c.current()?.tasks;
  const todo=(action:string,item?:Todo,extra={},then?:(r:any)=>void)=>void c.act("continuity",{session:c.sid(),revision:doc()?.rev||0,action,id:item?.id,...extra},then);
  const reset=()=>{draft.set("");edit.set("")};
  const save=()=>{if(draft().trim())todo(edit()?"rename":"add",undefined,{id:edit(),title:draft(),revision:edit()?rev():doc()?.rev||0},reset)};
  return <View style={{gap:6}}>
    <View style={{...row,gap:6}}>
      <Input accessibilityLabel="添加一个步骤…" cleanable={false} testID="todo-title" placeholder="添加一个步骤…" value={draft()} onChange={e=>draft.set(e.value)} onSubmit={save} style={field()}/>
      <Button id="save-todo" label={edit()?"保存":"添加"} disabled={!draft().trim()} action={save}/>
      <If when={edit()}><Button label="取消" action={reset}/></If>
      <If when={(doc()?.rev||0)>0}><Button id="todo-history" label={history().length?"收起历史":"历史"} action={()=>history().length?history.set([]):todo("history",undefined,{},r=>history.set(r))}/></If>
    </View>
    <Each of={history()} key={x=>x.rev}>{v=>
      <View style={{gap:3,padding:6}}>
       <Text style={muted(12,550)}>v{v().rev} · {nameOf(v().source)}</Text>
       <Each of={v().items}>{i=><Text style={muted(12)}>{progress(i().status)}　{i().step}</Text>}</Each>
      </View>
    }</Each>
    <If when={!doc()?.items.length&&!c.coordination().plan}><Text style={muted(12)}>添加步骤后，后续执行者可以查看进度。</Text></If>
    <Each of={doc()?.items||[]} key={x=>x.id}>{(i,k)=>
      <View style={{gap:5}}>
       <View style={{...row,gap:3}}>
        <IconButton id={"todo-check-"+k()} icon={i().status==="completed"?"check":i().status==="inProgress"?"activity":"clock_3"} color={i().status==="completed"?t().success:t().muted} label={i().status==="completed"?"重新打开":"标记完成"} action={()=>todo("mark",i(),{status:i().status==="completed"?"pending":"completed"})}/>
        <ActionButton variant="ghost" size="sm" testID={"todo-edit-"+k()} onPress={()=>{draft.set(i().step);rev.set(doc()?.rev||0);edit.set(i().id)}}
      style={[actionLayout.stack, {flex:1,gap:2,padding:5}]}>
          <Text style={text(13,500)}>{i().step}</Text>
          <Text style={muted(11)}>{nameOf(i().source)} · {progress(i().status)}{i().turn?" · #"+i().turn:""}</Text>
        </ActionButton>
        <If when={k()>0}><IconButton icon="arrow_up" label="上移任务" action={()=>todo("up",i())}/></If>
        <If when={k()+1!==(doc()?.items.length||0)}><IconButton icon="arrow_down" label="下移任务" action={()=>todo("down",i())}/></If>
        <IconButton icon="x" label="移除任务" action={()=>todo("delete",i())}/>
       </View>
       <If when={i().suggestion}>{r=><View style={wrap}>
        <Text style={muted(12)}>{nameOf(r().source)} 建议改为{progress(r().status)}</Text>
        <Button label="采纳" action={()=>todo("accept",i())}/><Button label="保留" action={()=>todo("keep",i())}/>
       </View>}</If>
      </View>
    }</Each>
  </View>
}

function EditEntry(p:Props&{entry:QueueItem;close:()=>void}){
  const {c}=p,item=p.entry,token=c.current()?.queue.token;
  const prompt=signal(item.prompt),target=signal(item.harness),model=signal(item.options.model||""),effort=signal(item.options.effort||"");
  const selected=()=>modelFor({harness:target(),model:model()},c.catalog());
  void c.loadModels(target());
  return <View style={{gap:6}}>
    <Textarea accessibilityLabel="排队消息" testID="queue-text" value={prompt()} onChange={e=>prompt.set(e.value)} style={{...field(),flex:undefined,height:68,paddingVertical:7}}/>
    <View style={wrap}>
      <Selector choice id="queue-target" label={nameOf(target())} icon={target()} options={()=>options(c).map(h=>({label:nameOf(h),checked:target()===h,onSelect:()=>{target.set(h);model.set("");effort.set("");void c.loadModels(h)}}))}/>
      <Selector choice id="queue-model" label={selected()?.title||model()||"默认模型"} options={()=>[{label:"默认模型",checked:!model(),onSelect:()=>{model.set("");effort.set("")}},...(c.catalog()[target()]||[]).map(m=>({label:m.title,checked:m.id===model(),onSelect:()=>{model.set(m.id);effort.set("")}}))]}/>
      <Selector choice id="queue-effort" label={levelName(effort())} options={()=>["",...(selected()?.levels||[])].map(l=>({label:levelName(l),checked:l===effort(),onSelect:()=>effort.set(l)}))}/>
    </View>
    <View style={wrap}>
      <Button label="取消" action={p.close}/>
      <Button id="queue-save" primary label="保存消息" disabled={!prompt().trim()} action={()=>void c.act("continuity",{session:c.sid(),turn:item.turn,action:"edit",token,text:prompt(),target:target(),model:model(),effort:effort(),window:selected()?.window},p.close)}/>
    </View>
  </View>
}

function Queue(p:Props){
  const {c}=p;
  const view=computed(()=>c.current()?.queue);
  const items=computed(()=>pending(c));
  const halted=()=>items().filter(i=>i.state==="blocked");
  const edit=signal(0),plan=signal<{action:string;token:string;turn:number}|null>(null);
  const preview=(action:string,turn:number)=>plan.set({action,turn,token:view()?.token||""});
  const execute=(action:string,turn:number,token=view()?.token)=>{
    void c.act("continuity",{session:c.sid(),action,turn,token},(r:any)=>{
      plan.set(null);edit.set(0);
      if(["all","one","convert"].includes(action)){c.staging.set(false);c.organizer.set("")}
      if(r.flow)c.openFlow(r.flow);
    });
  };
  const problems=()=>c.current()?.turns.filter(e=>e.recovery&&!e.recovery.resolved).slice(-3)||[];
  return <View style={{gap:6}}>
    <If when={!plan()}>
      <View style={wrap}>
        <Button id="add-to-queue" icon="plus" label="继续安排" action={()=>{c.staging.set(true);c.organizer.set("")}}/>
        <If when={items().length&&!edit()}>
          <If when={!items().some(managed)}><Button id="queue-convert" label="转为工作流" action={()=>preview("convert",items()[0].turn)}/></If>
          <If when={halted().length}><Button id="queue-all" label={(halted().every(x=>x.options.staged)&&!problems().length?"开始执行 · ":"继续全部 · ")+halted().length} primary action={()=>preview("all",halted()[0].turn)}/></If>
        </If>
      </View>
      <Each of={view()?.entries.filter(x=>x.state==="running"||x.state==="waiting")||[]}>{x=>
        <Text style={{...muted(12),numberOfLines:1}}>{states[x().state]} · {queueTitle(x())}</Text>
      }</Each>
      <Each of={items()} key={e=>e.turn}>{(x,i)=>
        <If when={edit()===x().turn} else={
          <View style={{gap:4,paddingVertical:5}}>
           <View style={{...row,gap:5}}>
            <Icon name={x().harness} size={16}/>
            <If when={managed(x())} else={<ActionButton variant="ghost" size="sm" testID={"edit-queued-"+x().turn} onPress={()=>edit.set(x().turn)}
      style={[actionLayout.stack, {flex:1,gap:2,padding:5}]}>
             <Text style={{...text(13,500),numberOfLines:2}}>{x().prompt}</Text>
             <Text style={{...muted(11),numberOfLines:1}}>{nameOf(x().harness)} · {x().options.model||"默认模型"} · {levelName(x().options.effort||"")} · {x().state==="blocked"?"已暂停":"排队中"}</Text>
            </ActionButton>}>
             <View testID={"bound-step-"+x().turn} style={{flex:1,gap:2,padding:5}}>
              <Text style={{...text(13,500),numberOfLines:2}}>{queueTitle(x())}</Text>
              <Text style={muted(11)}>{nameOf(x().harness)} · {x().mission?"绑定运行 #"+x().mission:"已绑定调度设置"} · {x().state==="blocked"?"已暂停":"排队中"}</Text>
             </View>
            </If>
            <If when={i()>0}><IconButton id={"move-up-"+x().turn} icon="arrow_up" label="上移消息" action={()=>execute("before",x().turn)}/></If>
            <If when={i()+1<items().length}><IconButton icon="arrow_down" label="下移消息" action={()=>execute("after",x().turn)}/></If>
            <Selector id={"options-"+x().turn} icon="ellipsis" label="操作" align="end" width={184} plain options={()=>[
              ...(managed(x())?[]:[{label:"编辑消息与模型",onSelect:()=>edit.set(x().turn)}]),
              x().state==="blocked"?{label:"只继续这一条",onSelect:()=>preview("one",x().turn)}:{label:"暂停",onSelect:()=>execute("pause",x().turn)},
              ...(managed(x())?[]:[{label:"立即并行",onSelect:()=>preview("side",x().turn)}]),
              {label:"取消任务",onSelect:()=>preview("cancel",x().turn)}
            ]}/>
           </View>
          </View>
        }><EditEntry c={c} entry={x()} close={()=>edit.set(0)}/></If>
      }</Each>
    </If>
    <If when={plan()}>{v=>
      <View style={{gap:7}}>
        <Text style={text(13,550)}>{v().action==="convert"?"转换为可编辑的工作流":v().action==="one"?"只继续这一条":v().action==="side"?"在独立副本中并行":v().action==="cancel"?"取消此任务":"核对执行顺序"}</Text>
        <If when={v().token!==view()?.token}><Text style={text(12,500,t().warning)}>队列已变化，请返回重新核对。</Text></If>
        <Each of={problems()}>{x=><Text style={text(12,450,t().warning)}>前序未完成 · #{x().turn} {x().prompt.slice(0,72)} · 不会重发</Text>}</Each>
        <If when={v().action==="convert"}>
          <Text style={muted(12)}>已完成的步骤保留为历史材料。正在执行的步骤留在原会话，结束后才能运行图。以下待执行项移交给画布，确认后不会自动运行。写入按节点申请权限。</Text>
          <Each of={c.current()?.turns.filter(x=>x.state==="done").slice(-3)||[]}>{x=><Text style={muted(12)}>已完成 · {x().prompt.slice(0,64)}</Text>}</Each>
        </If>
        <Each of={view()?.entries||[]}>{q=>
          <Text style={text(12,450)}>{q().state==="waiting"||q().state==="running"?"等待原任务":v().action==="convert"?"转入画布":v().action==="all"?"依次执行":q().turn===v().turn?v().action==="cancel"?"取消":"执行":q().state==="blocked"||v().action==="side"||v().action==="one"||v().action==="cancel"?"保持或转为暂停":"已在队列"} · {nameOf(q().harness)}　{queueTitle(q())}</Text>
        }</Each>
        <View style={wrap}>
          <Button label="返回" action={()=>plan.set(null)}/>
          <Button id="confirm-queue" primary label={v().action==="convert"?"转移并打开画布":"确认"} disabled={v().token!==view()?.token||c.pending()} action={()=>execute(v().action,v().turn,v().token)}/>
        </View>
      </View>
    }</If>
  </View>
}

export function Organizer(p:Props){
  const {c}=p;
  const tasks=()=>c.current()?.tasks?.items||[];
  const tab=c.organizer;
  const tabs=[["goals","任务"],["tasks","步骤"],["queue","队列"],["policy","接管"]];
  const total=()=>pending(c).length;
  return <If when={tab()||total()||tasks().length||c.staging()}><View style={{gap:5,width:"100%"}}>
    <If when={c.sid()&&!!tab()&&c.current()}>
      <View style={{width:"100%",padding:10,gap:8,borderRadius:radii.sheet,borderWidth:1,borderColor:t().line,backgroundColor:t().raised}}>
        <View style={{...row,gap:3}}>
         <Each of={tabs}>{entry=>
          <ActionButton variant="ghost" size="sm" testID={"show-"+entry()[0]} onPress={()=>tab.set(entry()[0])} selected={tab()===entry()[0]}
      style={[actionLayout.stack, {paddingHorizontal:10,paddingVertical:6,backgroundColor:tab()===entry()[0]?t().faint:"transparent"}]}>
            <Text style={text(12,540,tab()===entry()[0]?t().primary:t().muted)}>{entry()[1]}</Text>
          </ActionButton>
         }</Each>
         <View style={{flex:1}}/><IconButton id="close-organizer" icon="x" label="收起" action={()=>tab.set("")}/>
        </View>
        <Scroll style={{width:"100%",maxHeight:Math.max(96,Math.min(238,windowSize().height*0.31))}} contentStyle={{gap:6,width:"100%",paddingHorizontal:4}}>
         <Each of={[c.sid()]} key={id=>id}>{id=><View>
          <If when={tab()==="goals"}><TaskEditor c={c}/></If>
          <If when={tab()==="queue"}><Queue c={c}/></If>
          <If when={tab()==="tasks"}><View style={{gap:10}}><TaskSteps c={c}/><Tasks c={c}/></View></If>
          <If when={tab()==="policy"}><Policy c={c}/></If>
         </View>}</Each>
        </Scroll>
      </View>
    </If>
    <If when={c.staging()||(!tab()&&(total()||tasks().length&&!c.current()?.goals?.items.length))}>
     <View style={{...wrap,paddingHorizontal:6}}>
      <If when={!tab()&&total()}><Button id="show-queue" icon="clock_3" label={"队列 · "+total()} action={()=>tab.set("queue")}/></If>
      <If when={!tab()&&tasks().length&&!c.current()?.goals?.items.length}><Button id="show-tasks" icon="check" label={tasks().filter(e=>e.status==="completed").length+" / "+tasks().length} action={()=>tab.set("tasks")}/></If>
      <If when={c.staging()}>
       <Text style={{...text(12,500,t().primary),flex:1}}>回车加入队列 · 确认后执行</Text>
       <Button id="stop-staging" label="结束安排" action={()=>{c.staging.set(false);if(total())tab.set("queue")}}/>
      </If>
     </View>
    </If>
  </View></If>;
}
