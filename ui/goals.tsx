import {View,Text,Scroll,signal,computed} from "nsh";
import {Input} from "nsh/base";
import {type Client,type IssuePick,nameOf} from "./client";
import {Button,IconButton,fieldFocus,muted,text,row,theme as t,ring} from "./common";
import {Selector} from "./navigationMenu";

const line={...row,gap:6};
const surface=()=>({gap:7,borderRadius:12,padding:10,backgroundColor:t().fill});
const caption=(i:IssuePick)=>"#"+i.anchor+" · 第 "+i.group+" 批 · "+nameOf(i.harness)+" · "+i.issue.path+":"+i.issue.line+(i.stale?" · 需复审":"");

function Editor(p:{c:Client}){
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
     <Text style={{...text(13,600),flex:1}}>会话任务</Text>
     <If when={c.goalId()&&tasks().length>1}>
       <Selector id="goal-merge" plain label="合并到…" options={()=>tasks().filter(g=>g.id!==c.goalId()).map(g=>({label:g.title,onSelect:()=>merge.set(g.id)}))}/>
     </If>
     <IconButton id="goal-close" label="关闭任务管理" icon="x" action={()=>c.goalOpen.set(false)}/>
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
     <Input autoFocus autoCorrect={false} testID="goal-title" focusStyle={fieldFocus()} placeholder="新任务名称" value={title()} onChange={e=>title.set(e.value)}
       style={{...text(13),flex:1,minWidth:72,height:32,borderRadius:8,paddingHorizontal:9,backgroundColor:t().hover,placeholderColor:t().muted,caretColor:t().blue}}/>
     <Button primary id="goal-create" label={selected()?"拆为新任务":"创建任务"} disabled={!title().trim()||c.pending()} action={()=>save(selected()?"split":"create")}/>
   </View>
   <Text style={muted(11)}>{selected()?"所选记录与关联的审查、修复将一起移动。":"每个任务保留独立草稿和上下文，所有消息仍在这条时间线上。"}</Text>
 </View>;
}

export function Goals(p:{c:Client}){
 const c=p.c,goals=computed(()=>c.current()?.goals);
 return <If when={c.sid()}>
   <If when={goals()?.items.length}>
     <View style={{...line,paddingHorizontal:6}}>
       <Selector id="goal-switch" plain label={c.activeGoal()?.title||"普通对话"} options={()=>[
        {label:"普通对话",checked:!c.goalId(),onSelect:()=>c.changeGoal("switch",{target:0})},
        ...(goals()?.items||[]).map(g=>({label:g.title+(g.running?" · "+g.running+" 项进行中":""),checked:c.goalId()===g.id,onSelect:()=>c.changeGoal("switch",{target:g.id})}))
       ]}/>
       <If when={c.activeGoal()}>{g=>
         <Text style={{...muted(11),flex:1,numberOfLines:1}}>{g().turns.length} 轮 · {g().flows.length} 张图{g().running?" · 进行中 "+g().running:""}</Text>
       }</If>
       <If when={c.activeGoal()?.reviews.length}>
         <Selector id="goal-results" plain label="验收" options={()=>c.activeGoal()!.reviews.map(id=>({label:"查看 #"+id+" 的验收",onSelect:()=>c.openResult(id,"验收")}))}/>
       </If>
       <Button id="goal-edit" label="管理" action={()=>c.goalOpen.update(v=>!v)}/>
     </View>
   </If>
   <If when={goals()?.suggestion}>{s=>
     <View style={line}>
       <Text style={{...muted(12),flex:1,numberOfLines:1}}>建议建立任务 · {s().title}</Text>
       <Button label="创建" disabled={c.current()?.turns.find(v=>v.turn===s().turn)?.state!=="done"} action={()=>c.changeGoal("create",{title:s().title,turns:[s().turn]})}/>
       <IconButton icon="x" label="忽略建议" action={()=>c.changeGoal("dismiss",{turn:s().turn})}/>
     </View>
   }</If>
   <If when={c.goalOpen()}><Editor c={c}/></If>
   <If when={c.matchChoices().length}>
     <View style={surface()}>
       <View style={line}>
         <Text style={{...text(13,600),flex:1}}>你说的是哪一批的第 {c.matchChoices()[0]?.position} 条？</Text>
         <IconButton icon="x" label="取消选择" action={c.clearMatch}/>
       </View>
       <Scroll style={{height:Math.min(168,c.matchChoices().length*56)}}>
         <Each of={c.matchChoices()}>{v=>
           <View testID={"goal-issue-"+v().id} role="button" focusVisibleStyle={ring(true)} onPress={()=>c.chooseIssue(v())}
             style={{height:56,paddingHorizontal:8,justifyContent:"center",gap:3,borderRadius:8}} hoverStyle={{backgroundColor:t().hover}}>
             <Text style={{...muted(11),numberOfLines:1}}>{caption(v())}</Text>
             <Text style={{...text(13),numberOfLines:1}}>{v().issue.message}</Text>
           </View>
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
