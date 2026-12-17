import {PageHeading,StateLine} from "./surfaces";
import {View,Text,Scroll,signal,computed,effect,cleanup,windowSize} from "nsh";
import {Input} from "nsh/base";
import {Selector,projectOptions} from "./navigationMenu";
import {type Client,type Harness,type State,states,folderName,nameOf,request} from "./client";
import {type Graph,kinds} from "./flow";
import {ring,Button,Icon,IconButton,row,theme as t,text,muted,Empty} from "./common";

type Trigger="manual"|"daily"|"weekly"|"interval"|"git"|"files";
type Spec={profile?:string;includePatch?:boolean;name:string;prompt:string;harness:Harness;cwd:string;trigger:Trigger;day:number;minutes:number;time:string;watch:string;
  policy:"merge"|"each"|"skip";memory:string;carry:boolean;parallel:boolean;syncMemory:boolean;
  team:Harness[];mode:"compare"|"talk";graph?:Graph|null;commands:string[];dirs:string[];access:"read"|"ask"|"scope"};
type Rule={id:number;undoMemory?:number;rev:number;spec:Spec;enabled:number;active:number;count:number;last?:State;waiting:number;next?:number;problem?:string};
type Entry={id:number;title:string;body:string;session?:number;rule:number;seen:number;when:number};
type Cause={patch?:string;kind:string;at:number;commit?:string;stat?:string;paths?:string[];through?:number;count?:number};
type Run={session:number;rule:number;rev:number;started:number;ended?:number;state:State;flow?:number;calls?:number;tokens?:number;summary?:string;cause:Cause[]};
type Detail={spec:Spec;result:string;context:string;cause:Cause[];state:State};
export type AutomationData={rules:Rule[];notes:Entry[];login:boolean;notify:number;paused:number};
type Props={c:Client};
const perms={read:"只读",ask:"逐次审批",scope:"限定范围预授权"};
const when={daily:"每天",weekly:"每周",interval:"间隔",git:"Git 提交",files:"文件变化",manual:"仅手动"};
const day=["日","一","二","三","四","五","六"];
const policy={merge:"合并",each:"逐次排队",skip:"跳过遗漏"};
const cmds=["cargo test","cargo check","npm test","npm run build","python3 -m unittest","git status --short","git diff"];
const format=(ts?:number)=>{
 if(!ts)return "—";
 const d=new Date(ts*1000);
 const z=(x:number)=>x<10?"0"+x:String(x);
 return (d.getMonth()+1)+" 月 "+d.getDate()+" 日  "+z(d.getHours())+":"+z(d.getMinutes());
};
const timeline=(d:Spec)=>d.trigger==="daily"?"每天 "+d.time:d.trigger==="weekly"?"每周"+day[d.day]+" "+d.time:d.trigger==="interval"?"每 "+d.minutes+" 分钟":when[d.trigger];
const target=(d:Spec)=>d.graph?"工作流 · "+d.graph.nodes.length+" 个节点":d.team?.length?d.team.map(nameOf).join(" / "):d.profile||nameOf(d.harness);
const status=(r:Rule)=>r.problem?"监听异常":r.active?(r.last==="waiting"?"等待处理":r.active+" 次运行中"):!r.enabled?"已暂停":r.last?states[r.last]:"等待触发";
const triggerText=(e:Cause)=>e.kind==="git"?"提交 "+e.commit?.slice(0,9):e.kind==="files"?"文件变化 · "+e.paths?.join("、"):e.kind==="manual"?"手动运行":(e.count||1)>1?"合并 "+e.count+" 个时点":"定时运行";
const width=()=>({width:"100%",maxWidth:802,alignSelf:"center",gap:16} as const);
const line=()=>({borderBottomWidth:1,borderColor:t().line,paddingVertical:14});
const wrap={...row,flexWrap:"wrap",gap:7} as const;
const flex={flex:1,minWidth:0} as const;
const content={paddingHorizontal:28,paddingBottom:42,paddingTop:18} as const;
function Help(p:{value:string}){
 return <View selectable><Text style={{...muted(12),lineHeight:19}}>{p.value}</Text></View>;
}
function Label(p:{title:string}){
 return <Text style={text(13,600)}>{p.title}</Text>;
}
function Chip(p:{label:string;on?:boolean;id?:string;action:()=>void}){
 return <View focusVisibleStyle={ring(true)} role="button" testID={p.id} accessibilityLabel={p.label} accessibilityState={{selected:!!p.on}} onPress={()=>p.action()}
  style={{...row,borderRadius:8,paddingHorizontal:10,height:29,backgroundColor:p.on?t().faint:"transparent"}} hoverStyle={{backgroundColor:p.on?t().faint:t().hover}}>
  <Text style={text(13,p.on?570:450,p.on?t().blue:t().copy)}>{p.label}</Text>
 </View>;
}
function Toggle(p:{id:string;label:string;on:boolean;action:()=>void}){
 return <View focusVisibleStyle={ring(true)} role="button" testID={p.id} accessibilityLabel={p.label} accessibilityState={{selected:p.on}} style={{...row,gap:9,minHeight:30,paddingHorizontal:2}} onPress={()=>p.action()}>
  <View style={{width:29,height:17,borderRadius:9,padding:2,backgroundColor:p.on?"#4264df":t().border,alignItems:p.on?"flex-end":"flex-start"}}>
    <View style={{width:13,height:13,borderRadius:7,backgroundColor:"#fff"}}/>
  </View>
  <Text style={text(13,450)}>{p.label}</Text>
 </View>;
}
function Field(p:{id:string;value:string;placeholder:string;change:(s:string)=>void;height?:number}){
 return <Input testID={p.id} value={p.value} placeholder={p.placeholder} multiline={!!p.height} submitBehavior={p.height?"newline":"submit"}
  style={{...text(14),height:p.height||36,paddingHorizontal:11,paddingVertical:8,backgroundColor:t().raised,borderColor:t().border,borderWidth:1,borderRadius:10,placeholderColor:t().muted}}
  focusStyle={{borderColor:t().blue}} onChange={e=>p.change(e.value)}/>;
}
function Background(p:Props){
 const {c}=p,more=signal(false), settings=()=>c.data().automation;
 return <View style={{gap:7,paddingTop:14,borderTopWidth:1,borderColor:t().line}}>
   <View style={wrap}>
    <Icon name="laptop" size={15}/><Label title={c.data().draining?"本地服务正在停止":c.data().worker?"本地服务运行中":"本地服务已停止"}/>
    <If when={!c.data().worker}><Chip label="启动服务" action={()=>void c.act("start")}/></If>
    <View style={{flex:1}}/>
    <Chip label={more()?"收起设置":"服务设置"} action={()=>more.update(v=>!v)}/>
   </View>
   <If when={more()}><View style={wrap}>
    <Toggle id="auto-login" label="登录时启动服务" on={settings().login} action={()=>void c.act("auto",{action:"login",on:!settings().login})}/>
    <Toggle id="auto-notify" label="系统通知" on={!!settings().notify} action={()=>void c.act("auto",{action:"notify",on:!settings().notify})}/>
   </View>
   <Help value="关窗后服务继续执行。登录启动使用当前应用位置，下次登录生效。系统通知仅提示有新结果或需要处理。"/></If>
 </View>;
}
export function Notifications(p:Props){
 const {c}=p,notes=computed(()=>c.data().automation.notes);
 function open(entry:Entry){
    void request("auto",{action:"seen",id:entry.id}).then(()=>c.refresh(true)).catch(e=>c.error.set(e.message));
    if(entry.session)c.switchTo(entry.session);else c.go("automation");
 }
 return <Scroll style={flex} contentStyle={content}>
  <View style={width()}>
    <View style={wrap}><View style={{flex:1,minWidth:115}}><PageHeading title="最近通知"/></View>
     <Button label="全部标为已读" id="read-all" disabled={!notes().some(x=>!x.seen)} action={()=>void c.act("auto",{action:"seen"})}/>
    </View>
    <If when={!notes().length}><View style={{height:220}}><Empty icon="bell" title="暂无通知" detail="自动化报告和异常会保存在这里。需要你决定的事项在收件箱。"/></View></If>
    <View><Each of={notes()} key={e=>e.id}>{e=>
     <View focusVisibleStyle={ring(true)} role="button" testID={"notice-"+e().id} onPress={()=>open(e())} style={{...line(),...row,gap:13,paddingHorizontal:10}} hoverStyle={{backgroundColor:t().hover}}>
      <View style={{width:7,height:7,borderRadius:4,backgroundColor:e().seen?"transparent":t().blue}}/>
      <View style={{...flex,gap:6}}><Text style={text(14,e().seen?450:590)}>{e().title}</Text><Help value={e().body}/></View>
      <Text style={muted(12)}>{format(e().when)}</Text><Icon name="chevron_right" size={14}/>
     </View>
    }</Each></View>
    <Background c={c}/>
  </View>
 </Scroll>;
}

