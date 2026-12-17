import {Evidence as ExecutionEvidence,FailureDetail} from "./executionView";
import {commandRetries,progressLabel} from "./execution";
import {StateLine} from "./surfaces";
import {Pin} from "./references";
import {View,Text,Scroll,PanResponder,signal,computed,windowSize} from "nsh";
import {Input,TextView} from "nsh/base";
import {Selector,projectOptions} from "./navigationMenu";
import {GraphCanvas} from "./graphCanvas";
import {type Client,type Harness,type Instance,nameOf,letter,folderName} from "./client";
import {type Decision,type Node,type Step,type StepKind,type Graph,cleanGraph,emptyGraph,conditions,kinds,phase,phases,live,pair,diff} from "./flow";
import {Button,Icon,IconButton,muted,text,row,theme as t,card,center,ring,motion} from "./common";
import {RoundView} from "./team";
type Props={c:Client};
const actor=(h:string)=>nameOf(h)||"选择执行者";
const tone=(a?:Step)=>a?.pass===false||a?.state==="failed"||a?.state==="human"||a?.phase==="choice"||a?.phase==="waiting"?t().orange:a?.state==="done"?t().green:a?.state==="active"?t().blue:t().muted;

function Tool(p:{label:string;action:()=>void;on?:boolean;id?:string}){
 return <View role="button" accessibilityLabel={p.label} accessibilityState={{selected:p.on}} focusVisibleStyle={ring()} onPress={()=>p.action()} testID={p.id}
   style={{...center,...motion(90),borderRadius:9,paddingHorizontal:9,height:30,backgroundColor:p.on?t().faint:"transparent"}}
   hoverStyle={{backgroundColor:t().hover}}><Text style={text(12,500,p.on?t().blue:t().muted)}>{p.label}</Text></View>;
}
function Field(p:{id?:string;value:string;hint:string;set:(x:string)=>void;multi?:boolean}){
 return <Input testID={p.id} value={p.value} multiline={!!p.multi} submitBehavior={p.multi?"newline":"blurAndSubmit"} placeholder={p.hint}
   onChange={e=>p.set(e.value)} style={{...text(13),height:p.multi?76:33,padding:8,backgroundColor:t().fill,borderRadius:8,borderColor:t().line,borderWidth:1,placeholderColor:t().muted}} focusStyle={{borderColor:t().blue}}/>;
}
function Body(p:{value:string;lines?:number}){
 return <View selectable><Text style={{...text(13,400,t().copy),lineHeight:20,numberOfLines:p.lines}}>{p.value}</Text></View>;
}
export function Source(p:Props&{label:string;value:string}){
 const {c}=p,dragging=signal(false);
 const add=()=>c.addMaterial(p.label,p.value);
 const pan=PanResponder.create({onMoveShouldSetPanResponder:(_,e)=>Math.abs(e.dx)>5,onPanResponderGrant:()=>dragging.set(true),
   onPanResponderRelease:e=>{dragging.set(false);if(c.flowVisible()&&e.pageX>=windowSize().width-c.paneSize())add();},
   onPanResponderTerminate:()=>dragging.set(false)});
 return <View focusVisibleStyle={ring(true)} {...pan.panHandlers} role="button" accessibilityLabel="引用到工作流" tooltip="点击或拖到画布 · 引用到选中节点或创建新步骤" onPress={add}
  style={{...row,padding:6,borderRadius:7,gap:4}} hoverStyle={{backgroundColor:t().hover}}>
   <Icon name="git_branch" color={dragging()?t().blue:t().muted} size={15}/>
   <If when={dragging()}><Text style={muted(11)}>拖至画布</Text></If>
 </View>;
}
export function FlowCards(p:Props&{after:number}){
 const {c}=p;
 return <Each of={c.wf.items().filter(f=>(f.after||0)===p.after).reverse()} key={f=>f.id}>{f=>{
   const r=computed(()=>f().runs.at(-1));
   const nodes=computed(()=>f().versions[(r()?.version||f().versions.length)-1]?.nodes||[]);
   const latest=computed(()=>nodes().map(n=>r()?.steps[n.id]).reverse().find(st=>st?.output));
   const open=()=>c.openFlow(f().id,r()?.id,r()?.version);
   return <View style={{gap:12}}>
     <If when={f().requests[0]?.text}><View style={{alignSelf:"flex-end",backgroundColor:t().fill,padding:13,borderRadius:16,maxWidth:"92%"}}>
       <Body value={f().requests[0]?.text||""} lines={5}/>
     </View></If>
     <View style={{...card(),gap:10}} testID={"flow-card-"+f().id}>
       <View focusVisibleStyle={ring(true)} role="button" onPress={open} style={{...row,gap:8}}>
         <Icon name="git_branch" color={t().blue}/><Text style={{...text(14,600),flex:1,numberOfLines:1}}>{f().title}</Text>
         <Text style={muted(12)}>{f().planning?"正在拟图":f().error?"待调整":r()?phases[r()!.state]:"已保存"}</Text>
         <Icon name="chevron_right" size={13}/>
       </View>
       <View style={{...row,gap:5,flexWrap:"wrap"}}>
         <Each of={nodes()} key={n=>n.id}>{(n,i)=>
           <View focusVisibleStyle={ring(true)} role="button" onPress={()=>{open();c.wf.selection.set(n().id)}} style={{...row,gap:4}}>
             <If when={i()>0}><Icon name={n().deps.includes(nodes()[i()-1]?.id)?"arrow_right":"git_branch"} size={11}/></If>
             <View style={{...row,gap:5,borderRadius:7,backgroundColor:t().fill,padding:7}}>
               <View style={{width:6,height:6,borderRadius:4,backgroundColor:tone(r()?.steps[n().id])}}/>
               <Text style={{...text(11,500,t().copy),maxWidth:135,numberOfLines:1}}>{n().title}</Text>
             </View>
           </View>
         }</Each>
       </View>
       <If when={f().error}><FailureDetail error={f().error||""}/></If>
       <If when={latest()?.output&&r()?.state==="done"}><Body value={latest()?.output||""} lines={5}/></If>
       <View style={{...row,gap:6}}>
         <Text style={{...muted(11),flex:1}}>{r()?"第 "+r()?.version+" 版 · 第 "+r()?.id+" 次运行":f().planning?"由所选 Harness 规划":"工作流"}</Text>
         <If when={latest()?.output}><Pin c={c} label="引用结果" source={{kind:"node",session:c.sid(),id:f().id,run:r()?.id,node:Object.keys(r()?.steps||{}).find(k=>r()?.steps[k]===latest())}}/></If>
         <Tool label="查看画布" on action={open}/>
       </View>
     </View>
   </View>;
 }}</Each>;
}

