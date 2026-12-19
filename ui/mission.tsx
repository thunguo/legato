import { Card, Input } from "nsh-longbridge";

import {Checks,ResumeDelivery} from "./dispatch";
import {request} from "./client";
import {type Profile} from "./coordination";
import { View, Text, Scroll, signal, computed, windowSize } from "nsh";

import {type Client,nameOf,accessName} from "./client";
import {type Policy,type Mandate,type Mission,defaults,modes,summary,needsAction} from "./coordination";
import { Button, Icon, IconButton, muted, text, row, theme as t } from "./common";
import {SwitchRow} from "./patterns";
import {RunViews} from "./runViews";
import { inputStyle, design } from "./design";
import {Selector} from "./navigationMenu";

const line={...row,flexWrap:"wrap" as const,gap:6};
const field=()=>({...inputStyle(),flex:1,minWidth:92});
const targets=["codex","claude"];

function Settings(p:{c:Client}){
 const c=p.c,settings=signal<Policy>(c.policy()||{...defaults(),depth:"deliver",continuous:true});
 const advanced=signal(false);
 const patch=(args:Partial<Policy>)=>settings.update(s=>({...s,...args}));
 const project=signal<Profile|null>(null),lead=signal(c.target()),loading=signal(false);
 const depth=()=>settings().depth||"";
 const sid=c.sid()||c.data().sessions.find(s=>s.cwd===c.cwd()&&!s.archived)?.session;
 function applyProfile(r:Profile){
   const {rev,lead:owner,...config}=r.saved;
   if(owner&&!c.explicit()&&!c.policy()&&!c.unavailable(owner))lead.set(owner);
   patch({...config,profileRoot:r.root,profileRev:rev});
 }
 if(sid&&c.cwd()){
   loading.set(true);
   void request<Profile>("mission",{session:sid,action:"profile",_space:c.desk().id}).then(r=>{
    project.set(r);
    if(depth()==="deliver"&&settings().profileRev==null)applyProfile(r);
   }).catch(e=>c.error.set(e.message)).finally(()=>loading.set(false));
 }
 const stale=()=>depth()==="deliver"&&!!project()&&settings().profileRev!=null&&(settings().profileRev!==project()!.saved.rev||settings().profileRoot!==project()!.root);
 const valid=()=>!stale()&&!c.multi()&&!c.choice().plan&&!c.staging()&&!loading()&&!(depth()==="deliver"&&settings().checks?.some(x=>!x.line.trim()))&&settings().allowed.includes(lead())&&["read","ask"].includes(c.access())&&(!settings().independent||settings().allowed.length>1);
 const allowed=()=>settings().allowed.map(nameOf).join("、");
 const values=(key:"rounds"|"minutes"|"calls"|"fixes",list:number[])=>()=>list.map(n=>({label:String(n),checked:n===settings()[key],onSelect:()=>patch({[key]:n})}));
 const save=()=>{
   const s=settings();
   if(lead()!==c.target())c.select(lead());
   c.policy.set({...s,reviewer:s.reviewer===lead()?"":s.reviewer,path:s.path.trim(),access:c.access()==="ask"?"ask":"read",fixes:c.access()==="ask"?s.fixes:0});
   c.missionOpen.set(false);
 };
 return <Card style={{gap:12,padding:16}}>
  <View style={line}>
   <Text style={text(14,580)}>做到验收通过</Text>
   <View style={{flex:1}}/>
   <If when={depth()==="deliver"}><Selector choice id="delivery-lead" label={nameOf(lead())} options={()=>targets.map(h=>({label:nameOf(h),onSelect:()=>lead.set(h)}))}/></If>
   <IconButton id="mission-close" icon="x" label="取消设置" action={()=>c.missionOpen.set(false)}/>
  </View>
  <Scroll keyboardShouldPersistTaps="handled" style={{maxHeight:depth()==="deliver"?Math.min(400,Math.max(206,windowSize().height-406)):230}}>
   <View style={{gap:8}}>
    <If when={depth()==="chat"} else={<>
    <If when={depth()==="deliver"&&project()?.saved.rev}>
      <View style={line}><Text style={{...muted(12),flex:1}}>{stale()?"项目规范已变更，请核对后重新套用":"项目规范 v"+settings().profileRev+" · 仅调整本次"}</Text><Button label="重新套用" action={()=>applyProfile(project()!)}/></View>
    </If>
    <If when={project()?.saved.lead&&lead()!==project()?.saved.lead}>
     <Text style={muted(12)}>沿用本次选择 {nameOf(lead())}，项目默认 {nameOf(project()?.saved.lead||"")}。</Text>
    </If>
    <Text style={muted(12)}>{c.access()==="ask"?"写入按已有授权或逐次询问":"只读，无法自动修复"} · {settings().rounds} 轮 · {settings().calls} 次调用 · {settings().minutes} 分钟</Text>
    <If when={depth()==="deliver"&&c.cwd()}><Checks value={settings()} patch={patch} found={project()?.found||[]} criteria={c.coordination().criteria||[]}/></If>
    <View style={line}>
     <SwitchRow id="mission-independent" label="独立审查" on={settings().independent} action={()=>patch({independent:!settings().independent})}/>
     <If when={c.access()==="ask"}><Selector choice id="mission-fixes" label={settings().fixes?"最多修复 "+settings().fixes+" 次":"不自动修复"} options={values("fixes",[0,1,2,3,5,10])}/></If>
    </View>
    <If when={!settings().checks?.length&&!settings().independent}><Text style={muted(11)}>未指定检查或审查时，需要核对验收依据。</Text></If>
    <View style={line}>
     <Button id="advanced-run" label={advanced()?"收起高级设置":"高级设置…"} action={()=>advanced.update(v=>!v)}/>
     <Text style={muted(11)}>{modes[settings().mode]} · {settings().background?"允许后台继续":"关窗后暂停"}</Text>
    </View>
    <If when={advanced()}>
    <View style={line}>
     <Selector choice id="mission-mode" label={modes[settings().mode]} options={()=>(Object.keys(modes) as Policy["mode"][]).map(mode=>({id:"mode-"+mode,label:modes[mode],checked:settings().mode===mode,onSelect:()=>patch({mode})}))}/>
     <Selector choice id="mission-allowed" label={allowed()} options={()=>[targets,["codex"],["claude"]].map(a=>({label:a.map(nameOf).join("、"),checked:a.join()===settings().allowed.join(),onSelect:()=>patch({allowed:a})}))}/>
     <Text style={muted(12)}>{accessName[c.access()]}</Text>
    </View>
    <Text style={muted(12)}>{settings().mode==="auto"?"在所选范围内直接派发只读委派，写入仍需授权。":settings().mode==="manual"?"每次委派都由你指定执行者。":"主执行者提出人选，你确认后再交付材料。"}</Text>
    <View style={{...line,columnGap:design.space.panel}}>
     <If when={!depth()}><SwitchRow id="mission-continuous" label="自主执行" on={settings().continuous} action={()=>patch({continuous:!settings().continuous})}/></If>
     <SwitchRow id="mission-background" label="允许后台继续" on={settings().background} action={()=>patch({background:!settings().background})}/>
    </View>
    <If when={settings().continuous}>
     <If when={c.access()==="ask"}>
      <Input accessibilityLabel="允许申请写入的目录" cleanable={false} testID="mission-path" autoCorrect={false} placeholder="允许申请写入的子目录，留空为项目根目录" value={settings().path} onChange={e=>patch({path:e.value})} style={{...field(),flex:0}}/>
     </If>
    </If>
    <View style={line}>
     <Selector choice id="mission-rounds" label={settings().rounds+" 轮"} options={values("rounds",[1,2,3,4,6,8,10,20,50,100])}/>
     <Selector choice id="mission-calls" label={settings().calls+" 次调用"} options={values("calls",[1,2,3,4,6,8,10,20,50,100])}/>
     <Selector choice id="mission-minutes" label={settings().minutes+" 分钟"} options={values("minutes",[1,5,10,15,30,60,120,240,720,1440])}/>
    </View>
    <Text style={muted(11)}>主执行者与复审均计入调用次数。检查只计轮数。等待确认期间继续计时。</Text>
    </If>
    </>}><Text style={muted(12)}>只读讨论，不启动工作流或自动修复。</Text></If>
    <If when={!loading()&&!valid()}><Text style={text(12,500,t().warning)}>请选择允许的主执行者与只读或询问权限。独立审查需要两位执行者。</Text></If>
   </View>
  </Scroll>
  <View style={line}>
   <Text style={{...muted(12),flex:1,numberOfLines:1}}>{c.draft().trim()||c.wf.current()?.title||"下一条消息或下一次工作流"}</Text>
   <Button label={c.policy()?"移除本次设置":"取消"} action={c.clearPolicy}/>
   <Button id="mission-save" primary label="应用于本次" disabled={!valid()} action={save}/>
  </View>
 </Card>;
}

