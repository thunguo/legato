import { radii, actionLayout } from "./design";
import { Button as ActionButton, Input } from "nsh-longbridge";

import { inlineField } from "./formControls";
import { View, Text, Scroll, signal, computed } from "nsh";

import {type Client,type IssuePick,nameOf} from "./client";
import { Button, IconButton, muted, text, row, theme as t } from "./common";
import {Selector} from "./navigationMenu";

const line={...row,gap:6};
const surface=()=>({gap:7,borderRadius:radii.sheet,padding:10,backgroundColor:t().fill});
const caption=(i:IssuePick)=>"#"+i.anchor+" · 第 "+i.group+" 批 · "+nameOf(i.harness)+" · "+i.issue.path+":"+i.issue.line+(i.stale?" · 需复审":"");

export function TaskEditor(p:{c:Client}){
 const c=p.c,title=c.goalTitle,turns=signal<number[]>([]),flows=signal<number[]>([]),merge=signal(0);
 const tasks=()=>c.current()?.goals?.items||[];
 const selected=()=>turns().length+flows().length;
 const eligible=(id:number)=>!id||id===c.goalId();
 const toggle=(a:number[],id:number)=>a.includes(id)?a.filter(v=>v!==id):[...a,id];
 const save=(action:string)=>c.changeGoal(action,{target:c.goalId(),title:title().trim(),turns:turns(),flows:flows()});
 const options=()=>[
   ...(c.current()?.turns||[]).filter(v=>eligible(c.owner(v.turn))&&!["running","waiting","queued","blocked"].includes(v.state)).reverse().map(v=>({
     label:"#"+v.turn+"  "+v.prompt.slice(0,32),checked:turns().includes(v.turn),onSelect:()=>turns.update(a=>toggle(a,v.turn))})),
   ...c.wf.items().filter(f=>eligible(c.owner(undefined,f.id))).map(f=>({
     label:"工作流 · "+f.title,checked:flows().includes(f.id),onSelect:()=>flows.update(a=>toggle(a,f.id))}))
 ];
 return <View style={surface()}>
   <View style={line}>
     <Text style={{...text(13,600),flex:1}}>{c.activeGoal()?.title||"普通对话"}</Text>
     <If when={c.goalId()&&tasks().length>1}>
       <Selector id="goal-merge" plain label="合并到…" options={()=>tasks().filter(g=>g.id!==c.goalId()).map(g=>({label:g.title,onSelect:()=>merge.set(g.id)}))}/>
     </If>
   </View>
   <If when={merge()}>
     <View style={line}>
       <Text style={{...muted(12),flex:1}}>将当前任务的所有记录移入「{tasks().find(g=>g.id===merge())?.title}」</Text>
       <Button label="取消" action={()=>merge.set(0)}/>
       <Button label="确认合并" action={()=>c.changeGoal("merge",{target:merge()})}/>
     </View>
   </If>
   <View style={line}>
     <Selector id="goal-members" label={selected()?"已选 "+selected()+" 项":"选择轮次或工作流"} options={options} empty={()=>c.error.set("暂无可关联的已结束轮次或工作流")}/>
     <If when={c.goalId()&&selected()}><Button id="goal-link" label="归入当前任务" action={()=>save("link")}/></If>
   </View>
   <View style={line}>
     <Input accessibilityLabel={c.goalId()?"任务名称":"新任务名称"} cleanable={false} autoFocus autoCorrect={false} testID="goal-title" placeholder={c.goalId()?"任务名称":"新任务名称"} value={title()} onChange={e=>title.set(e.value)}
       style={{...inlineField(),minWidth:72}}/>
     <If when={c.goalId()&&!selected()}><Button id="goal-rename" disabled={!title().trim()||c.pending()} label="重命名" action={()=>c.changeGoal("rename",{title:title().trim(),target:c.goalId()})}/></If>
     <Button primary id="goal-create" label={selected()?"拆为新任务":"创建任务"} disabled={!title().trim()||c.pending()} action={()=>save(selected()?"split":"create")}/>
   </View>
   <Text style={muted(11)}>{selected()?"所选记录与关联的审查、修复将一起移动。":"每个任务保留独立草稿和上下文，所有消息仍在这条时间线上。"}</Text>
 </View>;
}

