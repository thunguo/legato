import { radii, actionLayout } from "./design";
import { Checkbox, Button as ActionButton, Textarea, Input } from "nsh-longbridge";

import {StateLine} from "./surfaces";
import { View, Text, Scroll, signal, computed, untracked, cleanup, effect, type ScrollRef } from "nsh";

import {type Client,nameOf,request,states,type State,folderName} from "./client";
import {onV2Push} from "./v2Bridge";
import {Answer} from "./team";
import {Selector} from "./navigationMenu";
import { Button, Icon, IconButton, muted, row, text, theme as t } from "./common";
import {Note,field,Option} from "./deliveryControls";

type Profile={lead:string;rev:number;team:{harness:string;role:string}[]};
type Standard={id:string;title:string;rev:number;status:string;point?:number;source?:number};
type Problem={id:string;message:string;path:string;version?:number;line:number;severity:string};
type Evidence={kind:string;turn:number;harness:string;state:State;point:number;stale:boolean;oldSpec?:boolean;
  meta:{role:string;lead:string;item?:string;revision?:number;command?:string;total?:number;items:Standard[]};note?:string;
  empty?:boolean;pass?:boolean;error?:string;summary?:string;test?:{body:string;ok:boolean};reply?:string;suggestions?:string[];issues?:Problem[];batch:string;slot:number};
