import {radii} from "./design";
import { Card, Input } from "nsh-longbridge";

import { View, Text, Scroll, signal, computed } from "nsh";

import {type Client,nameOf,request} from "./client";
import {type CheckRule,type Policy,type Profile,type Mission,type Criterion,defaults} from "./coordination";
import { Button, IconButton, muted, text, row, theme as t } from "./common";
import {Selector} from "./navigationMenu";
import {SwitchRow} from "./patterns";
import { inputStyle } from "./design";

const line={...row,flexWrap:"wrap" as const,gap:6};
const field=()=>({...inputStyle(),flex:1,minWidth:100});
type Editor={value:Policy;patch:(args:Partial<Policy>)=>void;found:string[];criteria:Criterion[]};
export function Checks(p:Editor){
 const rules=()=>p.value.checks||[],editing=signal(-1);
 const update=(checks:CheckRule[])=>p.patch({checks,command:checks[0]?.line||""});
 const patch=(i:number,v:Partial<CheckRule>)=>update(rules().map((r,k)=>i===k?{...r,...v}:r));
 const add=(cmd:string)=>{editing.set(rules().length);update([...rules(),{line:cmd}])};
 return <View style={{gap:6}}>
  <View style={line}>
   <Text style={{...muted(12,540),flex:1}}>交付检查 · {rules().length}</Text>
   <If when={rules().length>1}><SwitchRow id="delivery-parallel" label="并行" on={!!p.value.parallel} action={()=>p.patch({parallel:!p.value.parallel})}/></If>
   <Selector plain id="delivery-add" label="添加检查" icon="plus" align="end" options={()=>[
    {id:"check-custom",label:"自定义命令…",onSelect:()=>add("")},
    ...[...new Set([...p.found,"cargo test","cargo check","npm test","npm run build","python3 -m unittest -v"])].map(cmd=>({label:cmd,hint:p.found.includes(cmd)?"项目":"",onSelect:()=>add(cmd)}))
   ]}/>
  </View>
  <Each of={rules().map((_,i)=>i)} key={i=>i}>{idx=>
   <View style={{gap:6,padding:8,borderRadius:radii.field,backgroundColor:t().hover}}>
    <View style={line}>
     <Text style={{...text(12,520),flex:1,numberOfLines:2}}>{idx()+1}　{rules()[idx()]?.line||"检查命令"}</Text>
     <Button id={"edit-check-"+idx()} label={editing()===idx()?"收起":"编辑"} action={()=>editing.set(editing()===idx()?-1:idx())}/>
     <IconButton icon="x" label="移除检查" action={()=>{editing.set(-1);update(rules().filter((_,i)=>i!==idx()))}}/>
    </View>
    <If when={editing()===idx()}>
     <View style={line}><Input accessibilityLabel="例如 pnpm run test" cleanable={false} testID={"command-"+idx()} autoCorrect={false} placeholder="例如 pnpm run test" style={field()} value={rules()[idx()]?.line||""} onChange={e=>patch(idx(),{line:e.value})}/></View>
     <View style={line}>
      <Input accessibilityLabel="项目相对目录" cleanable={false} autoCorrect={false} placeholder="项目相对目录" style={field()} value={rules()[idx()]?.dir||""} onChange={e=>patch(idx(),{dir:e.value})}/>
      <Selector choice id={"check-env-"+idx()} label={rules()[idx()]?.env||"默认环境"} options={()=>["","CI=true","NODE_ENV=test","RUST_BACKTRACE=1"].map(env=>({label:env||"默认环境",onSelect:()=>patch(idx(),{env})}))}/>
     </View>
     <View style={line}>
      <Input accessibilityLabel="关联或新增验收标准（可选）" cleanable={false} testID={"criterion-"+idx()} placeholder="关联或新增验收标准（可选）" style={field()} value={rules()[idx()]?.title||""} onChange={e=>patch(idx(),{title:e.value,bindings:[]})}/>
      <If when={p.criteria.length}><Selector id={"bind-check-"+idx()} plain align="end" label="已有标准" options={()=>p.criteria.map(b=>({label:"#"+b.anchor+" "+b.title,onSelect:()=>patch(idx(),{bindings:[b],title:b.title,case:""})}))}/></If>
     </View>
     <If when={rules()[idx()]?.title}>
      <View style={line}><Input accessibilityLabel="用例名，留空按整条命令判断" cleanable={false} autoCorrect={false} placeholder="用例名，留空按整条命令判断" style={field()} value={rules()[idx()]?.case||""} onChange={e=>patch(idx(),{case:e.value,bindings:rules()[idx()]?.bindings?.map(b=>({...b,case:e.value}))})}/></View>
     </If>
    </If>
    <If when={editing()!==idx()&&rules()[idx()]?.title}><Text style={muted(11)}>{rules()[idx()]?.title}　{rules()[idx()]?.case}</Text></If>
   </View>
  }</Each>
  <Text style={muted(11)}>仅关联能证明的标准。用例名支持 unittest -v 与 Rust 测试输出。脚本仍需独立授权。</Text>
 </View>;
}
export function ProjectRules(p:{c:Client;session:number}){
 const c=p.c,session=p.session,data=signal<Profile|null>(null),value=signal<Policy>(defaults()),lead=signal("claude"),note=signal("");
 const patch=(v:Partial<Policy>)=>{value.update(x=>({...x,...v}));note.set("")};
 const load=(r:Profile)=>{data.set(r);lead.set(r.saved.lead||"claude");const {rev,lead:_,...rest}=r.saved;value.set({...defaults(),...rest})};
 if(session)void request<Profile>("mission",{action:"profile",session,_space:c.desk().id}).then(load).catch(e=>note.set(String(e.message)));
 return <View style={{gap:12}}>
  <If when={data()} else={<Text style={muted(13)}>{session?"正在读取项目规范…":"从此项目创建会话后可配置执行规范。"}</Text>}>
   <Text style={text(15,600)}>项目执行规范</Text>
   <Text style={muted(12)}>新交付任务继承这里的分工与检查。单次调整只对本次生效。</Text>
   <View style={line}>
    <Selector choice id="profile-lead" label={"实施 · "+nameOf(lead())} options={()=>["claude","codex"].map(h=>({label:nameOf(h),checked:h===lead(),onSelect:()=>{lead.set(h);patch({reviewer:""})}}))}/>
    <SwitchRow id="profile-review" label="必须独立审查" on={value().independent} action={()=>patch({independent:!value().independent})}/>
    <If when={value().independent}><Text style={muted(12)}>{nameOf(lead()==="claude"?"codex":"claude")}</Text></If>
    <Selector choice id="profile-fixes" label={"最多修复 "+value().fixes+" 次"} options={()=>[0,1,2,3,5,10].map(fixes=>({label:String(fixes),checked:value().fixes===fixes,onSelect:()=>patch({fixes})}))}/>
   </View>
   <Checks value={value()} patch={patch} found={data()?.found||[]} criteria={[]}/>
   <View style={line}>
    <Button id="profile-save" primary label="保存项目规范" disabled={c.pending()||value().checks?.some(x=>!x.line.trim())} action={()=>c.mission("saveProfile",{session,lead:lead(),root:c.projectRoot(),rev:data()?.saved.rev,policy:{...value(),reviewer:value().independent?(lead()==="claude"?"codex":"claude"):""}},r=>{load(r);note.set("已保存 · v"+r.saved.rev)})}/>
    <Text style={muted(12)}>保存不会新增执行权限。</Text>
   </View>
  </If>
  <Text style={muted(12)}>{note()||c.error()}</Text>
 </View>
}
type Preview={valid:boolean;basis:number;keep:number;criteria:Criterion[];decisions:number[];ticket:string};
export function ResumeDelivery(p:{c:Client;run:Mission}){
 const c=p.c,r=()=>p.run,preview=signal<Preview|null>(null),note=signal(""),extra=signal(false),rev=signal(-1);
 const overrides=signal<Policy|null>(null),editing=signal(false);
 const change=(v:Partial<Policy>)=>overrides.set({...overrides()||r().policy,...v});
 const lead=signal(r().lead),fixes=signal(r().policy.fixes);
 const args=()=>({session:r().session,id:r().id,rev:r().rev});
 const manual=()=>r().reason==="尚无验收依据，请核对成果";
 const submit=()=>{
  const policy=r().policy;
  const budget=extra()?{rounds:Math.min(100,policy.rounds+3),calls:Math.min(100,policy.calls+2),minutes:Math.min(1440,policy.minutes+15)}:{};
  const checks=overrides()?{checks:overrides()!.checks,parallel:overrides()!.parallel}:{};
  c.mission(manual()?"signDelivery":"recover",{...args(),...budget,...checks,lead:lead(),fixes:fixes(),confirm:true,basis:preview()?.basis,instruction:note(),note:note()},()=>{preview.set(null);note.set("")})
 };
 return <View style={{gap:7}}>
  <If when={!manual()}><View style={line}><Button id="impact-preview" label="核对影响并继续…" action={()=>{rev.set(r().rev);overrides.set(null);editing.set(false);c.mission("previewRecovery",args(),v=>preview.set(v))}}/></View></If>
  <If when={manual()||preview()&&rev()===r().rev}>
   <If when={!manual()}>
    <Text style={text(12,520)}>{preview()?.valid&&!note()&&!overrides()?"可沿用 "+preview()?.keep+" 项检查，重新执行未通过项。":"将重新验证当前文件、要求和审查结论。"}</Text>
    <Each of={preview()?.criteria||[]}>{i=><Text style={muted(12)}>· {i().title}</Text>}</Each>
    <Text style={muted(11)}>保留已完成的 {r().changes||0} 处改动与已用额度。新增指令交给选定的执行者，检查和委派重新核对授权。</Text>
    <View style={line}>
     <Selector choice id="resume-lead" label={"后续 · "+nameOf(lead())} options={()=>r().policy.allowed.map(h=>({label:nameOf(h),checked:h===lead(),onSelect:()=>lead.set(h)}))}/>
     <If when={r().policy.access==="ask"}><Selector choice id="resume-fixes" label={"修复上限 "+fixes()} options={()=>[0,1,2,3,5,10].filter(i=>i>=r().fixes).map(i=>({label:String(i),checked:fixes()===i,onSelect:()=>fixes.set(i)}))}/></If>
    </View>
    <If when={lead()!==r().lead}><Text style={text(12,520,t().warning)}>更换后将向新执行者发送任务原文、决定、修改和检查记录。两人参与实施后可能没有独立审查人。请填写后续要求。</Text></If>
    <If when={r().policy.depth==="deliver"&&r().policy.profileRoot}>
     <View style={line}><Button id="resume-checks" label={editing()?"收起检查":"调整检查…"} action={()=>editing.set(!editing())}/></View>
     <If when={editing()}><Checks value={overrides()||r().policy} patch={change} found={[]} criteria={preview()?.criteria||[]}/></If>
    </If>
    <SwitchRow id="extend-recovery" label="增加 3 轮、2 次调用和 15 分钟" on={extra()} action={()=>extra.set(!extra())}/>
   </If>
   <View style={line}><Input accessibilityLabel={manual()?"填写人工验收依据":"可补充下一步要求"} cleanable={false} testID="resume-note" style={field()} placeholder={manual()?"填写人工验收依据":"可补充下一步要求"} value={note()} onChange={e=>note.set(e.value)}/></View>
   <View style={line}><Button primary id="resume-confirm" label={manual()?"确认验收":note()?"调整后继续":"重新核对并继续"} disabled={c.pending()||overrides()?.checks?.some(r=>!r.line.trim())||(manual()||lead()!==r().lead)&&!note().trim()} action={submit}/></View>
  </If>
 </View>
}
export function Summary(p:{c:Client;turn:number}){
 const expanded=signal<number|null>(null);
 const c=p.c,r=computed(()=>c.coordination().runs.find(x=>x.session===c.sid()&&(x.origin===p.turn||x.workTurn===p.turn||x.steps?.some(y=>y.turn===p.turn))));
 return <Scroll style={{flex:1}} contentStyle={{padding:16}}>
  <View style={{gap:12}}>
   <Text style={text(16,600)}>{r()?.title||c.activeGoal()?.title||"任务详情"}</Text>
   <If when={r()}>{m=><>
    <Text style={text(13,540)}>{m().reason}</Text>
    <Text style={muted(12)}>{nameOf(m().lead)} · {m().used}/{m().policy.rounds} 轮 · {m().changes||0} 处改动</Text>
    <If when={m().plan}><Text style={text(13,500)}>计划</Text><Text style={text(13)}>{m().plan?.steps}</Text></If>
    <Each of={m().receipts||[]}>{(v,index)=><Card style={{gap:8,padding:12}}>
     <Text style={text(13,550,v().ok?t().copy:t().warning)}>{v().ok?"通过":v().empty?"无用例":"未通过"} · {v().line}</Text>
     <If when={expanded()===index()||!v().ok}><Text style={muted(12)}>{v().body.slice(0,4000)}</Text></If>
     <View style={line}>
      <If when={v().ok}><Button label={expanded()===index()?"收起":"检查输出"} action={()=>expanded.set(expanded()===index()?null:index())}/></If>
      <If when={v().turn}><Button label="定位原始输出" action={()=>c.jumpTurn(c.sid(),v().turn!)}/></If>
     </View>
    </Card>}</Each>
    <Each of={m().criteria||[]}>{i=><Button label={"验收 · "+i().title} action={()=>c.openResult(i().anchor,"验收")}/>}</Each>
    <If when={m().review}><Text style={text(13)}>{m().review?.evidence}</Text></If>
    <Text style={text(13,550)}>运行记录</Text>
    <Each of={m().log}>{e=><Text style={muted(12)}>{new Date(e().time*1000).toLocaleTimeString()}　{e().text}</Text>}</Each>
   </>}</If>
  </View>
 </Scroll>
}