export function Human(p:Props&{q:Decision}){
 const {c}=p,key=[p.q.flow,p.q.run,p.q.node].join("/"),note=signal(c.humanDrafts.get(key)||""),expanded=signal(false);
 const respond=(action:string,pass?:boolean)=>c.workflow(action,{flow:p.q.flow,run:p.q.run,session:p.q.session,rev:p.q.rev,node:p.q.node,pass,text:note(),harness:c.target()},()=>{note.set("");c.humanDrafts.delete(key);c.inboxResult.set(p.q.step.title+" · "+(action==="consult"?"已发送追问":pass?"已通过":"已拒绝"))});
 return <View style={card()} testID={"human-"+p.q.node}>
   <View style={{...row,gap:7}}><Icon name="inbox" color={t().blue}/><Text style={{...text(14,600),flex:1}}>{p.q.title} · {p.q.step.title}</Text>
     <Tool label="查看画布" action={()=>{c.switchTo(p.q.session);c.openFlow(p.q.flow,p.q.run,p.q.version)}}/>
   </View>
   <Body value={p.q.step.question||""}/>
   <Body value={p.q.step.input||""} lines={expanded()?undefined:5}/>
   <Tool label={expanded()?"收起":"完整上下文"} action={()=>expanded.set(!expanded())}/>
   <Each of={p.q.step.questions||[]} key="index">{q=><View style={{gap:5}}><Body value={q().text}/><Body value={q().answer||"正在追问…"}/></View>}</Each>
   <Field id="human-note" hint="补充决定，或先追问…" value={note()} set={s=>{note.set(s);c.humanDrafts.set(key,s)}} multi/>
   <View style={{...row,gap:7,flexWrap:"wrap"}}>
     <Button label={"追问 "+nameOf(c.target())} disabled={c.pending()||!note().trim()||!!p.q.step.consult} action={()=>respond("consult")}/>
     <View style={{flex:1}}/>
     <Button label="拒绝" disabled={c.pending()||!!p.q.step.consult} action={()=>respond("reply",false)}/>
     <Button id="human-yes" label="通过" primary disabled={c.pending()||!!p.q.step.consult} action={()=>respond("reply",true)}/>
   </View>
 </View>;
}
const commands=["cargo test","cargo check","npm test","npm run build","python3 -m unittest","git diff","git status --short"];
function Actor(p:{c:Client;m:Partial<Instance>&{harness:string};apply:(x:Partial<Instance>)=>void;access?:boolean}){
 return <View style={{gap:6}}>
   <View style={{...row,gap:4,flexWrap:"wrap"}}>
     <Each of={p.c.choices()}>{h=>
       <Tool label={nameOf(h())} on={p.m.harness===h()} action={()=>p.apply({harness:h(),profile:"",model:"",effort:""})}/>
     }</Each>
     <If when={p.access}><Tool label={p.m.access==="ask"?"写前询问":"只读"} on={p.m.access==="ask"} action={()=>p.apply({access:p.m.access==="ask"?"read":"ask"})}/></If>
     <Selector id="node-effort" label={p.m.effort||"推理强度"} options={()=>["","low","medium","high","xhigh","max"].map(effort=>({label:effort||"默认",checked:effort===(p.m.effort||""),onSelect:()=>p.apply({effort})}))}/>
   </View>
   <If when={p.c.profiles().length}>
    <View style={{...row,gap:4,flexWrap:"wrap"}}>
     <Each of={p.c.profiles()}>{v=><Tool label={v().name} on={p.m.profile===v().name} action={()=>p.apply(p.m.profile===v().name?{profile:"",model:"",effort:""}:{harness:v().target,profile:v().name,model:v().model,effort:v().effort})}/>}</Each>
    </View>
   </If>
   <Field value={p.m.model||""} hint="默认模型 · 可填写本机模型 ID" set={model=>p.apply({model})}/>
 </View>;
}
function Inspector(p:Props&{n:Node}){
 const {c}=p,w=c.wf;
 const set=(patch:Partial<Node>)=>w.update(p.n.id,patch);
 const team=computed(()=>p.n.team||[]);
 const paths=()=>c.desk().projects;
 const toggle=(list:string[]|undefined,x:string)=>list?.includes(x)?list.filter(y=>y!==x):[...(list||[]),x];
 const edit=(index:number,x:Partial<Instance>)=>set({team:team().map((m,i)=>i===index?{...m,...x}:m)});
 function kind(k:StepKind){
   const compare=k==="compare";
   set({kind:k,team:compare?pair():[],harness:p.n.harness||c.target(),command:k==="check"?"cargo test":"",strict:false});
 }
 function material(){
   const sources=[...c.materials(),...(c.current()?.messages||[]).filter(m=>m.role==="assistant").map(m=>({name:"回答 #"+m.seq,text:m.body})),
     ...c.changes().map(a=>({name:"Diff · "+a.data.label,text:a.data.body})),
     ...w.items().flatMap(f=>f.runs.flatMap(r=>Object.values(r.steps).flatMap(st=>{
       const title=f.title+" · 运行 "+r.id+" · "+st.title;
       return [...(st.output?[{name:title,text:st.output}]:[]),
         ...(st.evidence||[]).filter(e=>!!e.body).map(e=>({name:title+" · "+(e.label||"检查回执"),text:e.body})),
         ...(st.group?.members||[]).filter(m=>m.state==="done").map(m=>({
           name:title+" · 候选 "+letter(m.slot),text:[m.reply,...m.patches.map(d=>d.patch),...m.checks.map(c=>c.body)].join("\n")
         }))];
     })))];
   return sources.filter(s=>s.text).map(m=>({label:m.name,onSelect:()=>c.addMaterial(m.name,m.text)}));
 }
 return <View style={{gap:9}}>
   <Field id="node-title" hint="步骤名称" value={p.n.title} set={title=>set({title})}/>
   <View style={{...row,gap:3,flexWrap:"wrap"}}>
     <Each of={Object.keys(kinds) as StepKind[]}>{k=>
       <Tool id={"kind-"+k()} on={p.n.kind===k()} label={kinds[k()]} action={()=>kind(k())}/>
     }</Each>
   </View>
   <If when={paths().length>0&&p.n.kind!=="human"}>
    <View style={{gap:6,backgroundColor:t().fill,borderRadius:10,padding:10}}>
     <Text style={muted(12,550)}>执行目录</Text>
     <Selector id="node-project" title="选择目标项目" label={p.n.project?folderName(p.n.project):paths().length===1?folderName(paths()[0]):"选择目标项目"} options={()=>projectOptions(paths(),p.n.project||"",project=>set({project,references:p.n.references?.filter(x=>x!==project)}))}/>
     <Text style={muted(11)}>{p.n.project||(paths().length===1?paths()[0]:"每个节点只在所选目录执行")}</Text>
     <If when={paths().length>1&&p.n.project}>
      <View style={{...row,gap:4,flexWrap:"wrap"}}>
       <Text style={muted(12)}>仅参考</Text>
       <Each of={paths().filter(x=>x!==p.n.project)}>{path=>
        <Tool label={folderName(path())} on={p.n.references?.includes(path())} action={()=>set({references:toggle(p.n.references,path())})}/>
       }</Each>
      </View>
     </If>
     <If when={p.n.deps.length}>
      <View style={{...row,gap:4,flexWrap:"wrap"}}>
       <Text style={muted(12)}>接收答复</Text>
       <Each of={p.n.deps}>{d=>
        <Tool label={w.graph().nodes.find(n=>n.id===d())?.title||d()} on={p.n.outputs?.includes(d())} action={()=>set({outputs:toggle(p.n.outputs,d())})}/>
       }</Each>
      </View>
      <Text style={muted(11)}>{paths().length===1&&!p.n.project&&!p.n.outputs?"旧图沿用依赖材料，指定后仅传选中答复。":"只传选中答复。其他文件或补丁请单独引用。"}</Text>
     </If>
    </View>
   </If>
   <Field multi id="node-prompt" value={p.n.prompt} hint="要做什么，交付什么结果…" set={prompt=>set({prompt})}/>
   <If when={["read","write","gate"].includes(p.n.kind)}>
     <Actor c={c} m={p.n as unknown as Instance} apply={set}/>
   </If>
   <If when={p.n.kind==="compare"}>
     <Each of={team()} key="index">{(m,i)=>
       <View style={{gap:4}}>
         <View style={{...row}}><Text style={{...muted(12,550),flex:1}}>候选 {letter(i())} · {actor(m().harness)}</Text>
           <If when={team().length>2}><IconButton icon="x" label="移除" action={()=>set({team:team().filter((_,j)=>i()!==j)})}/></If>
         </View>
         <Actor c={c} m={m()} apply={x=>edit(i(),x)} access/>
       </View>
     }</Each>
     <If when={team().length<4}><Tool label="添加实例" action={()=>set({team:[...team(),pair()[0]]})}/></If>
   </If>
   <If when={p.n.kind==="check"||p.n.kind==="compare"}>
     <View style={{...row,gap:6,flexWrap:"wrap"}}>
       <Selector id="node-command" label={p.n.command||"选择逐份检查命令"} options={()=>(p.n.kind==="compare"?["",...commands]:commands).map(command=>({label:command||"不运行",checked:command===(p.n.command||""),onSelect:()=>set({command,strict:command?p.n.strict:false})}))}/>
       <If when={p.n.kind==="compare"&&p.n.command}><Tool label="仅通过可合入" on={p.n.strict} action={()=>set({strict:!p.n.strict})}/></If>
     </View>
   </If>
   <View style={{...row,gap:4,flexWrap:"wrap"}}>
     <Text style={muted(12)}>前序</Text>
     <Each of={w.graph().nodes.filter(n=>n.id!==p.n.id)} key={n=>n.id}>{n=>
       <Tool label={n().title} on={p.n.deps.includes(n().id)} action={()=>w.link(n().id,p.n.id)}/>
     }</Each>
     <Tool label="连接下游…" on={!!w.source()} action={()=>{w.source.set(p.n.id);w.selection.set("")}}/>
   </View>
   <If when={p.n.deps.length}><View style={{...row,gap:4,flexWrap:"wrap"}}>
     <Text style={muted(12)}>启动条件</Text>
     <Each of={Object.keys(conditions)}>{k=><Tool label={conditions[k()]} on={(p.n.condition||"all")===k()} action={()=>set({condition:k()})}/>}</Each>
   </View></If>
   <If when={p.n.input}><Body value={p.n.input||""}/><Tool label="移除引用" action={()=>set({input:""})}/></If>
   <View style={{...row,gap:6}}>
     <Selector id="node-material" label="引用材料" options={material} empty={()=>c.error.set("请先在输入框引用文件、回答或变更")}/>
     <Tool label="添加下游" action={()=>w.add("","新步骤",c.target())}/>
     <View style={{flex:1}}/>
     <Tool label="删除节点" action={()=>w.remove(p.n.id)}/>
   </View>
 </View>;
}