function RuleList(p:Props&{add:()=>void;show:(id:number)=>void}){
 const {c}=p, data=()=>c.data().automation;
 const wide=()=>windowSize().width>=950;
 return <Scroll style={flex} contentStyle={content}>
  <View style={width()}>
   <View style={{...wrap,marginBottom:4}}>
    <View style={{flex:1,minWidth:115}}><PageHeading title={data().paused?"自动化已暂停":"全部规则"}/></View>
    <If when={data().rules.length}><Button id="pause-all" disabled={c.pending()} label={data().paused?"全部恢复":"全部暂停"} action={()=>void c.act("auto",{action:data().paused?"resumeAll":"pauseAll"})}/></If>
    <Button primary icon="plus" id="auto-new" label="新建自动化" action={p.add}/>
   </View>
   <If when={data().paused}><StateLine tone="waiting" icon="timer" title="暂停期间不补跑" detail="当前任务继续，恢复后只接收新事件。"/></If>
   <If when={!data().rules.length}><View style={{gap:12,marginTop:34,marginBottom:38,maxWidth:570}}>
     <Icon name="timer" size={28} color={t().blue}/>
     <Text style={text(19,600)}>让重复的工作按时进行</Text>
     <Text style={{...text(14,400,t().copy),lineHeight:23}}>例如，每天上午九点检查昨天的提交，跟进上次审查中尚未解决的问题。</Text>
     <Help value="从会话发送 /auto 和你的要求，或手动创建规则。每次执行独立保存在运行历史中。"/>
   </View></If>
   <If when={data().rules.length}>
    <View style={{marginBottom:16}}>
     <View style={{...row,...line(),paddingHorizontal:10,gap:12}}>
      <Text style={{...muted(12),flex:1}}>名称和项目</Text>
      <If when={wide()}><Text style={{...muted(12),width:165}}>触发条件</Text></If>
      <Text style={{...muted(12),width:124}}>运行状态</Text><View style={{width:23}}/>
     </View>
     <Each of={data().rules} key={r=>r.id}>{r=>
      <View focusVisibleStyle={ring(true)} role="button" testID={"rule-"+r().id} onPress={()=>p.show(r().id)} style={{...row,...line(),gap:12,paddingHorizontal:10}} hoverStyle={{backgroundColor:t().hover}}>
        <Icon name={r().spec.graph?"git_branch":r().spec.harness} size={21}/>
        <View style={{...flex,gap:6}}>
          <Text style={{...text(15,560),numberOfLines:1}}>{r().spec.name}</Text>
          <Text style={{...muted(12),numberOfLines:1}}>{r().spec.cwd?folderName(r().spec.cwd):"独立会话"} · {wide()?target(r().spec):timeline(r().spec)}</Text>
        </View>
        <If when={wide()}><View style={{width:165,gap:6}}><Text style={text(13,450)}>{timeline(r().spec)}</Text><Text style={muted(11)}>{r().enabled&&r().next&&!data().paused?"下次 "+format(r().next):perms[r().spec.access]}</Text></View></If>
        <View style={{width:124,gap:6}}>
         <Text style={text(13,500,r().problem||r().last==="waiting"||r().last==="failed"?t().orange:r().active?t().blue:t().copy)}>{status(r())}</Text>
         <Text style={muted(11)}>{r().waiting?"后续 "+r().waiting+" 次待运行":r().count+" 次记录"}</Text>
        </View>
        <View style={{width:23}}><Icon name="chevron_right" size={15}/></View>
      </View>
     }</Each>
    </View>
   </If>
   <Background c={c}/>
  </View>
 </Scroll>;
}

