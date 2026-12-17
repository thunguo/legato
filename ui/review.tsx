import {View,Text,Scroll,signal,untracked} from "nsh";
import {Input} from "nsh/base";
import {Selector} from "./navigationMenu";
import {type Client,type Review,type ReviewPolicy,nameOf,folderName,request} from "./client";
import {ring,row,card,theme as t,text,muted,Button,Icon,IconButton} from "./common";

const stage=(s:string)=>s==="fix"?"修复":s==="check"?"测试":"审查";
export function ReviewSettings(p:{c:Client}){
  const {c}=p;
  const root=c.projectRoot();
  const policy=signal<ReviewPolicy|null>(null),saved=signal(false),original=signal<ReviewPolicy|null>(null);
  function patch(v:Partial<ReviewPolicy>){saved.set(false);policy.set({...policy()!,...v});c.reviewsDraft.set(root,policy()!);}
  function save(){
    void c.act("review",{action:"save",root,policy:policy()},(result:ReviewPolicy)=>{c.reviewsDraft.delete(root);original.set(result);policy.set(result);saved.set(true)});
  }
  untracked(()=>void request<ReviewPolicy>("review",{action:"policy",root,_space:c.desk().id}).then(v=>{original.set(v);policy.set(c.reviewsDraft.get(root)||v)}).catch(e=>c.error.set(e.message)));
  const choices=()=>c.agents().filter(h=>h!=="pi");
  return <If when={policy()}>{rule=>
    <View style={{gap:16}}>
      <View style={{...row,gap:10}}>
        <View style={{flex:1,gap:5}}>
          <Text style={text(17,600)}>持续自动审查</Text>
          <Text style={{...muted(13),lineHeight:20}}>会话完成修改或合入候选后，自动检查本项目的变更。</Text>
        </View>
        <Button id="reviews-enable" label={rule().enabled===original()?.enabled?(rule().enabled?"已开启":"已关闭"):(rule().enabled?"当前关闭 · 待开启":"当前开启 · 待关闭")} icon={rule().enabled?"check":undefined} primary={rule().enabled} action={()=>patch({enabled:!rule().enabled})}/>
      </View>
      <View style={card()}>
        <Each of={["developer","reviewer"] as const}>{role=>
          <View style={{...row,gap:8}}>
            <Text style={{...text(13,550),flex:1}}>{role()==="developer"?"负责修复":"负责审查"}</Text>
            <Selector id={"reviews-"+role()} label={nameOf(rule()[role()])} icon={rule()[role()]} options={()=>(role()==="developer"?choices():c.agents()).map(h=>({label:nameOf(h),checked:h===rule()[role()],onSelect:()=>patch({[role()]:h})}))}/>
          </View>
        }</Each>
        <View style={{height:1,backgroundColor:t().line}}/>
        <View style={{...row,gap:8}}>
          <Text style={{...text(13,550),flex:1}}>每轮检查</Text>
          <Selector id="reviews-command" label={rule().command||"不运行测试"} options={()=>["","cargo test","cargo check","npm test","npm run build","python3 -m unittest"].map(command=>({label:command||"不运行测试",checked:command===rule().command,onSelect:()=>patch({command,approveCheck:false})}))}/>
        </View>
        <If when={rule().command}>
          <View focusVisibleStyle={ring(true)} role="button" testID="reviews-grant" onPress={()=>patch({approveCheck:!rule().approveCheck})} style={{...row,gap:9}}>
            <View style={{height:16,width:16,borderRadius:4,borderColor:t().border,borderWidth:1,backgroundColor:rule().approveCheck?t().blue:t().fill}}><If when={rule().approveCheck}><Icon name="check" color={t().paper} size={14}/></If></View>
            <Text style={{...muted(),flex:1}}>预授权此命令，仅在受限环境执行。</Text>
          </View>
        </If>
        <View style={{...row,gap:6}}>
          <Text style={{...text(13,550),flex:1}}>最多修复</Text>
          <IconButton id="reviews-less" icon="chevron_left" label="减少一轮" action={()=>patch({limit:Math.max(1,rule().limit-1)})}/>
          <Text style={text(13,550)}>{rule().limit} 轮</Text>
          <IconButton id="reviews-more" icon="chevron_right" label="增加一轮" action={()=>patch({limit:Math.min(10,rule().limit+1)})}/>
        </View>
        <View focusVisibleStyle={ring(true)} role="button" testID="reviews-auto-fix" onPress={()=>patch({autoFix:!rule().autoFix})} style={{...row,gap:9}}>
          <View style={{height:16,width:16,borderRadius:4,borderColor:t().border,borderWidth:1,backgroundColor:rule().autoFix?t().blue:t().fill}}><If when={rule().autoFix}><Icon name="check" color={t().paper} size={14}/></If></View>
          <Text style={{...muted(12),lineHeight:18,flex:1}}>原任务允许自动写入时，允许自动修复原任务修改过的文件。其他修改仍需审批。</Text>
        </View>
      </View>
      <Text style={{...muted(12),lineHeight:20}}>审查和修复会把本轮要求、补丁与检查记录交给所选执行者，可能消耗额度。通过后发送通知。无法验证结果或达到上限时，交给收件箱处理。</Text>
      <View style={{...row,gap:12}}>
        <Text style={{...muted(12),flex:1}}>{saved()?"设置已保存":rule().rev?"更改设置会结束本项目未完成的审查。":"仅对保存后的新修改生效。"}</Text>
        <Button id="reviews-save" primary label={rule().enabled===original()?.enabled?"保存设置":rule().enabled?"保存并开启":"保存并关闭"} disabled={c.pending()||saved()} action={save}/>
      </View>
    </View>
  }</If>;
}