function Evidence(p:Props&{st:Step}){
 const {c}=p,w=c.wf;
 const full=signal(false);
 const retried=computed(()=>commandRetries(p.st.evidence||[],p.st.state==="done"));
 return <View style={{gap:8}}>
   <View style={{...row,gap:6,flexWrap:"wrap"}}>
     <Text style={text(12,550,tone(p.st))}>{phase(p.st)} · 第 {p.st.version} 版</Text>
     <If when={p.st.compact}><Text style={muted(11)}>早期已压缩</Text></If>
     <If when={p.st.project}><Text style={muted(11)}>{p.st.project}</Text></If>
     <If when={p.st.checkpointError}><Text style={text(12,500,t().orange)}>检查点未保存 · {p.st.checkpointError}</Text></If>
     <If when={p.st.input}><Tool label={full()?"收起输入":"查看输入"} action={()=>full.set(!full())}/></If>
     <If when={p.st.output}><Pin c={c} label="引用结果" source={{kind:"node",session:c.sid(),id:w.fid(),run:w.run()?.id,node:w.selection()}}/></If>
     <If when={p.st.state==="failed"||p.st.pass===false}><Button label="重试这一步" action={()=>c.workflow("retry")}/></If>
     <If when={!live(w.run())}><Button label="从这里新开运行" action={()=>c.workflow("restart")}/></If>
     <If when={p.st.state==="human"||["choice","waiting"].includes(p.st.phase||"")}><Button id="flow-inbox" label="去收件箱" action={()=>c.openInbox({key:p.st.phase==="choice"&&p.st.group?"team-"+p.st.group.anchor:"workflow-"+w.fid()+"-"+w.run()?.id})}/></If>
   </View>
   <If when={full()}><Body value={p.st.input||""}/></If>
   <If when={p.st.queue}><Body value={"正在等候写入 · "+p.st.queue}/></If>
   <If when={p.st.progress?.label}><ExecutionEvidence label={p.st.progress?.label||""} summary={progressLabel(p.st.progress?.label||"")}/></If>
   <If when={p.st.progress?.text}><Body value={p.st.progress?.text||""} lines={8}/></If>
   <If when={p.st.output}>
     <If when={p.st.state==="failed"} else={<TextView markdown={p.st.output||""} selectable links="report" options={{html:false,images:false,links:false,preserveLineBreaks:true}}
      onSelectionChange={e=>{if(e.text&&!e.dragging)c.selection("flow-"+w.fid()+"-"+w.run()?.id+"-"+w.selection(),p.st.title+" · 工作流 #"+w.fid()+" v"+p.st.version+" 运行 #"+w.run()?.id,e.text,undefined,w.fid())}}
      styles={{root:{...text(13),lineHeight:20},paragraph:{...text(13),lineHeight:20}}}/>}><FailureDetail error={p.st.output||""}/></If>
   </If>
   <Each of={p.st.evidence||[]} key="index">{(e,i)=>
     <View style={{padding:9,gap:6,borderRadius:8,backgroundColor:t().fill}}>
       <View style={{...row,gap:6}}>
         <View style={{flex:1}}>
           <If when={e().kind==="diff"} else={<ExecutionEvidence label={e().label} body={e().body} retried={retried().has(i())} ok={!!e().ok} status={e().ok?"已完成":"未成功"}/>}>
             <Text style={{...muted(12,550),numberOfLines:1}}>{e().label}</Text>
           </If>
         </View>
         <Tool label="引用" action={()=>c.attach(e().label,e().body)}/>
       </View>
       <If when={e().kind==="diff"}><Button id={"node-diff-"+i()} label="查看差异" icon="file_diff" action={()=>c.openPatch(i())}/></If>
     </View>
   }</Each>
   <If when={p.st.group}>{g=><RoundView c={c} g={g()} inbox/>}</If>
 </View>;
}
function Timeline(p:Props){
 const {c}=p,w=c.wf,open=signal(0);
 const actions:Record<string,string>={pause:"暂停调度",resume:"继续调度",stop:"停止运行",retry:"重试步骤",reply:"人工决定",consult:"追问",apply:"应用新版本"};
 return <View style={{gap:12}}>
   <Text style={text(14,600)}>版本与运行</Text>
   <View style={{...row,gap:5,flexWrap:"wrap"}}>
     <Each of={w.current()?.versions||[]} key="index">{(g,i)=>
       <Tool label={"第 "+(i()+1)+" 版"} on={w.number()===i()+1} action={()=>{w.version.set(i()+1);w.selection.set("");w.tab.set("map")}}/>
     }</Each>
   </View>
   <Each of={w.current()?.runs.slice().reverse()||[]} key={r=>r.id}>{r=>
     <View style={{...row,gap:7}}>
       <Text style={{...text(13,500),flex:1}}>第 {r().id} 次 · 第 {r().version} 版 · {phases[r().state]}</Text>
       <Tool label="查看运行" action={()=>{w.version.set(r().version);w.runId.set(r().id);w.selection.set("");w.tab.set("map")}}/>
     </View>
   }</Each>
   <Each of={w.current()?.events||[]} key={v=>v.id}>{v=>
     <View style={{gap:6}}>
       <View focusVisibleStyle={ring(true)} role="button" onPress={()=>open.set(open()===v().id?0:v().id)} style={{...row,gap:6}}>
         <Icon name={open()===v().id?"chevron_down":"chevron_right"} size={13}/>
         <Text style={{...muted(12),flex:1}}>运行 {v().run} · V{v().version} · {v().detail.title||v().node||"工作流"} · {actions[v().detail.action||""]||phase(v().detail)}</Text>
         <Text style={muted(11)}>#{v().id}</Text>
       </View>
       <If when={open()===v().id}>
         <Text style={muted(12)}>{new Date(v().at*1000).toLocaleString()}</Text>
         <Body value={[v().detail.input,v().detail.output,v().detail.pass==null?"":v().detail.pass?"通过":"未通过",v().detail.text,...(v().detail.evidence||[]).map(e=>e.body)].filter(Boolean).join("\n")||actions[v().detail.action||""]||phase(v().detail)}/>
       </If>
     </View>
   }</Each>
 </View>;
}
function Impact(p:Props){
 const {c}=p,w=c.wf,info=()=>w.preview()!;
 return <If when={w.preview()}>{data=>
   <View style={{gap:11}}>
     <StateLine icon="workflow" title={"运行计划 · V"+data().preview.from+" → V"+data().preview.to}
       tone={data().preview.grants.length?"waiting":"active"} detail={data().preview.affected.length+" 个节点受影响 · "+data().preview.writes.length+" 项已有修改 · "+data().preview.grants.length+" 项权限需重审"}/>
     <If when={data().rev!==w.current()?.rev}><StateLine tone="waiting" icon="circle_alert" title="工作流已更新，请刷新预览后再应用"/></If>
     <Text style={muted(12)}>仅切换本次运行的计划，保留已有文件修改。未受影响的分支继续。</Text>
     <Text style={text(13,550)}>受影响的节点</Text>
     <Each of={data().preview.affected} key="index">{n=><Body value={n().title+" · "+(n().removed?"移除":phases[n().before]||"待开始")}/>}</Each>
     <If when={!data().preview.affected.length}><Body value="仅显示变化，无需重跑步骤。"/></If>
     <Text style={text(13,550)}>已完成的修改</Text>
     <If when={!data().preview.writes.length}><Body value="尚无文件修改"/></If>
     <Each of={data().preview.writes} key="index">{d=><View style={{gap:5}}><Text style={muted(11)}>{d().node} · {d().slot==null?"当前目录":"副本 "+letter(d().slot!)}</Text><Body value={d().body}/></View>}</Each>
     <Text style={text(13,550)}>需重新申请的权限</Text>
     <If when={!data().preview.grants.length}><Body value="没有需要重新申请的权限"/></If>
     <Each of={data().preview.grants} key="index">{n=><Body value={[n().title,kinds[n().kind],n().command].filter(Boolean).join(" · ")}/>}</Each>
     <View style={{...row,gap:6,flexWrap:"wrap"}}>
       <Button label="取消" action={()=>w.tab.set("map")}/>
       <Button label="刷新预览" action={()=>c.workflow("preview",{},r=>w.preview.set(r))}/>
       <Button label="确认应用" id="flow-apply" disabled={c.pending()||info().rev!==w.current()?.rev} primary action={()=>c.workflow("apply",{preview:info().preview,rev:info().rev},()=>{w.version.set(0);w.tab.set("map");w.selection.set("")})}/>
     </View>
   </View>
 }</If>;
}
function Library(p:Props){
 const {c}=p,w=c.wf,title=signal("");
 function use(g:Graph){
    if(w.draft()&&w.fid()===0){c.error.set("请先保存或放弃当前草稿");return;}
    c.openFlow(0);w.change(cleanGraph(g));w.tab.set("map");
 }
 return <View style={{gap:13}}>
   <Text style={text(14,600)}>工作流模板</Text>
   <Body value="仅保留结构、条件和参数位。使用时重新填写任务、命令和执行者，审批按本次操作申请。"/>
   <If when={w.number()&&!w.draft()}>
     <Field value={title()} id="template-name" set={x=>title.set(x)} hint="输入通用模板名称…"/>
     <Button id="save-template" label={"将第 "+w.number()+" 版存为模板"} disabled={!title().trim()} action={()=>c.workflow("template",{version:w.number(),title:title()},()=>title.set(""))}/>
   </If>
   <Each of={c.data().work.templates} key={g=>g.id}>{g=>
     <View style={{...card(),...row}}>
       <Text style={{...text(13,550),flex:1}}>{g().title} · {g().graph.nodes.length} 步</Text>
       <Button id={"use-"+g().id} label="使用" action={()=>use(g().graph)}/>
     </View>
   }</Each>
   <If when={!c.data().work.templates.length}><Text style={muted(13)}>还没有模板。先保存工作流，再来这里复用。</Text></If>
 </View>;
}
function Proposal(p:Props){
 const {c}=p,w=c.wf;
 const before=computed(()=>cleanGraph(w.current()?.versions.at(-1)||emptyGraph()));
 return <If when={w.current()?.proposal}>{g=>
   <View style={{gap:9}}>
     <Text style={text(14,600)}>拟议修改 · {String(g().title||"待调整")}</Text>
     <Each of={diff(before(),cleanGraph(g()))}>{d=><Body value={d()}/>}</Each>
     <Each of={cleanGraph(g()).nodes} key="index">{n=><Body value={n().title+" · "+actor(n().harness)+"\n"+n().prompt}/>}</Each>
     <View style={{...row,gap:7}}>
       <Button label="放弃建议" action={()=>c.workflow("drop",{},()=>w.tab.set("map"))}/>
       <Button label="在画布中编辑" primary id="edit-proposal" disabled={!!w.draft()} action={()=>{w.version.set(0);w.change(cleanGraph(g()));w.tab.set("map")}}/>
     </View>
   </View>
 }</If>;
}