export function MissionCard(p:{c:Client;run:Mission;inbox?:boolean}){
 const c=p.c,r=()=>p.run,sharedOpen=signal(false),chosen=signal<string[]>([]),question=signal(""),details=signal(false);
 const call=(action:string,args:object={})=>c.mission(action,{id:r().id,session:r().session,rev:r().rev,...args},()=>question.set(""));
 const targets=()=>r().policy.allowed.filter(h=>r().request?.kind!=="review"||(h!==r().lead&&!r().authors?.includes(h)));
 const until=()=>new Date(r().deadline*1000).toLocaleTimeString();
 const live=()=>r().state==="working";
 return <Card style={{gap:12,padding:16}}>
  <View style={line}>
   <Text style={{...text(13,600),flex:1,numberOfLines:2}}>{r().title}</Text>
   <Button id="mission-details" label={details()?"收起":"运行记录"} action={()=>details.set(!details())}/>
  </View>
  <View style={{...line,gap:8}}>
   <Icon name={r().state==="failed"?"circle_alert":needsAction(r())?"circle_help":live()?"activity":"clock_3"} size={14}
     color={r().state==="failed"?t().danger:needsAction(r())?t().warning:t().primary}/>
   <Text style={{...text(13,520,r().state==="failed"?t().danger:needsAction(r())?t().warning:t().copy),flex:1,lineHeight:18}}>{r().reason}</Text>
   <Text style={muted(11,480)}>{r().used}/{r().policy.rounds} 轮 · {r().calls}/{r().policy.calls} 次调用</Text>
  </View>
  <If when={!p.inbox&&r().policy.depth==="deliver"&&c.cwd()&&(r().origin||r().turn)}>
    <View style={line}><Button id="task-summary" label="任务详情" action={()=>c.openResult(r().origin||r().turn!,"概览")}/></View>
  </If>
  <If when={r().policy.continuous&&["changed","blocked","stale","paused","failed","limited"].includes(r().state)&&r().phase!=="flow"}>
   <ResumeDelivery c={c} run={r()}/>
  </If>
  <If when={details()}>
   <Text style={muted(12)}>{nameOf(r().lead)} · {modes[r().policy.mode]} · 截止 {until()} · 修复 {r().fixes}/{r().policy.fixes}</Text>
   <Text style={muted(12)}>{r().policy.background?"允许后台继续":"关窗后暂停"} · {r().policy.access==="ask"?"询问写入 "+(r().policy.path||"项目目录"):"只读"} · {r().changes||0} 次文件改动</Text>
   <If when={r().policy.command&&!r().receipts?.length}><Text style={text(12)}>{r().policy.command} · {r().check?.empty?"未发现用例":!r().check?"暂无回执":r().check?.ok?"通过":"未通过"}</Text></If>
   <Each of={r().receipts||[]}>{v=><Text style={muted(12)}>{v().line} · {v().empty?"无用例":v().ok?"通过":"未通过"}</Text>}</Each>
   <If when={r().review}><Text style={text(12)}>{nameOf(r().reviewer||"")} · {r().review?.pass?"审查通过":"审查未通过"} · {r().review?.evidence}</Text></If>
   <Each of={[r().id]} key={id=>id}>{_id=>
     <RunViews lead={r().lead} steps={r().steps||[]} log={r().log}/>
   }</Each>
  </If>
  <If when={r().state==="triage"}>
   <Each of={r().issues||[]}>{issue=>
    <View style={line}>
     <Button label={chosen().includes(issue())?"已选":"选择"} action={()=>chosen.update(a=>a.includes(issue())?a.filter(x=>x!==issue()):[...a,issue()])}/>
     <Text style={{...text(13),flex:1}}>{issue()}</Text>
    </View>
   }</Each>
   <View style={line}>
    <Button label="仅修复所选，其余暂缓" disabled={!chosen().length} action={()=>call("repair",{chosen:chosen()})}/>
    <Button label="全部修复" action={()=>call("repair",{chosen:r().issues})}/>
   </View>
  </If>
  <If when={r().deferred?.length}>
   <Text style={muted(12)}>暂缓　{r().deferred?.join("　")}</Text>
   <If when={r().state==="blocked"&&r().review?.pass}>
    <Button label="接受暂缓并结束" action={()=>call("accept")}/>
   </If>
  </If>
  <If when={r().state==="ask"}>
   <View style={{...line,paddingTop:design.space.row,borderTopWidth:1,borderColor:t().line}}>
    <Icon name={r().lead} size={16}/><Text style={muted(12,500)}>{nameOf(r().lead)}</Text><Icon name="arrow_right" size={13}/>
    <If when={targets().includes(r().request?.target||"")} else={<Text style={muted(12)}>待指定</Text>}>
     <Icon name={r().request?.target||"layers"} size={16}/><Text style={text(12,530)}>{nameOf(r().request?.target||"")}</Text>
    </If>
    <Text style={text(12,530,t().primary)}>{r().request?.kind==="review"?"独立审查":"只读咨询"}</Text>
   </View>
   <Text style={{...text(13,500),lineHeight:19}}>{r().request?.task}</Text>
   <If when={r().request?.reason}><Text style={muted(12)}>{r().request?.reason}</Text></If>
   <Text style={muted(12)}>共享本次目标、生效决定、执行结果、改动和检查证据。每次委派消耗 1 次调用。{r().policy.fixes&&r().request?.kind==="review"?"同意后包括修复后的复审。":"仅本次委派。"}</Text>
   <View style={line}>
    <Each of={targets()} key={h=>h}>{h=><Button id={"mission-approve-"+h()} primary={h()===r().request?.target} label={(r().request?.target===h()?"同意 · ":"指定 ")+nameOf(h())} disabled={c.pending()} action={()=>call("approve",{target:h()})}/>}</Each>
    <Button id="mission-decline" label="拒绝" danger action={()=>call("decline")}/>
   </View>
   <If when={r().plan}><Text style={muted(12)}>本次计划 · {r().plan?.steps}</Text></If>
   <If when={r().shared?.length}>
    <View style={line}>
     <Text style={{...muted(12),flex:1,numberOfLines:1}}>共享决定 · {r().shared?.map(d=>d.topic).join("、")}</Text>
     <Button id="mission-materials" label={sharedOpen()?"收起原文":"核对原文"} action={()=>sharedOpen.set(!sharedOpen())}/>
    </View>
    <If when={sharedOpen()}>
     <Each of={r().shared||[]} key={d=>d.id}>{d=><Text style={text(12)}>#{d().id} {d().topic}　{d().body}</Text>}</Each>
    </If>
   </If>
   <If when={!targets().length}><Text style={text(12,500,t().warning)}>许可范围内没有独立审查者。可拒绝委派后重新选择执行者。</Text></If>
   <If when={r().explanation}><Text style={text(13)}>{r().explanation}</Text></If>
   <View style={line}>
    <Input accessibilityLabel="向主执行者追问…" cleanable={false} testID="mission-question" autoCorrect={false} placeholder="向主执行者追问…" value={question()} onChange={e=>question.set(e.value)} style={field()}/>
    <Button id="mission-clarify" label="追问" disabled={!question().trim()||c.pending()} action={()=>call("clarify",{text:question()})}/>
   </View>
  </If>
  <View style={line}>
   <If when={live()}><Button id="mission-pause" label="暂停派发" action={()=>call("pause")}/></If>
   <If when={r().state==="paused"}><Button id="mission-resume" label="继续" action={()=>call("resume")}/></If>
   <If when={r().state==="limited"}><Button id="mission-extend" label="增加 1 轮、1 次调用和 15 分钟" action={()=>call("extend",{rounds:Math.min(100,r().policy.rounds+1),calls:Math.min(100,r().policy.calls+1),minutes:Math.min(1440,r().policy.minutes+15)})}/></If>
   <If when={r().state==="done"}><Button label="核对文件版本" action={()=>call("recheck")}/></If>
   <If when={r().flow}><Button label="打开工作流" action={()=>{c.switchTo(r().session);c.openFlow(r().flow!)}}/></If>
   <If when={r().state!=="ask"&&(live()||needsAction(r()))}><Button id="mission-stop" danger label="停止" action={()=>call("stop")}/></If>
  </View>
 </Card>;
}

export function MissionBar(p:{c:Client}){
 const c=p.c,show=signal(0);
 const runs=computed(()=>c.coordination().runs.filter(m=>m.session===c.sid()&&m.goal===c.goalId()));
 const active=computed(()=>runs().find(r=>r.id===show())||runs().find(needsAction)||runs()[0]);
 const status=(m:Mission)=>{
   const checks=m.receipts||[],passed=checks.filter(v=>v.ok&&!v.empty).length;
   if(!checks.length||m.state!=="done")return m.reason;
   return [m.reason,"检查 "+passed+"/"+checks.length,m.review?(m.review.pass?"审查通过":"审查有意见"):""].filter(Boolean).join(" · ");
 };
 const hidden=signal(0);
 const affected=computed(()=>c.coordination().records.find(d=>["superseded","withdrawn"].includes(d.state||"")&&d.affected?.length));
 const extra=()=>!!c.policy()||!!runs().length||!!affected();
 const label=()=>{const s=c.policy();return s?summary(s):""};
 return <>
  <If when={c.missionOpen()} else={<If when={extra()}>
   <If when={affected()&&hidden()!==affected()?.id}>
    <View style={line}>
     <Text style={{...text(12,500,t().warning),flex:1,numberOfLines:2}}>「{affected()?.topic}」已变更，相关工作需要复核。</Text>
     <Button label="查看影响" action={c.inspector}/>
     <IconButton label="关闭提示" icon="x" action={()=>hidden.set(affected()?.id||0)}/>
    </View>
   </If>
   <If when={c.policy()}>
    <View style={line}>
     <If when={c.policyConflict()}><Text style={{...text(12,500,t().warning),flex:1}}>{c.policyConflict()}</Text></If>
     <Button id="mission-edit" disabled={!!c.policyConflict()} label={label()} action={()=>c.missionOpen.set(true)}/>
     <IconButton id="mission-remove" icon="x" label="移除本次设置" action={c.clearPolicy}/>
    </View>
    <Text style={muted(11)}>{c.policy()?.checks?.length?c.policy()?.checks?.length+" 项检查":c.policy()?.command||"未指定检查"} · {modes[c.policy()!.mode]} · {c.policy()?.independent?"必须独立审查":"按需审查"} · {c.policy()?.background?"允许后台继续":"关窗后暂停"}</Text>
   </If>
   <If when={active()}>{m=><>
    <If when={show()||runs().length>1||!["ask","triage"].includes(m().state)}><View style={line}>
     <If when={show()||!["ask","triage"].includes(m().state)}>
      <Button id="mission-progress" label={show()?"收起运行详情":status(m())} action={()=>show.set(show()?0:m().id)}/>
     </If>
     <If when={runs().length>1}><Selector id="mission-history" plain label="其他运行" options={()=>runs().map(r=>({label:"#"+r.id+" "+r.title.slice(0,26),checked:r.id===m().id,onSelect:()=>show.set(r.id)}))}/></If>
    </View></If>
    <If when={show()||m().state==="ask"||m().state==="triage"}>
     <Scroll style={{maxHeight:Math.min(414,Math.max(208,windowSize().height-414))}}><MissionCard c={c} run={m()}/></Scroll>
    </If>
   </>}</If>
  </If>}>
   <Settings c={c}/>
  </If>
 </>;
}

const stateName:Record<string,string>={active:"生效中",pending:"待确认",superseded:"已替代",withdrawn:"已撤销",rejected:"已拒绝"};
export function DecisionCard(p:{c:Client;item:Mandate;inbox?:boolean}){
 const c=p.c,d=()=>p.item,open=signal(false),edit=signal(false),body=signal("");
 const apply=(action:string)=>c.mission(action,{id:d().id,body:body(),session:d().session,goal:d().goal},()=>edit.set(false));
 return <Card style={{gap:12,padding:16}}>
  <View style={line}>
   <Text style={{...text(13,600),flex:1}}>{d().topic}</Text>
   <Text style={text(11,520,d().state==="pending"?t().warning:t().muted)}>{d().scope==="project"?"项目":"任务"} · {stateName[d().state||"pending"]}</Text>
  </View>
  <Text style={text(13)}>{d().body}</Text>
  <If when={d().previous&&d().state==="active"}>
   <Text style={text(12,500,t().warning)}>已替代决定 #{d().previous}，请复核依赖旧版本的工作。</Text>
  </If>
  <If when={p.inbox||open()}>
   <Text style={muted(12)}>#{d().id} · {d().source?"来自第 "+d().source+" 轮":"用户录入"} · {d().confidence==="selection"?"采纳候选":d().confidence==="explicit"?"明确表达":d().confidence==="high"?"有依据的推断":d().confidence==="uncertain"?"待核实推断":"手动决定"}{d().previous?" · 上一版 #"+d().previous:""}</Text>
   <If when={d().source}><Text style={muted(12)}>{d().confidence==="selection"?"采纳原文":"原话"}　{d().quote}</Text></If>
   <If when={d().affected?.length}><Text style={muted(12)}>依赖这版决定的轮次　{d().affected?.join("、")}</Text></If>
  </If>
  <If when={edit()}>
   <Input accessibilityLabel="更新决定" cleanable={false} testID="decision-update" autoCorrect={false} value={body()} onChange={e=>body.set(e.value)} style={{...field(),flex:0}}/>
  </If>
  <View style={line}>
   <If when={!p.inbox}><Button label={open()?"收起":"来源与影响"} action={()=>open.set(!open())}/></If>
   <If when={d().state==="active"}>
    <Button id={"decision-edit-"+d().id} label={edit()?"取消":"编辑"} action={()=>{body.set(d().body);edit.set(!edit())}}/>
    <If when={edit()} else={<Button danger label="撤销" action={()=>apply("withdraw")}/>}>
     <Button id="decision-save" primary label="保存新版本" disabled={!body().trim()||body()===d().body} action={()=>apply("edit")}/>
    </If>
   </If>
   <If when={p.inbox||d().state==="pending"}>
    <Button id="decision-confirm" primary label="确认生效" action={()=>apply("confirm")}/>
    <Button id="decision-reject" label="拒绝" action={()=>apply("reject")}/>
   </If>
  </View>
 </Card>;
}
export function DecisionPanel(p:{c:Client}){
 const c=p.c,history=signal(false),create=signal(false),topic=signal(""),body=signal(""),project=signal(false);
 const records=computed(()=>c.coordination().records.filter(d=>history()||d.state==="active"||d.state==="pending"));
 const save=()=>c.mission("record",{topic:topic(),body:body(),scope:project()?"project":"task"},()=>{topic.set("");body.set("");create.set(false)});
 return <If when={c.sid()}>
  <View style={{gap:7}}>
   <View style={line}>
    <Text style={{...text(14,600),flex:1}}>决定</Text>
    <Button id="decision-history" label={history()?"返回当前":"历史"} action={()=>history.set(!history())}/>
    <Button id="decision-create" label={create()?"取消":"记录决定"} action={()=>create.set(!create())}/>
   </View>
   <If when={create()}>
    <View style={line}>
     <Input accessibilityLabel="主题" cleanable={false} testID="decision-topic" autoCorrect={false} placeholder="主题" value={topic()} onChange={e=>topic.set(e.value)} style={field()}/>
     <Button label={project()?"适用于项目":"仅本任务"} action={()=>project.set(!project())}/>
    </View>
    <View style={line}>
     <Input accessibilityLabel="生效内容" cleanable={false} testID="decision-body" autoCorrect={false} placeholder="生效内容" value={body()} onChange={e=>body.set(e.value)} style={field()}/>
     <Button id="decision-add" primary label="保存" disabled={!topic().trim()||!body().trim()} action={save}/>
    </View>
   </If>
   <Each of={records()} key={d=>d.id}>{d=><DecisionCard c={c} item={d()}/>}</Each>
   <If when={history()}><Text style={muted(11)}>撤销决定会更新后续上下文。恢复文件请使用检查点。</Text></If>
  </View>
 </If>;
}