function RunHistory(p:Props&{r:Rule}){
 const {c}=p, items=signal<Run[]>([]), detail=signal<Detail|null>(null), selected=signal(0);
 let version=0;
 effect(()=>{
    const id=p.r.id; p.r.count;p.r.last;p.r.active;c.data().active;
    const serial=++version;
    void request<Run[]>("auto",{action:"history",id}).then(list=>{if(version===serial)items.set(list)}).catch(e=>c.error.set(e.message));
 });
 function inspect(v:Run){
    if(selected()===v.session){selected.set(0);return}
    detail.set(null);selected.set(v.session);
    void request<Detail>("auto",{action:"detail",session:v.session}).then(info=>{if(selected()===v.session)detail.set(info)}).catch(e=>c.error.set(e.message));
 }
 return <View style={{gap:6}}>
    <Label title={"运行历史 · "+p.r.count}/>
    <If when={!items().length}><Help value="还没有执行记录。可先手动运行一次，检查材料和权限。"/></If>
    <Each of={items()} key={v=>v.session}>{v=>
      <View style={{...line(),gap:9}}>
       <View focusVisibleStyle={ring(true)} role="button" testID={"run-"+v().session} style={{...row,gap:9}} onPress={()=>inspect(v())}>
        <Icon name={selected()===v().session?"chevron_down":"chevron_right"} size={14}/>
        <View style={{...flex,gap:5}}>
         <Text style={text(14,550)}>{format(v().started)} · {states[v().state]}</Text>
         <Text style={{...muted(12),numberOfLines:1}}>V{v().rev} · {v().cause.map(triggerText).join("、")}</Text>
        </View>
        <If when={v().ended}><Text style={muted(12)}>{v().ended!-v().started} 秒 · {v().calls} 次派发 · {v().tokens==null?"用量未知":v().tokens+" tokens"}</Text></If>
       </View>
       <If when={selected()===v().session?detail():null}>{info=>
        <View style={{gap:7,paddingLeft:23}} selectable>
          <Help value={info().cause.map(x=>triggerText(x)+" · "+format(x.at)+(x.through&&x.through!==x.at?" 至 "+format(x.through):"")+(x.commit?"\n"+x.commit+"\n"+(x.stat||""):"")+(x.patch?"\n"+x.patch:"")).join("\n")}/>
          <Label title={"启动时的规则 · "+perms[info().spec.access]}/>
          <Help value={info().spec.prompt+(info().context?"\n\n"+info().context:"")}/>
          <Text style={{...text(14),lineHeight:22}}>{info().result||"等待执行结果…"}</Text>
        </View>
       }</If>
       <View style={{...wrap,paddingLeft:18}}>
        <Chip id={"continue-"+v().session} label="打开会话" action={()=>c.switchTo(v().session)}/>
        <If when={v().flow}><Chip label="打开工作流" action={()=>{c.switchTo(v().session);c.openFlow(v().flow!)}}/></If>
        <If when={v().state==="waiting"}><Chip label="前往收件箱" on action={()=>c.openInbox({session:v().session})}/></If>
       </View>
      </View>
    }</Each>
 </View>;
}