function Controls(p:Props){
 const {c}=p,w=c.wf,r=w.run;
 const status=signal(""),stopping=signal(false);
 const next=()=>w.current()?.versions.length||0;
 const saving=()=>c.workflow("save",{graph:w.graph(),base:w.base()},()=>status.set(""));
 return <View style={{gap:6,paddingHorizontal:13,paddingBottom:8,borderBottomWidth:1,borderColor:t().line}}>
    <View style={{...row,gap:4,flexWrap:"wrap"}}>
      <Tool label="画布" on={w.tab()==="map"} action={()=>w.tab.set("map")}/>
      <Tool label="步骤" on={w.tab()==="nodes"} action={()=>w.tab.set("nodes")}/>
      <Tool id="history-flow" label="历史" on={w.tab()==="history"} action={()=>w.tab.set("history")}/>
      <Tool id="flow-templates" label="模板" on={w.tab()==="templates"} action={()=>w.tab.set("templates")}/>
      <View style={{flex:1}}/>
      <If when={w.current()?.planning} else={<Tool id="edit-flow" label={w.fid()?"对话改图":"描述目标"} action={()=>c.planWith(w.fid())}/>}>
        <Tool label="停止拟图" action={()=>c.workflow("cancelPlan",{turn:w.current()?.planning?.turn})}/>
      </If>
    </View>
    <If when={w.current()?.error}><FailureDetail error={w.current()?.error||""}/></If>
    <If when={w.current()?.proposal}><Button id="see-proposal" label="查看拟议修改" action={()=>w.tab.set("proposal")}/></If>
    <If when={w.draft()}>
      <If when={live(r())}><StateLine tone="active" icon="workflow" title={"运行中 · V"+r()?.version+"　正在编辑下一版"} detail="保存后当前运行继续使用原版本，可再预览并应用变更。"/></If>
      <Field id="flow-title" hint="工作流名称" value={w.graph().title} set={title=>w.change({...w.graph(),title})}/>
      <View style={{...row,gap:4,flexWrap:"wrap"}}>
        <Tool label="放弃修改" action={()=>{w.clear();status.set("")}}/>
        <Button label="校验" action={()=>c.workflow("validate",{graph:w.graph()},()=>status.set("校验通过"))}/>
        <View style={{flex:1}}/><Text style={muted(11)}>{status()}</Text>
        <Button id="flow-save" primary label={w.base()?"保存为下一版":"保存工作流"} disabled={c.pending()} action={saving}/>
      </View>
    </If>
    <If when={!w.draft()&&next()>0}>
      <View style={{...row,gap:5,flexWrap:"wrap"}}>
        <Text style={muted(12,550)}>查看 V{w.number()}{r()?"  ·  运行 #"+r()?.id+" / V"+r()?.version+" · "+phases[r()!.state]:""}</Text>
        <View style={{flex:1}}/>
        <If when={!live(r())}><Button id="flow-policy" label={c.policy()?.continuous?"自主执行":"运行设置"} action={()=>{c.maximized.set(false);c.missionOpen.set(true)}}/></If>
        <If when={live(r())} else={<Button id="flow-start" primary label={r()?"再次运行":"运行"} disabled={c.pending()||w.number()!==next()} action={()=>c.workflow("run")}/>}>
          <If when={next()>(r()?.version||0)}><Button id="flow-preview" label="立即应用…" action={()=>c.workflow("preview",{},v=>{w.preview.set(v);w.tab.set("impact")})}/></If>
          <Button id="flow-pause" label={r()?.state==="paused"?"继续":"暂停"} action={()=>c.workflow(r()?.state==="paused"?"resume":"pause")}/>
          <Tool label={stopping()?"确认停止":"停止"} id="flow-stop" action={()=>{if(!stopping()){stopping.set(true);return;}c.workflow("stop",{},()=>stopping.set(false))}}/>
          <If when={stopping()}><Tool label="取消" action={()=>stopping.set(false)}/></If>
        </If>
      </View>
    </If>
 </View>;
}

