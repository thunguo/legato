import { Card, Checkbox, Button as ActionButton, Textarea } from "nsh-longbridge";
import { actionLayout } from "./design";

import { formField, QuietButton as Link } from "./formControls";
import {DecisionPanel} from "./mission";
import {PageHeading,StateLine} from "./surfaces";
import {Budget} from "./budget";
import {Settings} from "./settings";
import {ReviewSettings} from "./review";
import { View, Text, Scroll, signal, computed } from "nsh";

import {type Client,type MemoryEntry,type Scope,type InputItem,nameOf,folderName} from "./client";
import {tr} from "./i18n/index.ts";
import { Icon, Button, muted, text, row, theme as t } from "./common";
type Props={c:Client};
const title=(scope:Scope)=>scope==="workspace"?tr("工作空间记忆","Workspace Memory"):scope==="user"?tr("个人记忆","Personal Memory"):scope==="project"?tr("项目记忆","Project Memory"):scope==="instruction"?tr("项目指令","Project Instructions"):tr("会话记忆","Session Memory");
const roles:Record<string,string>={user:"用户",guidance:"运行中补充",assistant:"回复",tool:"工具",answer:"回答",question:"问题",excerpt:"早期摘录",workflow:"工作流",progress:"进度",instruction:"项目指令",project:"项目记忆",session:"会话记忆"};
const size=(n:number)=>n<1024?n+" B":(n/1024).toFixed(1)+" KiB";
function CopyText(p:{body:string;small?:boolean;lines?:number}){
 return <View selectable><Text style={{...text(p.small?12:14,400,p.small?t().muted:t().copy),lineHeight:p.small?18:22,numberOfLines:p.lines}}>{p.body}</Text></View>;
}
function Section(p:{label:string}){
 return <Text style={{...muted(12,550),marginTop:10,marginBottom:3}}>{p.label}</Text>;
}
function Editor(p:Props&{scope:Scope;entry?:MemoryEntry;done:()=>void;seed?:string;seq?:number}){
 const value=signal(p.entry?.body||p.seed||"");
 const rev=p.entry?.rev;
 const save=()=>p.c.memory(p.entry?"edit":"add",{scope:p.scope,body:value(),id:p.entry?.id,rev,seq:p.seq},p.done);
 return <View style={{gap:9}}>
   <Textarea accessibilityLabel={p.scope==="instruction"?"写下所有执行者都应遵守的项目规则…":"记录一条可重复使用的信息…"} autoFocus testID="memory-body" value={value()} submitBehavior="newline" placeholder={p.scope==="instruction"?"写下所有执行者都应遵守的项目规则…":"记录一条可重复使用的信息…"}
     style={formField(p.scope==="instruction"?148:86,true)}
     onChange={e=>value.set(e.value)}/>
   <View style={{...row,gap:6,flexWrap:"wrap"}}>
     <Text style={{...muted(12),flex:1}}>{p.scope==="user"?p.entry?.state==="pending"?"保存后仍待确认":"适用于所有项目":p.scope==="session"?"仅用于此会话":p.scope==="workspace"?"仅用于当前工作空间":"仅用于此项目"}</Text>
     <Link compact label="取消" action={p.done}/>
     <Button primary id="memory-save" label="保存" action={save} disabled={!value().trim()||p.c.pending()}/>
   </View>
 </View>;
}
function Origin(p:Props&{m:MemoryEntry}){
 const {c}=p;
 return <View style={{gap:5}}>
   <If when={p.m.source.quote}><CopyText small body={"原文 · "+p.m.source.quote}/></If>
   <View style={{...row,flexWrap:"wrap",gap:5}}>
     <Text style={muted(11)}>{p.m.source.manual?"手动记录":p.m.source.extractor?nameOf(p.m.source.extractor)+" 提取":"自动提取"}{p.m.source.edited?" · 已编辑":""} · V{p.m.rev}</Text>
     <If when={p.m.source.session}><Link compact label={p.m.source.automation?"自动化 #"+p.m.source.automation+" · 来源会话 #"+p.m.source.session:"来源会话 #"+p.m.source.session+" · 第 "+p.m.source.turn+" 轮"} action={()=>c.switchTo(p.m.source.session!)}/></If>
   </View>
 </View>;
}
export function PendingMemory(p:Props&{m:MemoryEntry}){
 const {c}=p;
 const act=(action:string)=>c.memory(action,{session:0,cwd:p.m.root,id:p.m.id,rev:p.m.rev});
 return <Card style={{gap:12,padding:16}} testID={"pending-note-"+p.m.id}>
   <View style={{...row,gap:8}}><Icon name="layers" color={t().primary}/>
     <Text style={text(14,600)}>{p.m.scope==="user"?"将这条偏好用于所有项目？":"将这条有冲突的记忆加入项目？"}</Text>
   </View>
   <If when={p.m.root}><CopyText small body={p.m.root!}/></If>
   <CopyText body={p.m.body}/><Origin c={c} m={p.m}/>
   <CopyText small body={p.m.scope==="user"?"只使用这条偏好，来源项目的原文与文件不会随之转交。":"已有项目指令仍然保留。请对照原要求后决定。"}/>
   <View style={{...row,gap:7,justifyContent:"flex-end",flexWrap:"wrap"}}>
     <Button label="不采用" action={()=>act("remove")}/>
     <Button id={"approve-memory-"+p.m.id} primary label={p.m.scope==="user"?"确认跨项目使用":"确认加入"} action={()=>act("approve")}/>
   </View>
 </Card>;
}
function Entry(p:Props&{m:MemoryEntry}){
 const {c}=p,edit=signal(false),more=signal(false),remove=signal(false);
 const act=(action:string)=>c.memory(action,{id:p.m.id,rev:p.m.rev},()=>remove.set(false));
 return <View testID={"memory-"+p.m.id} style={{gap:6,paddingVertical:12,borderBottomWidth:1,borderColor:t().line}}>
   <If when={edit()} else={<View style={{gap:4}}>
     <If when={p.m.state==="pending"}><StateLine tone="waiting" icon="circle_help" title={p.m.scope==="user"?"待确认 · 尚未跨项目使用":"与已有规则冲突 · 待确认"}/></If>
     <CopyText body={p.m.body} lines={more()?undefined:5}/>
     <If when={p.m.scope==="user"&&p.m.state==="active"&&c.desk().places.length>1}>
       <View style={{...row,flexWrap:"wrap",gap:4}}>
        <Text style={muted(12)}>共享到</Text>
        <Each of={c.desk().places.filter(x=>x.id!==c.desk().id)} key={x=>x.id}>{x=>
         <Checkbox testID={"share-"+p.m.id+"-"+x().id} checked={!!p.m.shared?.includes(x().id)}
           onChange={e=>c.deskAction("share",{memory:p.m.id,rev:p.m.rev,spaces:e.checked?[...(p.m.shared||[]),x().id]:(p.m.shared||[]).filter(i=>i!==x().id)},()=>void c.readLibrary())}>{x().name}</Checkbox>
        }</Each>
       </View>
       <Text style={muted(11)}>更改对后续派发生效，已发出的原文仍在历史中。</Text>
     </If>
     <If when={more()}><Origin c={c} m={p.m}/></If>
     <View style={{...row,gap:3,flexWrap:"wrap"}}>
       <Link compact id={"origin-"+p.m.id} label={more()?"收起详情":p.m.state==="deleted"?"已移除":p.m.source.extractor?nameOf(p.m.source.extractor)+" · 来源":"详情 · V"+p.m.rev} action={()=>more.set(!more())}/>
       <View style={{flex:1}}/>
       <If when={p.m.state!=="deleted"}>
         <If when={p.m.state==="pending"}><Button primary id={"approve-memory-"+p.m.id} label={p.m.scope==="user"?"确认跨项目使用":"确认加入"} action={()=>act("approve")}/></If>
         <Link compact label="编辑" id={"edit-memory-"+p.m.id} action={()=>edit.set(true)}/>
         <Link compact label={remove()?"确认移除":"移除"} id={"remove-memory-"+p.m.id} action={()=>remove()?act("remove"):remove.set(true)}/>
         <If when={remove()}><Link compact label="取消" action={()=>remove.set(false)}/></If>
       </If>
       <If when={p.m.undo}><Link compact id={"undo-"+p.m.id} label={p.m.state==="deleted"?"恢复":"撤销"} action={()=>act("undo")}/></If>
     </View>
   </View>}>
    <Editor c={c} scope={p.m.scope} entry={p.m} done={()=>edit.set(false)}/>
   </If>
 </View>;
}
function List(p:Props&{scope:Scope}){
 const {c}=p,adding=signal(false),trash=signal(false);
 const notes=computed(()=>c.library().entries.filter(m=>m.scope===p.scope));
 const current=computed(()=>notes().filter(m=>m.state!=="deleted"));
 const removed=computed(()=>notes().filter(m=>m.state==="deleted"));
 return <View style={{gap:6}}>
    <View style={{...row,gap:5,flexWrap:"wrap"}}>
      <Text style={{...text(14,600),flex:1}}>{title(p.scope)}</Text>
      <If when={!adding()&&(p.scope!=="instruction"||!current().length)}>
        <Button icon="plus" label={p.scope==="instruction"?tr("编写指令","Write Instructions"):tr("添加","Add")} id={"new-"+p.scope} action={()=>adding.set(true)}/>
      </If>
    </View>
    <If when={adding()}><Editor c={c} scope={p.scope} done={()=>adding.set(false)}/></If>
    <If when={!current().length&&!adding()}>
      <CopyText small body={p.scope==="user"?"可添加语言或工作习惯。从会话提取的个人偏好，确认后才会用于其他项目。":p.scope==="instruction"?"为本项目的所有 Harness 指定共同规则。原生文件保持原样。":p.scope==="workspace"?"例如，团队的报告格式或发布要求。":p.scope==="session"?"在这里固定本次任务的约束与决定。":"记录架构、测试路径和长期约束，让新会话也能使用。"}/>
    </If>
    <Each of={current()} key={m=>m.id}>{m=><Entry c={c} m={m()}/>}</Each>
    <If when={removed().length}>
      <View style={row}><Link compact label={(trash()?"收起已移除":"已移除")+" · "+removed().length} action={()=>trash.set(!trash())}/></View>
      <If when={trash()}><Each of={removed()} key={m=>m.id}>{m=><Entry c={c} m={m()}/>}</Each></If>
    </If>
 </View>;
}
function Policy(p:Props){
 const {c}=p,proposed=signal<string|null>(null);
 return <View style={{gap:9}}>
   <Text style={text(14,600)}>自动提取</Text>
   <CopyText small body="选择后，每轮普通对话完成时会额外调用一次所选 Harness，读取本轮用户正文和已有项目规则，可能消耗额度。项目记忆可自动保存，个人偏好须确认。"/>
   <View style={{...row,gap:4,flexWrap:"wrap"}}>
    <Link compact label="关闭" on={!c.library().policy} action={()=>{proposed.set(null);c.memory("policy",{harness:""})}}/>
    <Each of={c.agents()}>{h=>
     <Link compact id={"policy-"+h()} label={nameOf(h())} on={c.library().policy===h()} action={()=>proposed.set(h())}/>
    }</Each>
    <If when={proposed()}>{h=><Button primary id="confirm-policy" label={"启用 "+nameOf(h())} disabled={!!c.unavailable(h())}
        action={()=>c.memory("policy",{harness:h()},()=>proposed.set(null))}/>}</If>
   </View>
   <If when={proposed()&&c.unavailable(proposed()!)}><CopyText small body={c.unavailable(proposed()!)}/></If>
 </View>;
}
import {ProjectRules} from "./dispatch";
export function MemoryPage(p:Props){
 const {c}=p;
 const tab=signal(c.projectTabs.get(c.projectRoot())||"概览");
 const settings=["项目指令","记忆","执行规范","持续审查"];
 const pickTab=(v:string)=>{tab.set(v);c.projectTabs.set(c.projectRoot(),v)};
 // App keys the two views separately, so the project page keeps its own tabs.
 if(c.page()==="personal")return <Settings c={c}>
  <View style={{gap:18}}>
   <PageHeading title={tr("规则与记忆","Rules & Memory")}/>
   <List c={c} scope="user"/>
   <Text style={{...muted(12),lineHeight:18}}>{tr("跨项目共享偏好时，来源对话和文件仍留在原项目。","When sharing preferences across projects, source chats and files remain in their original workspace.")}</Text>
   <View style={{height:1,backgroundColor:t().line}}/>
   <List c={c} scope="workspace"/>
   <Text style={{...muted(12),lineHeight:18}}>{tr("仅在「"+c.here()+"」内使用，包括无项目会话。","Applies only inside \""+c.here()+"\", including standalone chats.")}</Text>
  </View>
 </Settings>;
 const sessions=computed(()=>c.data().sessions.filter(s=>s.cwd===c.projectRoot()&&!s.archived));
 const open=signal("");
 return <Scroll style={{flex:1}} contentStyle={{padding:32,paddingTop:20}}>
  <View style={{width:"100%",maxWidth:700,alignSelf:"center",gap:20}}>
     <View style={{gap:19}}>
       <View style={{...row,gap:10}}>
         <Icon name="folder_open" size={23} color={t().copy}/>
         <Text style={{...text(24,620),flex:1,numberOfLines:1}}>{folderName(c.projectRoot())}</Text>
         <Button id="chat-here" label="新会话" icon="square_pen" action={()=>c.switchTo(0,c.projectRoot())}/>
       </View>
       <CopyText small body={c.projectRoot()}/>
       <View style={{...row,gap:4,flexWrap:"wrap",borderBottomWidth:1,borderColor:t().line,paddingBottom:10}}>
        <Each of={["概览","会话",...(c.library().flows.length||tab()==="工作流"?["工作流"]:[]),"项目设置"]}>{v=>
          <Link compact id={"project-"+v()} label={v()} on={v()==="项目设置"?settings.includes(tab()):tab()===v()} action={()=>pickTab(v()==="项目设置"?"项目指令":v())}/>
        }</Each>
       </View>
       <If when={settings.includes(tab())}>
        <View style={{...row,gap:4,flexWrap:"wrap"}}>
         <Each of={settings}>{v=><Link compact id={"project-"+v()} label={v()==="执行规范"?"执行默认值":v()} on={tab()===v()} action={()=>pickTab(v())}/>}</Each>
        </View>
       </If>
       <If when={tab()==="执行规范"}><ProjectRules c={c} session={sessions()[0]?.session||0}/></If>
       <If when={tab()==="概览"||tab()==="会话"}>
        <View style={{gap:5}}>
         <Section label={tab()==="概览"?"继续最近的会话":"会话 · "+sessions().length}/>
         <Each of={sessions().slice(0,tab()==="概览"?1:undefined)} key={s=>s.session}>{s=>
           <ActionButton variant="ghost" size="sm" onPress={()=>c.switchTo(s().session)}
      style={[actionLayout.row, {...row,padding:9,gap:9}]}>
            <Icon name="corner_down_right" size={14}/><Text style={{...text(14,500),flex:1,numberOfLines:1}}>{s().title}</Text><Icon name="chevron_right" size={13}/>
           </ActionButton>
         }</Each>
         <If when={!sessions().length}><CopyText small body="还没有会话，可在此项目中开始对话。"/></If>
        </View>
       </If>
       <If when={tab()==="工作流"}>
        <View style={{gap:5}}>
         <Section label={"工作流 · "+c.library().flows.length}/>
         <Each of={c.library().flows} key={f=>f.id}>{f=>
           <ActionButton variant="ghost" size="sm" onPress={()=>{c.switchTo(f().session);c.openFlow(f().id)}}
      style={[actionLayout.row, {...row,padding:9,gap:9}]}>
             <Icon name="git_branch"/><Text style={{...text(14,500),flex:1}}>{f().title}</Text>
             <Text style={muted(12)}>{f().active?"运行中":f().runs+" 次运行"}</Text><Icon name="chevron_right" size={13}/>
           </ActionButton>
         }</Each>
         <If when={!c.library().flows.length}><CopyText small body="还没有工作流。在会话中按 ⌘⇧W 打开画布。"/></If>
        </View>
       </If>
       <If when={tab()==="记忆"}><List c={c} scope="project"/><Policy c={c}/></If>
       <If when={tab()==="持续审查"}><ReviewSettings c={c}/></If>
       <If when={tab()==="项目指令"}>
         <List c={c} scope="instruction"/>
         <View style={{gap:8}}>
           <Section label="原生指令文件"/>
           <CopyText small body="只读显示根目录中的 AGENTS.md 和 CLAUDE.md。各执行者自行决定是否读取。"/>
           <Each of={c.library().native}>{f=>
            <View style={{gap:6}}>
             <ActionButton variant="ghost" size="sm" onPress={()=>open.set(open()===f().name?"":f().name)}
      style={[actionLayout.row, {...row,gap:6,paddingVertical:8}]}>
              <Icon name={open()===f().name?"chevron_down":"chevron_right"} size={13}/><Text style={text(13,550)}>{f().name}</Text>
             </ActionButton>
             <If when={open()===f().name}><CopyText body={f().body||f().error||"文件为空"}/></If>
            </View>
           }</Each>
         </View>
       </If>
     </View>
  </View>
 </Scroll>;
}