type History={rev:number;items:Standard[];members:number[];flags:Record<string,{state:string;turn?:number}>};
type Report={doc:History;profile:Profile;items:Standard[];jobs:Evidence[];checks:{label:string;ok:number;turn:number;point:number;stale:boolean}[]};
const labels:Record<string,string>={stale:"需复验",open:"待验证",manual:"人工确认",running:"验证中",unknown:"未能验证",failed:"验证失败",passed:"检查通过"};
const statusColor=(status:string)=>["passed","manual"].includes(status)?t().success:["failed","stale","unknown"].includes(status)?t().warning:t().muted;
const running=(j:Evidence)=>["queued","running","waiting","blocked"].includes(j.state);
const group=(jobs:Evidence[],batch:string)=>{
 const slots=new Map<number,Evidence>();
 for(const j of jobs)if(j.kind==="review"&&j.batch===batch)slots.set(j.slot,j);
 return [...slots.values()].sort((a,b)=>a.slot-b.slot);
};
const commands=["cargo test","cargo check","npm test","npm run build","python3 -m unittest"];
function Reviewer(p:{c:Client;id:string;current:string;set:(v:string)=>void}){
 return <Selector id={p.id} plain label={nameOf(p.current)} icon={p.current} options={()=>p.c.agents().map(a=>({label:nameOf(a),checked:a===p.current,onSelect:()=>p.set(a)}))}/>;
}
function Raw(p:{job:Evidence}){
 const open=signal(false);
 return <View style={{gap:5}}>
   <If when={p.job.error}><Text style={text(12,500,t().warning)}>{p.job.error}</Text></If>
   <If when={p.job.reply}>
    <ActionButton variant="ghost" size="sm" onPress={()=>open.update(v=>!v)}
      style={[actionLayout.row, {...row,gap:4,paddingVertical:4}]}>
     <Icon name={open()?"chevron_down":"chevron_right"} size={12}/><Text style={muted(12)}>#{p.job.turn} 原文 · 检查点 {p.job.point}</Text>
    </ActionButton>
    <If when={open()}><Note body={p.job.reply||""}/></If>
   </If>
 </View>;
}
export function Assessment(p:{c:Client;turn:number;review:boolean}){
 const c=p.c,sid=c.sid(),turn=p.turn,space=c.desk().id;
 const data=signal<Report|null>(null),err=signal(""),busy=signal(false),message=signal("");
 const editor=signal(""),input=signal(""),chosen=signal(""),detail=signal(""),criteriaNote=signal("");
 const profile=signal<Profile>({lead:"codex",team:[],rev:0}),leader=signal(c.target()==="auto"?"codex":c.target()),target=signal(leader());
 const proceed=signal(false),instruction=signal("");
 const config=signal(false),batch=signal(""),history=signal<History[]>([]),showOld=signal(false),links=signal(false);
 const selected=computed(()=>c.materials().flatMap(m=>m.originTurn===turn&&m.review?[m.review.id]:[])),question=signal(""),command=signal(""),archive=signal(false);
 const current=()=>c.sid()===sid&&space===c.desk().id;
 const jobs=computed(()=>data()?.jobs||[]),items=computed(()=>data()?.items||[]);
 const proposals=computed(()=>jobs().filter(j=>j.kind==="extract"));
 const batches=computed(()=>[...new Set(jobs().filter(j=>j.kind==="review").map(j=>j.batch))].reverse());
 const team=computed(()=>group(jobs(),batch()));
 const displayed=computed(()=>team().flatMap(j=>j.issues||[]));
 const closedIssue=(id:string)=>["ignore","resolved"].includes(data()?.doc.flags[id]?.state||"");
 const visible=computed(()=>selected().filter(id=>displayed().some(i=>i.id===id)));
 const summary=computed(()=>jobs().filter(x=>x.kind==="merge"&&x.batch===batch()).at(-1));
 const earlier=computed(()=>jobs().filter(j=>j.kind==="review"&&j.batch===batch()&&!team().some(v=>v.turn===j.turn)));
 const active=computed(()=>jobs().some(running));
 const outdated=computed(()=>team().some(j=>j.stale||j.oldSpec));
 const incomplete=computed(()=>outdated()||team().some(j=>typeof j.pass!=="boolean"||running(j)));
 const total=computed(()=>items().filter(i=>i.status==="passed"||i.status==="manual").length);
 const opts=()=>({_space:space,session:sid,turn});
 const status=(j:Evidence)=>running(j)?states[j.state]:j.state!=="done"?states[j.state]:j.stale||j.oldSpec?"依据已变化":j.pass===true?"未发现问题":j.pass===false?"有意见":"待核对原文";
 const reviewing=()=>jobs().some(j=>j.kind==="review"&&running(j));
 const activeEntry=computed(()=>data()?.doc.members||[turn]);
 const other=computed(()=>{
   const authors=activeEntry().map(id=>c.current()?.turns.find(v=>v.turn===id)?.harness);
   if(authors.some(h=>!h))return "";
   return c.agents().find(h=>!authors.includes(h)&&!c.unavailable(h))||"";
 });
 const related=computed(()=>c.stream().filter(x=>["done","failed","cancelled","unknown"].includes(x.state)&&x.turn!==turn).reverse());
 let closed=false,serial=0,scroll:ScrollRef|undefined;
 const top=()=>requestAnimationFrame(()=>scroll?.scrollTo({y:0,animated:false}));
 function configure(again=false){
   if(again&&team().length){
     profile.update(v=>({...v,lead:team()[0].meta.lead,team:team().map(j=>({harness:j.harness,role:j.meta.role}))}));
   }
   config.set(again||!config());
   if(config())top();
 }
 async function read(reset=false){
   const ticket=++serial;
   try{
    const res=await request<Report>("outcome",{...opts(),action:"view"});
    if(closed||!current()||ticket!==serial)return;
    const first=!data();data.set(res);err.set("");
    if(first||reset)profile.set(res.profile);
    if(!batch()||reset)batch.set(batches()[0]||"");
    if(first)config.set(false);
   }catch(e){if(ticket===serial)err.set((e as Error).message)}
 }
 async function act(action:string,extra:object={},done?:()=>void){
  if(busy()||!current()||!data())return;
  busy.set(true);message.set("");err.set("");serial++;
  try{
   const res=await request<{queued?:boolean;turns?:number[]}>("outcome",{...opts(),action,revision:data()!.doc.rev,...extra});
   if(closed||!current())return;
   if(res.queued)message.set(action==="check"?"已提交检查，请留意收件箱审批":"已派发 · "+res.turns?.map(t=>"#"+t).join("、"));
   done?.();
   await read(action==="profile"||action==="review");
   if(!closed&&current())c.resultPulse.update(v=>v+1);
   if(!closed&&current())void c.refresh(true);
  }catch(e){err.set((e as Error).message)}
  finally{busy.set(false)}
 }
 function toggleLink(x:number){void act("member",{member:x})}
 async function historyList(){
   showOld.update(v=>!v);if(!showOld())return;
   try{history.set(await request<History[]>("outcome",{...opts(),action:"history"}))}catch(e){err.set((e as Error).message)}
 }
 function chooseGroup(id:string){batch.set(id);pickIssues([]);question.set("");archive.set(false)}
 function editItem(it?:Standard){top();editor.set(it?.id||"new");input.set(it?.title||"")}
 function saveItem(){
   const id=editor();
   void act(id==="new"?"add":"edit",{item:id,title:input()},()=>{input.set("");editor.set("")})
 }
 const setMember=(i:number,patch:Partial<Profile["team"][number]>)=>profile.update(x=>({...x,team:x.team.map((v,k)=>k===i?{...v,...patch}:v)}));
 function pickIssues(ids:string[]){
   for(const key of selected())if(!ids.includes(key))c.selection("issue-"+key,"","");
   for(const i of displayed())if(ids.includes(i.id)&&!selected().includes(i.id)){
     const source=team().find(j=>j.issues?.some(x=>x.id===i.id));
     c.selection("issue-"+i.id,"审查 "+i.id+" · "+i.path+":"+i.line+" · 检查点 "+source?.point,i.message,turn,undefined,{snapshot:true,id:i.id,rev:data()!.doc.rev,batch:batch()});
   }
 }
 const toggleIssue=(id:string)=>pickIssues(selected().includes(id)?selected().filter(x=>x!==id):[...selected(),id]);
 const send=(fix:boolean)=>void act(fix?"fix":"discuss",{harness:target(),issues:visible(),note:question()},()=>{pickIssues([]);question.set("")});
 const toggle=(key:string)=>{detail.set(detail()===key?"":key);criteriaNote.set("");command.set("");chosen.set("")};
 const result=(it:Standard)=>jobs().filter(j=>j.meta.item===it.id).sort((a,b)=>b.point-a.point);
 function label(it:Standard){
   if(it.status!=="unknown")return labels[it.status];
   const last=result(it)[0];
   if(last?.empty)return "未发现用例";
   if(last?.test?.body?.includes("用户拒绝"))return "已拒绝";
   return last?.state==="done"?"缺少回执":labels.unknown;
 }

 untracked(()=>void read());
 const progress=computed(()=>c.resultPulse()+"|"+c.data().active.filter(j=>j.session===sid).map(j=>j.turn+"-"+j.state).join("|"));
 let last="";
 effect(()=>{
   const key=progress();
   if(key!==last){last=key;untracked(()=>{if(data()&&!busy())void read()})}
 });
 const stopPush=onV2Push((kind)=>{if(kind==="structural"&&!closed&&!busy()&&active())void read()});
 cleanup(()=>{closed=true;serial++;stopPush()});
 return <View style={{flex:1,minHeight:0}}>
   <View style={{...row,gap:6,paddingHorizontal:13,paddingVertical:9}}>
     <ActionButton variant="ghost" size="sm" testID="outcome-members" onPress={()=>links.update(v=>!v)}
      style={[actionLayout.row, {...row,gap:4,flex:1,padding:4}]}>
      <Text style={{...muted(12,500),flexShrink:1,numberOfLines:1}}>{folderName(c.cwd()||"")+" · "+activeEntry().length+" 轮材料"}</Text><Icon name="chevron_down" size={12}/>
     </ActionButton>
     <If when={p.review}><Button id="review-config" label={config()?"收起分工":"分工审查…"} action={()=>configure()}/></If>
     <IconButton id="outcome-refresh" icon="rotate_ccw" label="重新核对当前版本" size={14} action={()=>{message.set("");if(!busy()){if(data())c.resultPulse.update(v=>v+1);else void read()}}}/>
   </View>
   <If when={links()}>
    <Scroll style={{maxHeight:179}} contentStyle={{paddingHorizontal:14,gap:6,paddingBottom:10}}>
     <Note body={"起点 #"+turn+" · "+(c.stream().find(v=>v.turn===turn)?.prompt||"").slice(0,160)}/>
     <Text style={muted(12)}>关联补充要求、实现和复核轮次。审查会包含选中的原文和修改。</Text>
     <Selector id="link-turn" label="选择关联轮次" options={()=>related().map(v=>({label:"#"+v.turn+"  "+v.prompt.slice(0,44),checked:activeEntry().includes(v.turn),onSelect:()=>toggleLink(v.turn)}))}/>
     <Each of={activeEntry().filter(x=>x!==turn)}>{x=><Option label={"#"+x()+"  "+c.stream().find(v=>v.turn===x())?.prompt.slice(0,54)} hint="移除" action={()=>toggleLink(x())}/>}</Each>
    </Scroll>
   </If>
   <If when={err()||message()}><Text style={{...text(12,500,err()?t().warning:t().muted),paddingHorizontal:16,paddingBottom:8}}>{err()||message()}</Text></If>
   <If when={jobs().some(j=>j.state==="waiting")}><Button label="前往收件箱处理" action={()=>c.openInbox({turn:jobs().find(j=>j.state==="waiting")?.turn})}/></If>
   <Scroll ref={r=>scroll=r} style={{flex:1}} contentStyle={{paddingHorizontal:16,paddingBottom:28,gap:13}}>
    <If when={data()}>{report=><View style={{gap:13}}>
     <If when={!p.review}>
      <View style={{...row,gap:6}}>
       <Text style={{...text(16,600),flex:1}}>验收标准{items().length?"  "+total()+"/"+items().length:""}</Text>
       <IconButton id="add-standard" label="添加验收标准" icon="plus" action={()=>editItem()}/>
      </View>
      <If when={!items().length}><Text style={{...muted(13),lineHeight:20}}>写下你希望验证的结果，或请主执行者从本次需求中提取。任务清单的勾选只记录进度。</Text></If>
      <If when={editor()}>
       <Textarea accessibilityLabel="验收标准" testID="standard-input" value={input()} onChange={e=>input.set(e.value)} placeholder="例如，旧客户端仍可登录" style={field(68)}/>
       <View style={{...row,gap:6,justifyContent:"flex-end"}}><Button label="取消" action={()=>editor.set("")}/><Button primary id="standard-save" label="保存" disabled={busy()||!input().trim()} action={saveItem}/></View>
      </If>
      <Each of={items()} key={i=>i.id}>{it=>
        <View style={{gap:8,borderBottomWidth:1,borderColor:t().line,paddingBottom:12}}>
         <ActionButton variant="ghost" size="sm" testID={"standard-"+it().id} onPress={()=>toggle(it().id)}
      style={[actionLayout.row, {...row,gap:8,paddingVertical:4}]}>
          <Icon name={["passed","manual"].includes(it().status)?"check":"circle_alert"} size={14} color={statusColor(it().status)}/>
          <Text style={{...text(13,500),lineHeight:20,flex:1}}>{it().title}</Text>
          <Text style={text(11,500,statusColor(it().status))}>{label(it())}</Text>
          <Icon name={detail()===it().id?"chevron_down":"chevron_right"} size={12}/>
         </ActionButton>
         <If when={it().status==="stale"}><StateLine icon="circle_alert" tone="waiting" title="需要复验" detail="标准或文件已变化，请按当前版本重新检查。"/></If>
         <If when={detail()===it().id}>
          <View style={{...row,gap:5,flexWrap:"wrap"}}>
           <Text style={{...muted(11),flex:1}}>V{it().rev} · {it().source?"来自 #"+it().source:"手动维护"}</Text>
           <Button label="编辑" action={()=>editItem(it())}/>
           <Button label={chosen()===it().id?"确认移除":"移除"} action={()=>chosen()===it().id?void act("remove",{item:it().id}):chosen.set(it().id)}/>
          </View>
          <Text style={muted(12,500)}>用哪条命令验证这一项？</Text>
          <View style={{...row,gap:6,flexWrap:"wrap"}}>
           <Selector id="verify-command" wide label={command()||"选择项目检查"} options={()=>commands.map(cmd=>({label:cmd,checked:command()===cmd,onSelect:()=>command.set(cmd)}))}/>
           <Button id="verify-run" label="补充验证" disabled={!command()||busy()||it().status==="running"} action={()=>void act("check",{item:it().id,command:command()})}/>
          </View>
          <Text style={{...muted(11),lineHeight:17}}>在当前项目中执行，按权限申请批准。检查通过仅代表所选命令成功，请核对测试覆盖范围。</Text>
          <Input accessibilityLabel="手工验收依据" cleanable={false} testID="sign-reason" value={criteriaNote()} placeholder="也可记录手工验收依据…" onChange={e=>criteriaNote.set(e.value)} style={field()}/>
          <Button id="sign-standard" label="记录人工确认" disabled={!criteriaNote().trim()||busy()||it().status==="running"} action={()=>void act("sign",{item:it().id,note:criteriaNote()},()=>criteriaNote.set(""))}/>
          <Each of={result(it())} key={v=>v.point}>{job=>
           <View style={{gap:5,padding:10,borderRadius:radii.field,backgroundColor:t().fill}}>
            <Text style={muted(11,550)}>V{job().meta.revision} · 检查点 {job().point} · {job().stale||it().rev!==job().meta.revision?"历史依据":job().kind==="sign"?"人工确认":job().empty?"未发现用例":states[job().state]}</Text>
            <Note body={job().note||job().test?.body||job().error||job().meta.command||""}/>
           </View>
          }</Each>
         </If>
        </View>
      }</Each>
      <View style={{...row,gap:5,flexWrap:"wrap"}}>
       <Reviewer id="criteria-lead" c={c} current={leader()} set={leader.set}/>
       <View style={{flex:1}}/><Button id="extract-standards" label="提取建议" disabled={busy()||proposals().some(running)} action={()=>void act("extract",{harness:leader()})}/>
      </View>
      <If when={items().length}>
        <Option id="by-standard" label="按这些标准继续…" hint={nameOf(leader())} action={()=>proceed.update(v=>!v)}/>
        <If when={proceed()}>
         <Input accessibilityLabel="补充本轮要求…" cleanable={false} testID="next-requirement" value={instruction()} onChange={e=>instruction.set(e.value)} style={field()} placeholder="补充本轮要求…"/>
         <View style={{...row,gap:6,flexWrap:"wrap"}}>
          <Button label="只读讨论" disabled={busy()||!instruction().trim()} action={()=>void act("discuss",{note:instruction(),harness:leader()},()=>{instruction.set("");proceed.set(false)})}/>
          <Button label="继续实施 · 询问" disabled={busy()} action={()=>void act("fix",{note:instruction().trim()||"请核对并完成未满足的要求。",harness:leader()},()=>{instruction.set("");proceed.set(false)})}/>
         </View>
        </If>
      </If>
      <Each of={proposals().slice().reverse()} key={j=>j.turn}>{j=>
       <View style={{gap:6}}>
         <Text style={muted(12,550)}>{nameOf(j().harness)} · {states[j().state]}{j().oldSpec||j().stale?" · 早期建议":""}</Text>
         <Each of={j().suggestions||[]}>{s=>
          <View style={{...row,gap:6}}>
           <Text style={{...text(13),lineHeight:19,flex:1}}>{s()}</Text>
           <Button label={items().some(i=>i.title===s())?"已添加":"添加"} disabled={busy()||items().some(i=>i.title===s())} action={()=>void act("add",{title:s(),source:j().turn})}/>
          </View>
         }</Each>
         <Raw job={j()}/>
       </View>
      }</Each>
      <If when={report().checks.length}>
       <Text style={text(14,550)}>原始命令记录</Text>
       <Each of={report().checks}>{v=><Text style={text(12,500,v().stale||!v().ok?t().warning:t().success)}>{v().stale?"需复验 · ":""}{v().ok?"当时成功":"当时失败"} · {v().label}</Text>}</Each>
      </If>
      <Option id="outcome-history" label="查看验收历史" hint={"V"+report().doc.rev} action={()=>void historyList()}/>
      <If when={showOld()}><Each of={history()}>{h=><Note body={"V"+h().rev+" · "+h().members.map(v=>"#"+v).join("、")+"\n"+h().items.map(i=>i.title).join("\n")}/>}</Each></If>
     </If>
     <If when={p.review}>
      <If when={!config()&&!team().length&&data()}>
       <View style={{gap:9,paddingVertical:8}}>
        <Text style={text(15,600)}>审查当前版本</Text>
        <If when={other()} else={<Text style={muted(13)}>没有可直接选用的其他执行者。可在分工审查中自行指定。</Text>}>
         <Text style={{...muted(12),lineHeight:18}}>{"第 "+activeEntry().join("、")+" 轮的需求、修改和验证记录 · 只读 · 1 次调用"}</Text>
         <View style={row}>
          <Button id="quick-review" label={"让 "+nameOf(other())+" 审查"} primary disabled={busy()||reviewing()} action={()=>{
           const h=other();if(h&&!reviewing())void act("review",{profile:{...profile(),lead:h,team:[{harness:h,role:"兼容性、行为变化与测试缺口"}]}},()=>chooseGroup(""));
          }}/>
         </View>
        </If>
       </View>
      </If>
      <If when={config()}>
       <Text style={text(16,600)}>分工审查</Text>
       <Text style={{...muted(12),lineHeight:18}}>各自只读审查相同版本的需求、修改与验证记录。汇总时再调用主执行者，原始意见始终可查。</Text>
       <Each of={profile().team} key={(_,i)=>i}>{(member,k)=>
        <View style={{gap:5}}>
         <View style={{...row,gap:5}}>
          <Reviewer id={"reviewer-"+k()} c={c} current={member().harness} set={h=>setMember(k(),{harness:h})}/>
          <View style={{flex:1}}/>
          <If when={profile().team.length>1}><IconButton icon="x" label="移除审查方" action={()=>profile.update(x=>({...x,team:x.team.filter((_,i)=>i!==k())}))}/></If>
         </View>
         <Input accessibilityLabel="审查重点" cleanable={false} testID={"review-role-"+k()} value={member().role} placeholder="审查重点" onChange={e=>setMember(k(),{role:e.value})} style={field()}/>
        </View>
       }</Each>
       <View style={{...row,gap:5,flexWrap:"wrap"}}>
        <If when={profile().team.length<4}><Button label="添加" icon="plus" action={()=>profile.update(x=>({...x,team:[...x.team,{harness:leader(),role:"测试覆盖"}]}))}/></If>
        <View style={{flex:1}}/><Text style={muted(12)}>汇总</Text>
        <Reviewer id="review-lead" c={c} current={profile().lead} set={h=>profile.update(x=>({...x,lead:h}))}/>
       </View>
       <View style={{...row,gap:6,flexWrap:"wrap",paddingBottom:14,borderBottomWidth:1,borderColor:t().line}}>
        <Button id="save-reviewers" label="保存到项目" disabled={busy()} action={()=>void act("profile",{profile:profile()},()=>message.set("已保存分工，持续审查设置保持不变"))}/>
        <View style={{flex:1}}/>
        <Button id="start-reviewers" label={"发起 "+profile().team.length+" 份审查"} primary disabled={busy()||reviewing()} action={()=>void act("review",{profile:profile()},()=>{config.set(false);chooseGroup("")})}/>
       </View>
      </If>
      <Each of={c.data().reviews.filter(r=>activeEntry().includes(r.origin)&&r.owner===sid)}>{r=>
       <Option label={"持续审查 · "+(r().summary||r().reason||"查看进度")} hint={"#"+r().origin} action={()=>{c.closePanel();c.jumpTurn(sid,r().origin)}}/>
      }</Each>
      <If when={team().length}>
       <View style={{...row,gap:5}}>
        <Text style={{...text(15,600),flex:1}}>审查意见</Text>
        <Selector id="review-batch" plain label={"第 "+(batches().length-batches().indexOf(batch()))+" 组"} options={()=>batches().map((b,k)=>({label:"第 "+(batches().length-k)+" 组",hint:group(jobs(),b).map(j=>nameOf(j.harness)).join("、"),checked:b===batch(),onSelect:()=>chooseGroup(b)}))}/>
       </View>
       <If when={summary()} else={<View style={{...row,gap:5,flexWrap:"wrap"}}>
        <Text style={{...muted(12),flex:1}}>{outdated()?"代码或要求已变化，请重新审查后再修复":incomplete()?"等待各方有效结果，已有原文仍可查看":displayed().length+" 条原始意见"}</Text>
        <Button id="merge-reviews" label={"请 "+nameOf(team()[0]?.meta.lead||"")+" 汇总"} disabled={busy()||incomplete()} action={()=>void act("merge",{batch:batch()})}/>
       </View>}>{m=>
        <View style={{gap:7,padding:12,borderRadius:radii.sheet,backgroundColor:t().fill}}>
          <Text style={text(13,550)}>{nameOf(m().harness)} · {m().stale||m().oldSpec?"历史汇总":running(m())?"正在汇总":"汇总与分歧"}</Text>
          <If when={m().reply}><Answer body={m().reply||""}/></If>
          <If when={m().error}><Note body={m().error||""}/><Button label="重试汇总" disabled={busy()||incomplete()} action={()=>void act("merge",{batch:batch()})}/></If>
        </View>
       }</If>
       <Each of={team()} key={j=>j.turn}>{j=>
        <View style={{gap:8,paddingTop:13,borderTopWidth:1,borderColor:t().line}}>
         <View style={{...row,gap:7}}>
          <Icon name={j().harness} size={17}/><Text style={{...text(13,600),flex:1}}>{nameOf(j().harness)}</Text>
          <Text style={text(11,500,j().pass===true&&!j().oldSpec&&!j().stale?t().success:t().muted)}>{status(j())}</Text>
         </View>
         <Text style={muted(12)}>{j().meta.role}</Text>
         <If when={j().summary}><Note body={j().summary||""}/></If>
         <Each of={j().issues||[]} key={i=>i.id}>{i=>{
           const flag=()=>report().doc.flags[i().id];
           return <View style={{gap:6,paddingVertical:5}}>
            <Checkbox testID={"issue-pick-"+i().id} checked={selected().includes(i().id)} onChange={()=>toggleIssue(i().id)}>{i().message}</Checkbox>
            <View style={{...row,marginLeft:23,gap:6,flexWrap:"wrap"}}>
              <Text style={text(11,500,t().warning)}>{i().severity||"意见"} · {i().id}</Text>
              <If when={i().version&&i().line}>
               <ActionButton variant="ghost" size="sm" onPress={()=>c.locate(c.cwd()!,i().path,i().line,i().version,i().message)}
      style={[actionLayout.stack, {flexShrink:1}]}>
                <Text style={{...text(12,500,t().primary),numberOfLines:1}}>{i().path} · L{i().line} ↗</Text>
               </ActionButton>
              </If>
              <Selector id={"flag-"+i().id} plain label={flag()?.state==="ignore"?"已忽略":flag()?.state==="resolved"?"人工关闭":flag()?.state==="fix"?"修复 #"+flag()?.turn:"待处理"} options={()=>[["open","重新打开"],["ignore","忽略"],["resolved","人工关闭"]].map(([state,label])=>({label,onSelect:()=>void act("flag",{issue:i().id,state})}))}/>
            </View>
           </View>
         }}</Each>
         <Raw job={j()}/>
         <If when={!running(j())&&typeof j().pass!=="boolean"&&!j().stale&&!j().oldSpec}><Button id={"retry-review-"+j().turn} label="只重试这一方" disabled={busy()} action={()=>void act("retry",{job:j().turn})}/></If>
        </View>
       }</Each>
       <If when={earlier().length}><Option label="先前尝试" hint={String(earlier().length)} action={()=>archive.update(v=>!v)}/></If>
       <If when={archive()}><Each of={earlier()}>{j=><Raw job={j()}/>}</Each></If>
       <If when={displayed().length}><Button label="选择待处理意见" action={()=>pickIssues(displayed().filter(i=>!closedIssue(i.id)).map(i=>i.id))}/></If>
       <Button id="review-again" label="按当前版本重新审查…" disabled={busy()||active()} action={()=>configure(true)}/>
      </If>
     </If>
    </View>}</If>
   </Scroll>
   <If when={p.review&&!config()&&visible().length}>
    <View style={{gap:8,padding:12,borderTopWidth:1,borderColor:t().line}}>
      <View style={{...row,gap:6}}>
        <Text style={{...muted(12),flex:1}}>已选 {visible().length} 条</Text>
        <Reviewer c={c} id="issue-target" current={target()} set={target.set}/>
        <IconButton label="取消选择" icon="x" action={()=>pickIssues([])}/>
      </View>
      <If when={visible().some(closedIssue)}><Text style={text(12,500,t().warning)}>已忽略或关闭的意见可继续讨论，修复前请重新打开。</Text></If>
      <Input accessibilityLabel="补充要求或提出疑问…" cleanable={false} testID="issue-note" value={question()} onChange={e=>question.set(e.value)} placeholder="补充要求或提出疑问…" style={field()}/>
      <View style={{...row,gap:6,justifyContent:"flex-end"}}>
       <Button label="只读讨论" id="issue-discuss" disabled={busy()} action={()=>send(false)}/>
       <Button label="修复所选 · 询问" id="issue-fix" primary disabled={busy()||outdated()||visible().some(closedIssue)} action={()=>send(true)}/>
      </View>
    </View>
   </If>
 </View>;
}
