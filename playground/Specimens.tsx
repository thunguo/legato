import { actionLayout, codeMetrics, diffStyles } from "../ui/design";
import {Button as ActionButton} from "nsh-longbridge";
import {View,Text,Scroll,signal,computed} from "nsh";
import {Input} from "nsh-longbridge";
import {DiffView} from "nsh/base";
import { row, Button, Icon, muted, text, theme as t, design } from "../ui/common";
import {Segments} from "../ui/controls";
import {OptionRow,Identity,NodeFace,SwitchRow,Transcript} from "../ui/patterns";
import {RunViews,PhaseMark} from "../ui/runViews";
import {inputStyle,panelStyle} from "../ui/design";
import type {Ticket} from "../ui/coordination";
import type {Scene,Subject} from "./scenario";

export const isSpecimen=(s:Subject)=>["trail","tree","time","team","choice","node","output","options","type"].includes(s);
const steps=(index:number,long:boolean):Ticket[]=>{
 const base=Date.UTC(2026,3,1,1,20)/1000;
 function ticket(turn:number,kind:string,harness:string,state:string,start:number|null,end:number|null,node?:string):Ticket{
   return {turn,kind,harness,state,node,claimed:start===null?0:1,created:base+(start??40),
     start:start==null?null:base+start,end:end==null?null:base+end};
 }
 return [
  ticket(42,"main","claude","done",0,17),
  ticket(43,"node","claude","done",18,35,long?"保留 2.3 及更早版本的旧客户端登录字段并补充回归测试":"兼容旧版"),
  ticket(44,"check","codex","done",18,27),
  ticket(45,"review","codex",["running","waiting","failed","done"][index],36,index<2?null:47),
  ...(index===1?[ticket(46,"repair","claude","queued",null,null)]:[])
 ];
};
export function Specimens(p:{scene:Scene;kind:Subject;long:boolean}){
 const mode=signal(0),selected=signal(-1),note=signal(""),saved=signal(false),toggle=signal(true);
 const log=(v:string)=>p.scene.record("预览",v);
 const sample=computed(()=>steps(mode(),p.long));
 const title=()=>p.long?"保留 2.3 及更早的客户端协议，兼容原有密码登录校验及接口响应格式":"保留旧客户端兼容性";
 const state=()=>["running","waiting","failed","done"][mode()];
 function Modes(){
  return <Segments compact id="sample-state" label="阶段" options={["运行","等待","失败","完成"]} selected={mode()}
   change={i=>{mode.set(i);log(state())}}/>;
 }
 return <Scroll style={{width:"100%",flex:1}} contentStyle={{flexGrow:1,alignItems:"center",justifyContent:"center",padding:16}}>
  <View style={{...panelStyle(),width:"100%",maxWidth:556,gap:14,padding:16,boxShadow:t().shadow}}>
   <If when={["trail","tree","time"].includes(p.kind)}>
    <View style={{...row,gap:9}}><Icon name="git_branch" size={17}/><Text style={{...text(14,590),flex:1,numberOfLines:1}}>{title()}</Text><PhaseMark state={state()}/></View>
    <Modes/>
    <RunViews initial={["trail","tree","time"].indexOf(p.kind)} lead="claude" steps={sample()} now={Date.UTC(2026,3,1,1,20,47)/1000}
     log={sample().map(v=>({time:v.created,text:"#"+v.turn+" · "+v.kind+" · "+v.state}))}/>
   </If>
   <If when={p.kind==="team"}>
    <Segments id="agents" label="执行方式" options={["单人","并行","多实例"]} selected={mode()} change={i=>{mode.set(i);log("切换执行者")}}/>
    <Identity title="A · Codex" state="done" label="已返回" icon="codex"/>
    <Text style={text(13)}>{title()}</Text>
    <If when={mode()>0}>
     <Identity title={mode()===1?"B · Claude Code":"B · Codex"} state="running" label="执行中" icon={mode()===1?"claude":"codex"}/>
    </If>
    <If when={mode()===2}><Identity title="C · Claude Code" state="waiting" label="等待回答" icon="claude"/></If>
   </If>
   <If when={p.kind==="choice"}>
    <Text style={text(14,580)}>本轮需要兼容哪些版本？</Text>
    <Each of={[title(),"仅支持新接口"]} key="index">{(v,i)=>
     <OptionRow id={"pick-answer-"+i()} label={v()} detail={i()?"变更调用方式":"沿用当前返回格式"} disabled={saved()}
      on={selected()===i()} choose={()=>{selected.set(i());log(v())}}/>
    }</Each>
    <Input accessibilityLabel="补充要求…" cleanable={false} testID="sample-note" style={inputStyle()} readonly={saved()} value={note()} placeholder="补充要求…" onChange={e=>note.set(e.value)}/>
    <View style={row}><Text style={{...muted(),flex:1}}>{saved()?"已模拟提交":"仅限本地预览"}</Text>
     <Button id="sample-confirm" primary disabled={selected()<0} label={saved()?"模拟过期":"确认"} action={()=>{saved.set(!saved());log(saved()?"已提交":"需要重新确认")}}/>
    </View>
   </If>
   <If when={p.kind==="node"}>
    <Modes/>
    <ActionButton variant="ghost" size="sm" testID="sample-node" accessibilityLabel="选择画布节点" onPress={()=>{toggle.update(v=>!v);log("选择节点")}} selected={toggle()}
      style={[actionLayout.stack, {width:190,alignSelf:"center",gap:7,padding:12,borderWidth:1,
        borderColor:toggle()?t().primary:t().border,backgroundColor:toggle()?t().faint:t().raised}]}>
     <NodeFace zoom={1} icon="codex" title={title()} agent="Codex" condition="全部成功" status={["执行中","待确认","失败","完成"][mode()]} color={[t().primary,t().warning,t().danger,t().success][mode()]}/>
    </ActionButton>
   </If>
   <If when={p.kind==="output"}>
    <Segments id="output" label="证据" options={["命令","修改","失败","未知"]} selected={mode()} change={i=>{mode.set(i);log("切换证据")}}/>
    <If when={mode()===1} else={<View style={{gap:9}}>
      <PhaseMark state={["done","done","failed","unknown"][mode()]}/>
      <Transcript value={"$ pnpm test login\n"+(p.long?"src/authentication/legacy/compatibility/login.test.ts\n".repeat(6):"")+
        (mode()===0?"✓ 14 tests passed":mode()===2?"✗ login: expected false, got null":"连接中断，未收到退出状态")}/>
    </View>}>
     <DiffView {...codeMetrics} styles={diffStyles()} oldValue="return null" newValue="return false" lineNumbers layout="unified" softWrap style={{height:110}}/>
    </If>
   </If>
   <If when={p.kind==="options"}>
    <Identity title="每日代码审查" icon="timer" state={toggle()?"running":"blocked"} label={toggle()?"已启用":"已暂停"}/>
    <Text style={muted()}>工作日 09:00 · Codex · 只读</Text>
    <SwitchRow id="switch-rule" label={p.long?title():"启用自动化"} on={toggle()} action={()=>{toggle.update(v=>!v);log(toggle()?"启用":"暂停")}}/>
   </If>
   <If when={p.kind==="type"}>
    <Text style={text(design.type.heading,610)}>Legato 工作台</Text>
    <Text style={text(design.type.message)}>今天从哪里开始？</Text>
    <Text style={muted(design.type.detail)}>按下 {design.motion.press} ms · 展开 {design.motion.reveal} ms</Text>
    <View style={{...row,gap:14}}><Each of={["git_branch","terminal","layers","file_diff","inbox","settings"]}>{v=><Icon name={v()} size={18}/>}</Each></View>
    <SwitchRow id="motion-example" on={toggle()} label="测试过渡" action={()=>toggle.update(v=>!v)}/>
   </If>
  </View>
 </Scroll>
}