export function TaskSteps(p:{c:Client}){
 const {c}=p;
 return <>
   <If when={c.coordination().plan}>{v=>
    <View style={surface()}>
     <Text style={text(13,560)}>{v().title}</Text>
     <Text style={text(12)}>{v().steps}</Text>
     <If when={v().criteria}><Text style={muted(12)}>建议验收 · {v().criteria}</Text></If>
     <View style={{...line,flexWrap:"wrap"}}>
      <Button id="goal-use" label="放入输入框调整" disabled={!!c.draft().trim()} action={()=>{c.draft.set([v().title,v().steps,v().criteria].filter(Boolean).join("\n"));c.organizer.set("")}}/>
      <Button id="goal-detach" label="解除关联" action={()=>{c.changeGoal("detach",{turn:v().turn});c.organizer.set("")}}/>
     </View>
     <Text style={muted(11)}>解除后回到普通对话，已有执行和记录仍归原任务。</Text>
    </View>
   }</If>
 </>;
}

export function Goals(p:{c:Client}){
 const c=p.c,goals=computed(()=>c.current()?.goals),plan=computed(()=>c.coordination().plan),items=computed(()=>c.current()?.tasks?.items||[]);
 return <If when={c.sid()}>
   <If when={goals()?.items.length&&!c.organizer()}>
     <View style={{...line,paddingHorizontal:6}}>
       <Selector id="goal-switch" plain label={c.activeGoal()?.title||"普通对话"} options={()=>[
        {label:"普通对话",checked:!c.goalId(),onSelect:()=>c.changeGoal("switch",{target:0})},
        ...(goals()?.items||[]).map(g=>({label:g.title+(g.running?" · "+g.running+" 项进行中":""),checked:c.goalId()===g.id,onSelect:()=>c.changeGoal("switch",{target:g.id})}))
       ]}/>
       <If when={c.activeGoal()}>{g=>
         <Text style={{...muted(11),flex:1,numberOfLines:1}}>{g().running?"进行中":""}</Text>
       }</If>
       <If when={c.activeGoal()?.reviews.length}>
         <Selector id="goal-results" plain label="验收" options={()=>c.activeGoal()!.reviews.map(id=>({label:"查看 #"+id+" 的验收",onSelect:()=>c.openResult(id,"验收")}))}/>
       </If>
       <If when={plan()||items().length}><Button id={items().length?"show-tasks":"goal-plan"} label={items().length?"步骤 "+items().filter(i=>i.status==="completed").length+" / "+items().length:"查看计划"} action={()=>c.organizer.set("tasks")}/></If>
       <IconButton id="goal-edit" icon="ellipsis" label="任务与进度" action={()=>{c.organizer.set("goals")}}/>
     </View>
   </If>
   <If when={goals()?.suggestion}>{s=>
     <View style={line}>
       <Text style={{...muted(12),flex:1,numberOfLines:1}}>{s().title}</Text>
       <Button label="单独跟进" disabled={c.current()?.turns.find(v=>v.turn===s().turn)?.state!=="done"} action={()=>c.changeGoal("create",{title:s().title,turns:[s().turn]})}/>
       <IconButton icon="x" label="忽略建议" action={()=>c.changeGoal("dismiss",{turn:s().turn})}/>
     </View>
   }</If>
   <If when={c.matchChoices().length}>
     <View style={surface()}>
       <View style={line}>
         <Text style={{...text(13,600),flex:1}}>你说的是哪一批的第 {c.matchChoices()[0]?.position} 条？</Text>
         <IconButton icon="x" label="取消选择" action={c.clearMatch}/>
       </View>
       <Scroll style={{height:Math.min(168,c.matchChoices().length*56)}}>
         <Each of={c.matchChoices()}>{v=>
           <ActionButton variant="ghost" size="sm" testID={"goal-issue-"+v().id} onPress={()=>c.chooseIssue(v())}
      style={[actionLayout.stack, {height:56,paddingHorizontal:8,justifyContent:"center",gap:3}]}>
             <Text style={{...muted(11),numberOfLines:1}}>{caption(v())}</Text>
             <Text style={{...text(13),numberOfLines:1}}>{v().issue.message}</Text>
           </ActionButton>
         }</Each>
       </Scroll>
     </View>
   </If>
   <If when={c.issuePick()}>{v=>
     <View testID={"goal-picked-"+v().id} style={line}>
       <Text style={{...muted(12),flex:1,numberOfLines:2}}>{caption(v())} · {v().issue.message}</Text>
       <IconButton icon="x" label="移除意见选择" action={c.clearMatch}/>
     </View>
   }</If>
 </If>;
}