function RuleDetail(p:Props&{r:Rule;back:()=>void;edit:()=>void}){
 const {c}=p,d=()=>p.r.spec,remove=signal(false);
 const act=(action:string)=>void c.act("auto",{action,id:p.r.id,rev:p.r.rev},()=>{if(action==="remove")p.back()});
 return <Scroll style={flex} contentStyle={content}>
  <View style={width()}>
   <View style={wrap}>
    <Button icon="chevron_left" id="rules-back" label="全部规则" action={p.back}/>
    <View style={flex}/>
    <Button label="编辑" id="rule-edit" action={p.edit}/>
    <Button label={p.r.enabled?"暂停":"启用"} id="rule-toggle" action={()=>act(p.r.enabled?"pause":"resume")}/>
    <Button label="运行一次" primary id="rule-run" disabled={!!c.data().automation.paused||c.pending()} action={()=>act("run")}/>
   </View>
   <View style={{...line(),gap:10}}>
    <View style={wrap}><View style={{flex:1,minWidth:115}}><PageHeading title={d().name}/></View>
     <Text style={text(13,550,t().blue)}>{status(p.r)}{p.r.waiting?" · 后续 "+p.r.waiting+" 次待运行":""}</Text>
    </View>
    <Help value={(d().cwd||"独立会话")+"  ·  V"+p.r.rev}/>
    <Text style={{...text(14,400,t().copy),lineHeight:21}}>{d().prompt}</Text>
    <Text style={muted(13)}>{target(d())}　·　{timeline(d())}　·　{d().parallel?"允许并发":"串行"}　·　{policy[d().policy]}</Text>
    <If when={d().trigger==="git"&&d().includePatch}><Help value="已开启附带提交补丁"/></If>
    <If when={p.r.enabled&&p.r.next}><Help value={"下次运行 "+format(p.r.next)+" · 本机时间"}/></If>
    <If when={p.r.problem}><Text style={text(13,520,t().orange)}>{p.r.problem}</Text></If>
    <If when={d().graph}>{g=><Each of={g().nodes}>{node=><Help value={node().title+" · "+kinds[node().kind]+" · "+node().prompt}/>}</Each>}</If>
    <View style={wrap}>
      <Icon name="shield_check" size={15}/><Label title={perms[d().access]}/>
      <If when={d().access==="scope"}><Text style={muted()}>{[...d().dirs,...d().commands].join("、")}</Text><Chip id="revoke" label="撤销预授权" action={()=>act("revoke")}/></If>
    </View>
    <Help value={(d().carry!==false?"沿用上次有效结果":"不沿用上次结果")+(d().syncMemory?" · 允许更新项目记忆":"")+(d().memory?"\n规则记忆 · "+d().memory:"")}/>
    <If when={p.r.undoMemory}><Chip label="撤销上次规则记忆修改" action={()=>act("undoMemory")}/></If>
   </View>
   <RunHistory r={p.r} c={c}/>
   <View style={{...wrap,marginTop:15}}>
     <If when={remove()}><Help value="放弃尚未派发的事件，已保存的历史记录保留在本机。"/><Chip label="取消" action={()=>remove.set(false)}/></If>
     <Chip label={remove()?"确认移除":"移除规则"} action={()=>remove()?act("remove"):remove.set(true)}/>
   </View>
  </View>
 </Scroll>;
}
const fresh=(c:Client):Spec=>({name:"",prompt:"",harness:c.target(),trigger:"daily",time:"09:00",day:1,minutes:60,watch:"",cwd:c.cwd()||"",memory:"",carry:true,parallel:false,team:[],mode:"compare",graph:null,commands:[],dirs:[],access:"read",policy:"merge",syncMemory:false});
function Editor(p:Props&{r?:Rule;back:()=>void;done:(id:number)=>void}){
 const {c}=p,initial=p.r,base=fresh(c);
 const d=signal<Spec>(initial?{...base,...initial.spec}:{...base,prompt:c.autoSeed()||""}),busy=signal(false);
 const dirText=signal(d().dirs.join("\n")), discard=signal(false),tab=signal("任务");
 const patch=(v:Partial<Spec>)=>d.set({...d(),...v});
 const toggle=(a:string[],v:string)=>a.includes(v)?a.filter(x=>x!==v):[...a,v];
 let stopped=false, timer:number|undefined;
 cleanup(()=>{stopped=true;clearTimeout(timer)});
 async function poll(turn:number){
  if(stopped)return;
  try{
   const v=await request<{spec:Partial<Spec>;state:string;error:string}>("auto",{action:"proposal",turn});
   if(stopped)return;
   if(v.state==="queued"||v.state==="running"||v.state==="waiting"){timer=setTimeout(()=>void poll(turn),520);return;}
   if(v.state!=="done")throw new Error(v.error||"拟定未完成");
   const h=v.spec;
   if(typeof h.name!=="string"||typeof h.prompt!=="string"||!Object.keys(when).includes(h.trigger||"")||!c.choices().includes(h.harness||""))throw new Error("草稿字段不完整，请补充要求");
   if(h.graph&&!Array.isArray(h.graph.nodes))throw new Error("执行图不完整");
   if(h.graph?.nodes.some(n=>!n||typeof n.prompt!=="string"||typeof n.title!=="string"||!Array.isArray(n.deps)))throw new Error("节点信息不完整");
   const team=Array.isArray(h.team)?h.team.filter(x=>c.choices().includes(x)).slice(0,4):[];
   d.set({...base,name:h.name,prompt:h.prompt,harness:h.harness!,cwd:d().cwd,trigger:h.trigger!,time:typeof h.time==="string"?h.time:"09:00",day:Number(h.day??1),minutes:Number(h.minutes||60),watch:typeof h.watch==="string"?h.watch:"",policy:h.trigger==="git"?"each":"merge",graph:h.graph||null,team:team.length>=2?team:[]});
   dirText.set("");busy.set(false);tab.set("任务");
  }catch(e){if(!stopped){busy.set(false);c.error.set((e as Error).message)}}
 }
 function plan(){
   void c.act("auto",{action:"plan",text:d().prompt,cwd:d().cwd,harness:d().harness},v=>{busy.set(true);void poll(v.turn)});
 }
 function save(enabled:boolean){
   const spec={...d(),dirs:dirText().split(/[\n,，]/).map(v=>v.trim().replace(/\/+$/,"")).filter(Boolean)};
   void c.act("auto",{action:"save",spec,enabled,id:initial?.id||0,rev:initial?.rev||0,discardQueue:discard()},v=>{c.autoSeed.set(null);p.done(v.id)});
 }
 function folders(){
    return [{label:"独立会话",checked:!d().cwd,onSelect:()=>patch({cwd:"",access:"read",syncMemory:false,graph:null})},
      ...projectOptions(c.projects(),d().cwd,cwd=>patch({cwd,access:"read",graph:null})),
      {label:"打开文件夹…",onSelect:()=>void c.act("pickFolder",{},v=>{if(v)patch({cwd:v,access:"read",graph:null})})}];
 }
 const disabled=()=>busy()||c.pending()||!d().name.trim()||!d().prompt.trim();
 const graphs=computed(()=>c.data().work.items.filter(f=>f.versions.length&&d().cwd===(c.cwd()||"")));
 return <Scroll style={flex} contentStyle={content}>
  <View style={{...width(),maxWidth:698}}>
    <View style={wrap}>
     <View style={{flex:1,minWidth:115}}><PageHeading title={initial?"编辑自动化":"新建自动化"}/></View>
     <Chip id="rule-cancel" label="取消" action={p.back}/>
     <Button label={initial?"保存并暂停":"保存草稿"} id="rule-save" disabled={disabled()} action={()=>save(false)}/>
     <Button label="保存并启用" id="rule-enable" disabled={disabled()} primary action={()=>save(true)}/>
    </View>
    <View style={{...wrap,...line()}}>
     <Each of={["任务","触发条件","记忆与权限"]}>{key=><Chip id={"config-"+key()} label={key()} on={tab()===key()} action={()=>tab.set(key())}/>}</Each>
    </View>
    <If when={tab()==="任务"}>
     <View style={{gap:9}}>
      <Label title="任务描述"/>
      <Field id="auto-prompt" height={90} value={d().prompt} placeholder="每天九点用 Codex 审查代码变更，跟进昨天的问题…" change={v=>patch({prompt:v})}/>
      <View style={wrap}>
       <Each of={c.choices()}>{h=><Chip label={nameOf(h())} id={"auto-"+h()} on={h()===d().harness} action={()=>patch({harness:h(),profile:""})}/>}</Each>
       <View style={flex}/>
       <Button id="rule-plan" label={busy()?"正在拟定…":"用 "+nameOf(d().harness)+" 拟定规则"} disabled={busy()||c.pending()||!d().prompt.trim()} action={plan}/>
      </View>
      <If when={!d().team?.length&&!d().graph&&d().cwd===(c.cwd()||"")&&c.profiles().length}>
       <View style={wrap}>
        <Each of={c.profiles()}>{v=><Chip label={v().name} on={d().profile===v().name} action={()=>patch({profile:d().profile===v().name?"":v().name,harness:v().target})}/>}</Each>
       </View>
      </If>
      <Help value="拟定会调用所选执行者，可能消耗额度。新草稿默认只读，核对任务、触发条件和权限后再启用。"/>
      <Label title="名称"/>
      <Field id="auto-name" value={d().name} placeholder="每日代码审查" change={v=>patch({name:v})}/>
      <View style={wrap}><Label title="项目"/><Text style={{...muted(13),flex:1,numberOfLines:1}}>{d().cwd||"独立会话"}</Text>
       <If when={!initial}><Selector id="rule-folder" icon="folder" title="选择项目" label="选择" options={folders}/></If>
      </View>
      <Label title="执行方式"/>
      <View style={wrap}>
       <Chip label="单个执行者" on={!d().graph&&!d().team.length} action={()=>patch({team:[],graph:null})}/>
       <Each of={["compare","talk"] as const}>{key=><Chip label={key()==="talk"?"协作讨论":"并行比较"} on={!d().graph&&!!d().team.length&&d().mode===key()} action={()=>patch({mode:key(),team:d().team.length?d().team:["codex","claude"],graph:null})}/>}</Each>
       <Each of={graphs()} key={f=>f.id}>{f=><Chip label={f().title+" · V"+f().versions.length} on={d().graph?.title===f().title} action={()=>patch({team:[],graph:f().versions.at(-1)})}/>}</Each>
      </View>
      <If when={!d().graph&&d().team.length}>
       <View style={wrap}>
        <Each of={d().team} key="index">{(member,i)=><Chip on label={nameOf(member())+" ×"} action={()=>patch({team:d().team.length<=2?[]:d().team.filter((_,k)=>k!==i())})}/>}</Each>
        <If when={d().team.length<4}><Each of={c.choices()}>{h=><Button label={"+ "+nameOf(h())} action={()=>patch({team:[...d().team,h()]})}/>}</Each></If>
       </View>
      </If>
      <If when={d().graph} else={<Help value="可从已有工作流的会话创建规则，或描述多个步骤让执行者拟图。"/>}>{g=>
       <View style={{gap:8}}>
        <Label title={"工作流快照 · "+g().title}/>
        <Each of={g().nodes}>{node=>
         <View style={{gap:5}}>
          <Label title={node().title+" · "+kinds[node().kind]+(node().harness?" · "+node().harness:"")}/>
          <Help value={node().prompt+(node().command?"\n"+node().command:"")+(node().input?"\n固定引用 · "+node().input:"")}/>
         </View>
        }</Each>
       </View>
      }</If>
     </View>
    </If>
    <If when={tab()==="触发条件"}>
     <View style={{gap:10}}>
      <Label title="何时运行"/>
      <View style={wrap}>
       <Each of={Object.keys(when) as Trigger[]}>{key=><Chip id={"trigger-"+key()} label={when[key()]} on={d().trigger===key()} action={()=>patch({trigger:key(),includePatch:key()==="git"&&!!d().includePatch,policy:key()==="git"?"each":"merge"})}/>}</Each>
      </View>
      <If when={d().trigger==="weekly"}><View style={wrap}><Each of={day} key="index">{(v,i)=><Chip label={"周"+v()} on={d().day===i()} action={()=>patch({day:i()})}/>}</Each></View></If>
      <If when={d().trigger==="daily"||d().trigger==="weekly"}>
       <Label title="本机时间 · 24 小时制"/><Field id="rule-time" value={d().time} placeholder="09:00" change={v=>patch({time:v})}/>
      </If>
      <If when={d().trigger==="interval"}><Label title="每隔多少分钟"/><Field id="rule-minutes" value={d().minutes?String(d().minutes):""} placeholder="60" change={v=>patch({minutes:Number(v)})}/></If>
      <If when={d().trigger==="files"}>
       <Label title="项目中的相对目录"/><Field id="rule-watch" value={d().watch} placeholder="留空监听整个项目" change={v=>patch({watch:v})}/>
       <Help value="默认合并连续保存。不会跟进符号链接、隐藏文件或依赖和构建目录。"/>
      </If>
      <If when={d().trigger==="git"}>
       <Help value="从当前 HEAD 开始，按新提交的顺序传入哈希与变更统计。执行目录仍为当前项目。"/>
       <Toggle id="include-patch" label="附带提交补丁" on={!!d().includePatch} action={()=>patch({includePatch:!d().includePatch})}/>
       <Help value="开启后，所选执行者还会收到提交中的代码改动，可能包含已删除的内容。每次提交最多 25 个普通文件、48 KiB。"/>
      </If>
      <If when={d().trigger!=="manual"}>
       <Label title="错过时点或任务重叠时"/>
       <View style={wrap}><Each of={["merge","each","skip"] as const}>{k=><Chip label={policy[k()]} on={d().policy===k()} action={()=>patch({policy:k()})}/>}</Each></View>
      </If>
      <Toggle id="allow-parallel" label="允许同一规则并发运行" on={d().parallel} action={()=>patch({parallel:!d().parallel})}/>
      <Help value="默认等待上一轮完成，主动暂停期间不补跑。并发时最多同时运行四次，开始时固定已完成的结果。"/>
     </View>
    </If>
    <If when={tab()==="记忆与权限"}>
     <View style={{gap:10}}>
      <Label title="执行权限"/>
      <View style={wrap}><Each of={["read","ask","scope"] as const}>{key=><Chip label={perms[key()]} on={d().access===key()} id={"grant-"+key()} action={()=>patch({access:key()})}/>}</Each></View>
      <If when={d().access==="scope"}>
       <Label title="允许修改的目录 · 每行一个项目相对路径"/>
       <Field id="grant-dirs" value={dirText()} height={62} placeholder="docs" change={v=>dirText.set(v)}/>
       <Label title="允许执行的检查"/>
       <View style={wrap}><Each of={cmds}>{cmd=><Chip label={cmd()} on={d().commands.includes(cmd())} action={()=>patch({commands:toggle(d().commands,cmd())})}/>}</Each></View>
       <Help value="范围外的操作逐次申请。预授权命令在限制联网与项目写入的环境执行，仍可读取本机文件。请仅对可信项目授权。"/>
      </If>
      <Label title="规则专属记忆"/>
      <Field id="rule-memory" value={d().memory} height={78} placeholder="每次都要核对兼容性，优先跟进未解决的风险。" change={v=>patch({memory:v})}/>
      <Toggle id="carry" label="沿用上次有效结果" on={d().carry} action={()=>patch({carry:!d().carry})}/>
      <Toggle id="sync-memory" label="允许更新项目记忆" on={d().syncMemory} action={()=>patch({syncMemory:!d().syncMemory})}/>
      <Help value={"完成后额外调用 "+nameOf(d().harness)+" 提取项目事实，可能产生费用。与既有指令冲突时请你确认。"}/>
     </View>
    </If>
    <View style={{gap:7,paddingTop:12,borderTopWidth:1,borderColor:t().line}}>
     <Text style={text(13,520)}>{timeline(d())}　·　{target(d())}　·　{perms[d().access]}</Text>
     <Help value="每次执行都可能消耗账号额度。保存草稿后可以手动试跑一次。"/>
     <If when={initial?.waiting}><Toggle id="discard-old" label="保存时放弃旧版本尚未派发的触发记录" on={discard()} action={()=>discard.set(!discard())}/></If>
    </View>
  </View>
 </Scroll>;
}
export function Automation(p:Props){
 const {c}=p,selected=signal(0),editing=c.ruleEditing;
 effect(()=>{if(c.autoSeed()!==null){selected.set(0);editing.set(true)}});
 const current=computed(()=>c.data().automation.rules.find(r=>r.id===selected()));
 return <If when={editing()} else={
  <If when={current()} else={<RuleList c={c} add={()=>editing.set(true)} show={id=>selected.set(id)}/>}>{v=>
    <RuleDetail c={c} r={v()} back={()=>selected.set(0)} edit={()=>editing.set(true)}/>
  }</If>
 }>
   <Editor c={c} r={current()} back={()=>{c.autoSeed.set(null);editing.set(false)}} done={id=>{selected.set(id);editing.set(false)}}/>
 </If>;
}