export function FlowPanel(p:Props){
 const {c}=p,w=c.wf,editing=signal("");
 const nodeKey=()=>[w.fid(),w.number(),w.selection()].join("/");
 function graphs(){
   return [...w.items().map(f=>({label:f.title+" · "+f.id,checked:f.id===w.fid(),onSelect:()=>c.openFlow(f.id)})),{label:"新工作流",onSelect:()=>c.openFlow(0)}];
 }
 return <View style={{flex:1,minHeight:0,flexDirection:"row",backgroundColor:t().paper}} testID="flow-board">
   <View style={{flex:1,minWidth:0}}>
     <View style={{...row,height:40,gap:6,paddingHorizontal:15}}>
       <Selector id="select-workflow" plain wide label={w.current()?.title||"工作流"} options={graphs}/>
       <IconButton id="new-flow" label="新工作流" icon="plus" action={()=>c.planWith(0)}/>

     </View>
     <Controls c={c}/>
     <If when={w.tab()==="map"}>
       <If when={w.graph().nodes.length} else={
         <View style={{...center,flex:1,padding:24,gap:14}}>
           <Icon name="git_branch" size={29} color={t().blue}/>
           <Text style={text(16,570)}>{w.current()?.planning?"正在拟定工作流…":"从一个目标开始"}</Text>
           <Text style={{...muted(13),textAlign:"center",lineHeight:21}}>在左侧描述分工和完成条件，或手动添加第一步。</Text>
           <If when={!w.current()?.planning}><View style={{...row,gap:7,flexWrap:"wrap"}}>
             <Button id="first-node" label="添加步骤" action={()=>w.add("","第一步",c.target())}/>
             <Button primary label="用对话规划" action={()=>c.planWith(w.fid())}/>
           </View></If>
         </View>}>
          <GraphCanvas c={c}/>
       </If>
       <If when={w.node()}>{n=>
         <View style={{maxHeight:"48%",borderTopWidth:1,borderColor:t().border}}>
           <View style={{...row,gap:6,paddingHorizontal:14,paddingVertical:5}}>
             <Text style={{...text(13,600),flex:1,numberOfLines:1}}>{n().id} · {n().title}</Text>
             <If when={!w.draft()}><Tool id="edit-node" label={editing()===nodeKey()?"完成":"编辑下一版"} action={()=>editing.set(editing()===nodeKey()?"":nodeKey())}/></If>
             <IconButton label="收起详情" icon="x" id="close-step" action={()=>w.selection.set("")}/>
           </View>
           <Scroll style={{flexShrink:1}} contentStyle={{paddingHorizontal:16,paddingBottom:22,gap:11}}>
             <If when={w.step()}>{st=><Evidence c={c} st={st()}/>}</If>
             <If when={w.draft()||editing()===nodeKey()} else={<Body value={n().prompt} lines={4}/>}>
               <Inspector c={c} n={n()}/>
             </If>
           </Scroll>
         </View>
       }</If>
     </If>
     <If when={w.tab()!=="map"}>
       <Scroll style={{flex:1}} contentStyle={{padding:18,gap:13}}>
          <If when={w.tab()==="impact"}><Impact c={c}/></If>
          <If when={w.tab()==="templates"}><Library c={c}/></If>
          <If when={w.tab()==="history"}><Timeline c={c}/></If>
          <If when={w.tab()==="proposal"}><Proposal c={c}/></If>
          <If when={w.tab()==="nodes"}>
            <Each of={w.graph().nodes} key={n=>n.id}>{n=>
              <View focusVisibleStyle={ring(true)} role="button" style={{...row,gap:6,paddingVertical:9}} onPress={()=>{w.selection.set(n().id);w.tab.set("map")}}>
                <Icon name="activity" color={tone(w.stateOf(n().id))}/>
                <Text style={{...text(13,500),flex:1}}>{n().title} · {kinds[n().kind]}</Text>
                <Text style={muted(12)}>{phase(w.stateOf(n().id))}</Text><Icon name="chevron_right" size={13}/>
              </View>
            }</Each>
            <Button label="添加步骤" action={()=>w.add("","新步骤",c.target())}/>
          </If>
       </Scroll>
     </If>
   </View>
 </View>;
}