export function ReviewCard(p:{c:Client;r:Review;inbox?:boolean}){
  const {c}=p;
  const r=()=>p.r;
  const expand=signal(!!p.inbox),note=signal(""),history=signal(false);
  const need=()=>r().state==="decision";
  const ongoing=()=>r().state==="active"||r().state==="ready";
  const tone=()=>need()?t().orange:r().state==="passed"?t().green:ongoing()?t().blue:t().muted;
  const status=()=>need()?"需要决定":r().state==="passed"?"已通过":r().state==="stopped"?"已停止":r().waiting?"等待审批":stage(r().stage)+"中";
  function action(action:string){
    void c.act("review",{action,id:r().id,revision:r().revision,note:note()});
  }
  return <View style={{...card(),gap:10,padding:p.inbox?16:12}}>
    <View style={{...row,gap:6}}>
      <View focusVisibleStyle={ring(true)} role="button" testID={"review-"+r().id} onPress={()=>expand.set(!expand())} style={{...row,gap:7,flex:1}}>
        <Icon name={need()?"circle_alert":r().state==="passed"?"check":"activity"} color={tone()} size={15}/>
        <Text style={text(13,550)}>持续审查</Text>
        <Text style={text(12,500,tone())}>{status()}</Text>
        <Text style={{...muted(11),numberOfLines:1,flex:1}}>修复 {r().round} / {r().policy.limit}</Text>
        <Icon name={expand()?"chevron_down":"chevron_right"} size={13}/>
      </View>
      <If when={!p.inbox&&(need()||r().waiting&&ongoing())}><Button label="去收件箱" action={()=>c.openInbox(need()?{key:"review-"+r().id}:{session:r().owner})}/></If>
    </View>
    <If when={p.inbox}><Text style={muted()}>{folderName(r().root)} · {c.data().sessions.find(s=>s.session===r().owner)?.title} · #{r().origin}</Text></If>
    <If when={r().reason&&r().state!=="passed"}><Text style={{...text(13,500,tone()),lineHeight:20}}>{r().reason}</Text></If>
    <If when={r().summary}><Text style={{...text(13,400,t().copy),lineHeight:20,numberOfLines:expand()?undefined:2}}>{r().summary}</Text></If>
    <If when={expand()}>
      <Text style={muted(12)}>{nameOf(r().policy.developer)} 修复 · {nameOf(r().policy.reviewer)} 审查</Text>
      <Each of={r().issues}>{issue=>
        <View focusVisibleStyle={ring(true)} role="button" testID={"issue-"+r().id+"-"+issue().line} onPress={()=>{
          if(c.sid()!==r().owner||p.inbox)c.switchTo(r().owner);
          c.locate(r().root,issue().path,issue().line,issue().version,issue().message)
        }} style={{borderRadius:9,gap:6,backgroundColor:t().fill,padding:11}}>
          <Text style={text(12,550,t().blue)}>{issue().path} · L{issue().line}  ↗</Text>
          <Text style={{...text(13),lineHeight:20}}>{issue().message}</Text>
        </View>
      }</Each>
      <If when={r().test}><Text style={{...muted(12),lineHeight:18,numberOfLines:5}}>{r().test}</Text></If>
      <View style={{...row,gap:7,flexWrap:"wrap"}}>
        <Button label={history()?"收起证据":"修改和检查记录"} action={()=>history.update(v=>!v)}/>
        <If when={ongoing()}><Button label="停止审查" action={()=>action("stop")}/></If>
      </View>
      <If when={history()}>
        <Scroll style={{maxHeight:270,backgroundColor:t().fill,borderRadius:9}} contentStyle={{gap:12,padding:11}}>
          <Each of={r().changes}>{change=>
            <Each of={change().patches}>{edit=>
              <View selectable><Text style={{...text(12),fontFamily:"Menlo",lineHeight:18}}>#{change().turn||"磁盘"} · {edit().body}</Text></View>
            }</Each>
          }</Each>
          <Each of={r().log}>{e=>
            <View selectable style={{gap:5}}>
              <Text style={muted(11,550)}>#{e().turn} · {stage(e().stage)} · {e().files.map(f=>f.path+" V"+f.version).join(" / ")}</Text>
              <Text style={{...text(12),lineHeight:18}}>{e().reply||e().error}</Text>
            </View>
          }</Each>
        </Scroll>
      </If>
    </If>
    <If when={p.inbox&&need()}>
      <Input value={note()} testID="review-note" placeholder="补充要求或调整修复范围…" onChange={e=>note.set(e.value)} multiline style={{...text(13),height:56,padding:9,borderRadius:9,backgroundColor:t().fill}}/>
      <View style={{...row,gap:8,justifyContent:"flex-end",flexWrap:"wrap"}}>
        <Button label="保留结果并停止" id={"review-stop-"+r().id} action={()=>action("stop")}/>
        <Button primary label="按当前版本复核，最多再修一轮" id={"review-next-"+r().id} action={()=>action("continue")}/>
      </View>
    </If>
  </View>;
}