function Material(p:Props&{id:string;label:string;value:string;detail?:string;readonly?:boolean}){
 const {c}=p,expanded=signal(false);
 const used=()=>!c.excluded().includes(p.id);
 return <View style={{paddingVertical:8,borderBottomWidth:1,borderColor:t().line,gap:6}}>
   <View style={{...row,gap:4}}>
     <ActionButton variant="ghost" size="sm" testID={"detail-"+p.id} accessibilityLabel={p.label} onPress={()=>expanded.set(!expanded())}
      style={[actionLayout.row, {...row,height:30,flex:1,gap:6}]}>
       <Icon name={expanded()?"chevron_down":"chevron_right"} size={13}/>
       <Text style={{...text(13,500,used()||p.readonly?t().ink:t().muted),flex:1,numberOfLines:1}}>{p.label}</Text>
     </ActionButton>
     <If when={!p.readonly}><Link compact id={"toggle-"+p.id} label={used()?"本轮排除":"恢复使用"} on={!used()} action={()=>c.exclude(p.id)}/></If>
   </View>
   <If when={expanded()&&p.detail}><CopyText small body={p.detail||""}/></If>
   <CopyText small={!expanded()} lines={expanded()?undefined:2} body={p.value}/>
 </View>;
}
function Inputs(p:Props){
 const {c}=p;
 const latest=computed(()=>c.current()?.turns.slice().reverse().find(t=>c.owner(t.turn)===c.goalId()&&!c.excluded().includes("t:"+t.turn)&&t.state==="done"&&!t.round));
 const note=computed(()=>c.library().jobs[0]);
 const ask=signal(false),full=signal(false),manage=signal(false);
 const rounds=computed(()=>c.stream().filter(t=>c.owner(t.turn)===c.goalId()&&t.state==="done"&&(!t.round||t.round.state==="done")).slice().reverse());
 const detail=(m:InputItem)=>{
   if(m.role==="automation")return "自动化规则 · V"+m.rev+" · 启动时快照";
   if(m.flow)return "工作流 #"+m.flow+" · 节点 "+m.node+" · V"+m.rev;
   const source=c.library().entries.find(e=>e.id===m.id)?.source;
   return "V"+m.rev+" · "+(source?.extractor?nameOf(source.extractor)+" 提取 · 来源会话 #"+source.session:"手动维护");
 };
 return <View style={{gap:9}}>
    <View style={{...row,gap:7,flexWrap:"wrap"}}>
      <Icon name={c.target()} size={18}/><Text style={text(13,550)}>{c.multi()?"各实例共享材料":nameOf(c.target())}</Text>
      <View style={{flex:1}}/><Text style={muted(11)}>可用历史约 {size(c.library().bytes)}</Text>
    </View>
    <If when={c.library().compressed}><CopyText small body="完整重建时将摘录早期内容，原文仍可回看。"/></If>
    <If when={c.excluded().length}>
      <CopyText small body="本轮将使用新线程重建历史。本轮暂停自动提取。排除仅针对勾选的条目，历史消息中的相同内容需另行排除。已发内容无法撤回。"/>
      <Button label="还原本轮选择" action={()=>{c.excluded.set([]);void c.readLibrary()}}/>
    </If>
    <If when={c.materials().length}>
      <Section label="本轮附件 · 在输入框移除"/>
      <Each of={c.materials()}>{m=><Material c={c} readonly id={"file-"+m().name} label={m().name+(m().live?" · 动态，以下为选取时原文":" · 快照")} value={m().text}/>}</Each>
    </If>
    <If when={c.library().materials.length}>
       <Section label="已生效的规则与工作流结果"/>
       <Each of={c.library().materials} key={m=>m.key}>{m=>
         <Material c={c} id={m().key} label={m().title||m().role} detail={detail(m())} value={m().body}/>
       }</Each>
    </If>
    <Budget c={c}/>
    <DecisionPanel c={c}/>
    <View style={{...row,flexWrap:"wrap",gap:5}}>
      <Link compact id="context-memory" label={manage()?"收起记忆":"管理会话记忆"} action={()=>manage.update(v=>!v)}/>
      <Link compact label="个人记忆" action={()=>c.openSettings("记忆")}/>
      <If when={c.cwd()}><Link compact label="项目主页" id="context-project" action={()=>c.openProject(c.cwd()!)}/></If>
    </View>
    <If when={manage()}>
    <If when={c.sid()}><List c={c} scope="session"/></If>
    <If when={latest()}>
      <View style={{gap:6}}>
       <Section label="从最近一轮对话提取"/>
       <If when={note()}>{j=><CopyText small body={j().detail||"正在通过 "+nameOf(j().harness)+" 提取记忆…"}/>}</If>
       <If when={!note()||note()?.original!==latest()?.turn}>
         <If when={ask()} else={<Button id="extract" label={"使用 "+nameOf(c.target())+" 提取…"} action={()=>ask.set(true)}/>}>
           <CopyText small body="将最近一轮用户正文和已有项目规则发给所选 Harness，可能消耗额度。个人记忆需要确认。"/>
           <View style={{...row,gap:6}}>
            <Link compact label="取消" action={()=>ask.set(false)}/>
            <Button primary id="confirm-extract" label="确认提取" action={()=>c.memory("extract",{turn:latest()?.turn,harness:c.target()},()=>ask.set(false))}/>
           </View>
         </If>
       </If>
      </View>
    </If>
    </If>
    <If when={rounds().length}>
      <Section label={"会话历史 · "+rounds().length+" 轮"}/>
      <Each of={rounds().slice(0,full()?undefined:6)} key={v=>v.turn}>{v=>
        <View style={{gap:4}}>
        <Material c={c} id={"t:"+v().turn} label={"#"+v().turn+" · "+nameOf(v().harness)}
          value={v().messages.map(m=>(roles[m.role]||m.role)+" · "+m.body).join("\n")||v().prompt}/>
        <View style={row}><Button id={"keep-"+v().turn} label={c.current()?.kept?.includes(v().turn)?"取消固定":"固定本轮原文"} action={()=>c.toggleKeep(v().turn)}/></View>
        </View>
      }</Each>
      <If when={rounds().length>6}><Link compact label={full()?"收起":"显示全部历史"} action={()=>full.set(!full())}/></If>
    </If>
 </View>;
}
export function Inspector(p:Props){
 const {c}=p;
 return <View style={{flex:1,minHeight:0,backgroundColor:t().paper}}>
  <View style={{...row,height:36,paddingHorizontal:20}}>
    <Text style={muted(12,550)}>{c.receipt()?"当时发送的内容":"下次发送"}</Text>
  </View>
  <Scroll style={{flex:1}} contentStyle={{paddingHorizontal:20,paddingBottom:32,gap:8}}>
    <If when={c.receipt()} else={<Inputs c={c}/>}>{r=>
      <View style={{gap:8}}>
        <Text style={text(14,550)}>#{r().turn} · {nameOf(r().target)} · {r().resumed?"沿用线程":"新线程"}</Text>
        <CopyText small body={(r().state==="done"?"执行已完成。":"执行未确认。")+(r().compressed?"早期历史已摘录。":"")+"以下为 Legato 组装的本轮输入，无法核实模型内部保留情况。"}/>
        <If when={r().excluded.length}><CopyText small body={"本轮排除 · "+r().excluded.map(k=>k.replace("m:","记忆 #").replace("t:","对话 #").replace("w:","工作流记录 #")).join("、")}/></If>
        <Section label="本轮指令"/><CopyText body={r().prompt}/>
        <Section label={"本轮补入 · "+r().sent.length+" 项"}/>
        <Each of={r().sent} key="index">{(m,i)=>
          <Material readonly c={c} id={"sent-"+i()} label={m().title||((roles[m().role]||m().role)+" · "+m().harness)} value={m().body}/>
        }</Each>
        <Button label="查看下一轮" id="next-context" action={()=>c.receipt.set(null)}/>
      </View>
    }</If>
  </Scroll>
 </View>;
}

