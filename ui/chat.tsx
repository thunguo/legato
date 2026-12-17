import {composerBody,design} from "./design";
import {MissionBar} from "./mission";
import {ExecutionToggle,FailureDetail,StatusIcon} from "./executionView";
import {Segments} from "./controls";
import {type Operation, operationTitle,progressLabel,resultLabel} from "./execution";
import {composerSurface,StateLine} from "./surfaces";
import { Request, pendingLabel } from "./interaction";
import {Goals} from "./goals";
import {Organizer,Recovery} from "./continuity";
import {receiveFiles} from "./attachments";
import {ResultSummary} from "./results";
import {TurnActions} from "./turnActions";
import {Versions} from "./versions";
import {List,type ListRef} from "nsh";
import {ContextButton} from "./budget";
import {composerPicker} from "./recipients";
import {activityGroups,levelName,terminalReply} from "./workbench";
import {letter,accessName} from "./client";
import {ReviewCard} from "./review";
import { View, Text, Image, Scroll, Clipboard, signal, computed, effect, cleanup,
  type InputRef, type ScrollRef } from "nsh";
import { Attachments,Pin,References,SentImages } from "./references";
import { FlowCards,Source } from "./workflow";
import { RoundView } from "./team";
import { Permission } from "./options";
import { HarnessCallout, calloutGap, calloutHeight } from "./harnessCallout";
import { Input, TextView } from "nsh/base";
import { type Client, type InteractionActivity, type Harness, type Turn, type CodexStatus, nameOf, states,folderName } from "./client";
import { Button, Icon, IconButton, Hint, ring, motion, singleAction, column, row, center, theme as t, dark, muted, text } from "./common";
import Light from "../docs/design/reference/Legato-Light.svg";
import Dark from "../docs/design/reference/Legato-Dark.svg";

type Props={c:Client};

import {suggestions} from "./suggestions";

function Composer(p:Props) {
  const {c}=p;
  let input:InputRef|undefined;
  const focused=signal(false),height=signal(48);
  const focus=()=>input?.focus();
  // The run sheet owns the next click. Do not re-focus the composer behind it.
  effect(()=>{if(c.missionOpen())input?.blur()});
  const Picker=composerPicker(c,focus);
  const suggest=suggestions(c,()=>input,focused);
  const Choices=suggest.Choices;
  effect(()=>{
    const id=c.target(),content=c.draft(),sid=c.sid(),path=c.cwd(),access=c.access();
    if(id==="auto"&&content.trim()){
      const timer=setTimeout(()=>void c.previewRoute(),240);
      return ()=>clearTimeout(timer);
    }
  });
  effect(()=>{c.target();c.cwd();c.sid();void c.choicesForProject();});
  const canSend=()=>!suggest.composing()&&!c.importing()&&!c.importIssues().length&&!c.imageWarning()&&!c.classifying()&&c.ready()&&!!c.draft().trim()&&!c.pending()&&!c.missing()&&!c.data().draining;
  const running=computed(()=>c.jobs().find(j=>c.owner(j.turn)===c.goalId()&&!j.anchor&&(j.state==="running"||j.state==="waiting")));
  const stopping=()=>!!running()&&!c.draft().trim();
  const submit=singleAction(()=>{
    const job=running();
    if(stopping()&&job){if(!c.pending())void c.act("cancel",{id:job.turn})}
    else if(canSend())c.send();
  });
  effect(()=>{
    c.sid();
    const f=requestAnimationFrame(focus);
    return ()=>cancelAnimationFrame(f);
  });
  effect(()=>{if(!c.draft())height.set(48);});
  return <View style={{...column,gap:9}}>
    <MissionBar c={c}/>
    <Goals c={c}/>
    <Organizer c={c}/>
    <Choices/>
    <If when={c.desk().projects.length>1}><View focusVisibleStyle={ring(true)} role="button" testID="composer-projects" onPress={()=>c.manage()} style={{...row,gap:6,paddingHorizontal:10}}>
     <Icon name="folder" size={14} color={t().blue}/><Text style={text(12,550,t().blue)}>执行于 {folderName(c.desk().projects[0]||"")}</Text>
     <Text style={{...muted(),flex:1,numberOfLines:1}}>参考 {c.desk().projects.slice(1).map(folderName).join("、")}</Text><Icon name="chevron_down" size={12}/>
    </View></If>
    <If when={c.excluded().length}><View focusVisibleStyle={ring(true)} role="button" onPress={c.inspector} style={{...row,paddingHorizontal:9,gap:5}}>
      <Icon name="layers" size={13} color={t().blue}/><Text style={text(12,500,t().blue)}>本轮已排除 {c.excluded().length} 项</Text>
    </View></If>
    <If when={c.planning()}>
      <View style={{...row,gap:7,paddingHorizontal:8}}>
        <Icon name="git_branch" color={t().blue}/>
        <Text style={{...text(12,550,t().blue),flex:1,numberOfLines:1}}>{c.wf.intent()>0?"调整 · "+c.wf.current()?.title:"新工作流"} · {nameOf(c.target())} 拟图</Text>
        <IconButton icon="x" label="作为普通消息发送" action={()=>c.wf.intent.set(-2)}/>
      </View>
    </If>
    <If when={c.multi()&&c.mode()==="talk"}>
      <View style={{...row,paddingHorizontal:8,gap:6}}>
        <Icon name="activity" size={14}/><Text style={{...muted(),flex:1}}>{c.nextSpeaker()?"插话给当前讨论 · 下一位 "+letter(c.nextSpeaker()!.slot)+" · "+nameOf(c.nextSpeaker()!.prefs.harness):"只读讨论 · A · "+nameOf(c.team()[0]?.harness)+" 主持"}</Text>
        <If when={c.index()>0&&!c.inDiscussion()}><Button label={"由 "+letter(c.index())+" 主持"} action={c.host}/></If>
      </View>
    </If>
    <If when={c.lineDraft()}><View style={row}><Text style={{...muted(),flex:1}}>行级请求 · 已保留原草稿</Text><Button label="返回草稿" action={c.restoreLine}/></View></If>
    <If when={c.sid()&&c.budgetTargets().some(a=>!["codex","claude","auto"].includes(a.harness))}>
      <Text style={{...muted(11),paddingHorizontal:9}}>当前执行者不支持查回历史原文。可用「+」手动引用需要的材料。</Text>
    </If>
    <If when={c.transfer()}>
      <View style={{...row,gap:7,paddingHorizontal:10}}>
        <Icon name="corner_down_right" size={14} color={t().blue}/>
        <Text style={{...muted(),flex:1}}>{c.willCompact()?"长记录可能压缩":"原文转交"} · 将向 {c.multi()?"各实例":nameOf(c.target())} 补入 {c.transfer()} 条记录{c.target()==="claude"?"，按来源标注为文本":""}</Text>
      </View>
    </If>
    <If when={c.target()==="auto"&&c.draft().trim()}>
      <View style={{gap:4,paddingHorizontal:8}}>
        <If when={c.route()} else={<Text style={muted(12)}>正在匹配本机规则…</Text>}>{r=>
         <View style={{gap:5}}>
          <View style={{...row,gap:7,flexWrap:"wrap"}}>
           <Icon name={r().id} size={15}/><Text style={text(12,550,t().blue)}>{nameOf(r().id)}</Text>
           <Text style={{...muted(12),flex:1}}>{r().by?nameOf(r().by!)+" 推荐 · ":""}{r().reason}</Text>
           <If when={r().classifier}><Button id="smart-route" label={c.classifying()?"分类中…":"请 "+nameOf(r().classifier!)+" 分类"} disabled={c.classifying()} action={()=>void c.classify()}/></If>
           <Button label="固定本次选择" action={()=>c.select(r().id)}/>
          </View>
          <Text style={muted(11)}>{c.materials().length+" 份附件 · "+(c.cwd()?"项目":"独立会话")+" · 按当前上下文派发"}{r().fallback?" · 已授权备用 "+nameOf(r().fallback!):""}</Text>
          <If when={r().classifier}><Text style={muted(11)}>分类仅发送本条正文和候选 ID，可能消耗额度。</Text></If>
         </View>
        }</If>
      </View>
    </If>
    <If when={!c.staging()&&c.autoIntent()&&!c.wf.open()&&!c.materials().length}>
      <View style={{...row,gap:8,paddingHorizontal:9}}>
       <Icon name="timer" color={t().blue}/><Text style={{...muted(12),flex:1}}>发送后核对自动化草稿，确认启用才会定期执行</Text>
       <Button label="普通对话" action={()=>c.autoBypass.set(c.draft())}/>
      </View>
    </If>
    <If when={c.missing()}>
      <View style={{...row,gap:6,paddingHorizontal:8}}>
        <Icon name="circle_alert" color={t().orange}/><Text style={{...muted(),flex:1}}>{c.multi()?"":nameOf(c.target())+" · "}{c.missing()}</Text>
        <Button label="执行者设置" action={()=>c.go("hub")}/>
        <Button label="重新检测" action={()=>void c.refresh(true)}/>
      </View>
    </If>
    <If when={c.queue()}>
      <View style={{gap:9,borderRadius:15,backgroundColor:t().fill,padding:12}}>
        <StateLine icon="activity" tone="active" title="上一条任务仍在执行"
          detail={c.steerable()?"引导会补充到当前任务。排队会等待结果，并行会从当前进度独立开始。":c.choice().plan?"计划模式会等当前任务结束后再发送。":"排队会等待结果，并行会从当前进度独立开始。"}/>
        <View style={{...row,gap:6,flexWrap:"wrap",justifyContent:"flex-end"}}>
        <If when={c.steerable()}><Button id="steer" label="立即引导" action={c.steer}/></If>
        <If when={!c.choice().plan}><Button label="立即并行" id="run-now" action={()=>c.send(true,true)}/></If>
        <Button id="cancel-progress" label="取消" action={()=>{c.queue.set(false);focus()}}/>
        <If when={!c.multi()}><Button id="stage-in-flight" label="安排多条" action={()=>{c.queue.set(false);c.staging.set(true)}}/></If>
        <Button id="queue-progress" label="排队等结果" primary action={()=>c.send(true)}/>
        </View>
      </View>
    </If>
    <If when={c.importing()||c.imageWarning()}><Text style={{...text(12,480,c.importing()?t().muted:t().orange),paddingHorizontal:8}}>{c.importing()?"读取本机附件…":c.imageWarning()}</Text></If>
    <View testID="composer-box" ref={c.composerBox} onFileDragEnter={()=>c.into.set(true)} onFileDragLeave={()=>c.into.set(false)}
      onFileDrop={e=>{c.into.set(false);receiveFiles(c,e.files.flatMap(p=>p.file?[p.file]:[]),e.uris,e.files.some(f=>!f.file))}}
      style={composerSurface(focused(),c.into())}>
      <View style={composerBody()}>
        <If when={c.materials().length}><Attachments c={c} focus={focus}/></If>
        <If when={c.importIssues().length}>
          <Scroll style={{maxHeight:96}}>
            <Each of={c.importIssues()} key={v=>v.id}>{v=>
              <View style={{...row,gap:6,minHeight:38,paddingLeft:8}}>
                <Icon name="circle_alert" color={t().orange}/>
                <Text style={{...text(12,480,t().orange),flex:1,numberOfLines:2}}>{v().name} · {v().message}</Text>
                <If when={v().retry}><Button disabled={c.importing()} id={"retry-import-"+v().id} label="重试" action={()=>v().retry?.()}/></If>
                <IconButton icon="x" label="跳过此附件" action={()=>{const id=v().id;c.importIssues.update(a=>a.filter(x=>x.id!==id));focus()}}/>
              </View>
            }</Each>
          </Scroll>
        </If>
        <Input ref={v=>input=v} testID="composer" accessibilityLabel="消息" multiline autoFocus submitBehavior="submit"
          placeholder={c.planning()?(c.wf.intent()>0?"说说要调整哪些步骤…":"描述分工、执行顺序和完成条件…"):c.multi()?(c.inDiscussion()?"补充约束，或向下一位发言者提问…":c.mode()==="talk"?"想一起讨论什么？":c.latest()?.state==="choice"?"继续追问已选实例…":"发送给 "+c.team().length+" 个实例…"):c.sid()?("发消息给 "+nameOf(c.target())+"…"):"想从哪里开始？"}
          pasteMaxSize={4194304} pasteBehavior="report" onPaste={e=>{
            // On macOS Finder includes a plain-text list of absolute paths with file URLs.
            if(e.uris.length||e.files.length||e.tooLarge.length)receiveFiles(c,e.files,e.uris,!!e.tooLarge.length);
            else if(e.text&&!c.pending())input?.insertText(e.text);
          }}
          autoCorrect={false} readonly={c.pending()} value={c.draft()} onFocus={()=>focused.set(true)} onBlur={()=>focused.set(false)}
          onChange={e=>suggest.change(e.value)} onSelectionChange={e=>suggest.cursor.set(e.end)}
          onCompositionChange={e=>suggest.composing.set(e.composing)}
          onContentSizeChange={e=>height.set(Math.max(48,Math.min(154,Math.ceil(e.size.height))))}
          onSubmit={e=>suggest.submit(e.text)}
          style={{...text(design.type.input),height:height(),marginTop:9,marginHorizontal:9,backgroundColor:"transparent",
            borderWidth:0,padding:0,placeholderColor:t().muted,caretColor:t().blue}}/>
        <View style={{...row,gap:c.chatWidth()<510?1:4,flexWrap:"wrap",justifyContent:"flex-end"}}>
          <References c={c} focus={focus}/>
          <Picker/>
          <View style={{flex:1}}/>
          <If when={!c.planning()&&c.cwd()&&(!c.multi()||c.mode()!=="talk")}><Permission c={c}/></If>
          <If when={!c.sid()&&!c.planning()}>
            <View role="button" focusVisibleStyle={ring()} testID="compose-workflow" accessibilityLabel="工作流" onPress={()=>c.planWith(0)} style={{...row,gap:5,height:31,paddingHorizontal:5,borderRadius:7,...motion(90)}} hoverStyle={{backgroundColor:t().hover}}>
              <Icon name="workflow" size={16}/><If when={c.chatWidth()>470}><Text style={muted(13,500)}>工作流</Text></If>
            </View>
          </If>
          <If when={c.sid()||c.draft()||c.materials().length||c.planning()}><ContextButton c={c}/></If>
          <View testID={stopping()?"stop":"send"} role="button" accessibilityLabel={stopping()?"停止任务":c.staging()?"加入队列":"发送"}
            tooltip={<Hint label={c.importIssues().length&&!stopping()?"请重试或移除未导入的附件":stopping()?"停止任务":c.staging()?"加入队列，确认后执行":"回车发送，Shift + 回车换行"}/>}
            disabled={stopping()?c.pending():!canSend()} focusVisibleStyle={ring()} {...submit}
            style={{...center,...motion(100),marginLeft:c.chatWidth()<520?1:6,width:32,height:32,borderRadius:17,backgroundColor:stopping()?t().ink:canSend()?t().ink:t().line}}>
            <If when={stopping()} else={<Icon name={c.staging()?"plus":"arrow_up"} size={20} color={canSend()?t().paper:t().muted}/>}>
              <View style={{width:11,height:11,backgroundColor:t().paper,borderRadius:2}}/>
            </If>
          </View>
        </View>
      </View>
    </View>
  </View>;
}

function Copy(p:{value:string}) {
  const done=signal(false);
  let timer:number|undefined;
  cleanup(()=>clearTimeout(timer));
  async function copy(){
    try {
      if(await Clipboard.writeText(p.value)==="failed")return;
      done.set(true); clearTimeout(timer);timer=setTimeout(()=>done.set(false),1400);
    } catch {done.set(false);}
  }
  return <IconButton confirmed={done()} color={done()?t().green:undefined} icon={done()?"check":"copy"} label={done()?"已复制":"复制回复"} size={14} action={()=>void copy()}/>;
}

function TerminalMessage(p:{value:string}){
  const item=computed(()=>terminalReply(p.value));
  return <If when={item()} else={<Body value={p.value}/>}>{v=>
    <View selectable style={{gap:8}}>
      <Text style={{...text(15,400,t().copy),lineHeight:23}}>{v().reason||(v().command?"建议在终端运行以下命令":"没有建议执行的命令")}</Text>
      <If when={v().command}>
        <View style={{backgroundColor:t().fill,borderRadius:10,padding:12}}>
          <Text style={{...text(13,450),fontFamily:"Menlo",lineHeight:20}}>{v().command}</Text>
        </View>
      </If>
    </View>
  }</If>
}
function Body(p:{value:string;quote?:(text:string)=>void}) {
  return <TextView markdown={p.value} selectable onSelectionChange={e=>{if(e.text&&!e.dragging)p.quote?.(e.text)}} links="report" options={{math:true,html:false,images:false,links:false,preserveLineBreaks:true}}
    codeBlockLanguageLabel codeBlockScrollbar tableScrollbar
    styles={{root:{...text(15,400,t().copy),lineHeight:24},paragraph:{...text(15,400,t().copy),lineHeight:24},
      heading:{...text(17,600),lineHeight:26},code:{fontFamily:"Menlo",fontSize:13,color:t().blue},
      codeBlock:{backgroundColor:t().fill,padding:12,borderRadius:12},codeBlockCode:{...text(13),lineHeight:20,fontFamily:"Menlo"}}}/>;
}

function questionText(role:string,body:string) {
  try {
    const v=JSON.parse(body);
    if(role==="question") return v.map((f:{question:string})=>f.question).join("\n");
    return Object.values(v).flat().join("、");
  } catch {return body;}
}

const stages:Record<CodexStatus["phase"],string>={
  connecting:"正在连接 Codex", handoff:"正在补入历史记录", waiting:"等待模型响应",
  thinking:"正在推理",tool:"正在执行工具",retrying:"连接中断，正在重试",
  fallback:"已切换到 HTTP，等待响应",replying:"正在回复",done:"正在保存回复",
};
const duration=(ms:number)=>ms<1000?ms+" ms":(ms/1000).toFixed(1)+" 秒";
function CodexTime(p:{info:CodexStatus}){
  function detail(){
    const v=p.info;
    const route=v.transport==="native"?"原生连接":v.transport==="http"?"HTTP 流式":"回退到 HTTP";
    return [route,v.reused?"复用进程":"新进程",v.forked?"已从原线程分支":"",
      v.readyMs==null?"":"就绪 "+duration(v.readyMs),v.retries?"重试 "+v.retries+" 次":"",
      "总耗时 "+duration(v.elapsedMs)].filter(Boolean).join(" · ");
  }
  return <View tooltip={detail()} style={{flexShrink:1}}>
    <Text style={{...muted(11),numberOfLines:1}}>{p.info.firstMs==null?"用时 "+duration(p.info.elapsedMs):"首字 "+duration(p.info.firstMs)}</Text>
  </View>;
}

function InProgress(p:{c:Client;turn:Turn}){
  const {c}=p;
  const ended=()=>["failed","cancelled","unknown"].includes(p.turn.state);

  function status(){
    if(p.turn.cancel_requested&&!ended())return "正在停止";
    if(p.turn.state==="waiting")return pendingLabel(c.data().inbox,p.turn.turn).state;
    const info=p.turn.codex;
    const active=c.feedback(p.turn.turn)?.active;
    if(p.turn.state==="running"&&active?.length&&info?.phase!=="retrying"){
      const latest=active[active.length-1].data;
      return active.length>1?"正在执行 "+active.length+" 项操作":progressLabel(latest.label,latest.via);
    }
    if(p.turn.state!=="running"||!info)return states[p.turn.state];
    const suffix=info.phase==="retrying"?" · 第 "+info.retries+" 次":"";
    return (stages[info.phase]??states.running)+suffix;
  }
  return <View style={{gap:9}}>
    <If when={p.turn.recovery && !p.turn.recovery.resolved}>
      <Recovery c={c} session={c.sid()} turn={p.turn.turn} harness={p.turn.harness} target={p.turn.recovery?.target||""} access={p.turn.options.access}/>
    </If>
    <If when={p.turn.recovery?.successor}><Text style={muted(12)}>已从此处继续 · 第 {p.turn.recovery?.successor} 轮</Text></If>
    <If when={p.turn.partial}><Text style={{...text(15,400,t().copy),lineHeight:24}}>{p.turn.partial}</Text></If>
    <View style={{...row,gap:8,flexWrap:"wrap"}}>
      <View style={{flex:1,minWidth:168}}>
        <StateLine id={"progress-"+p.turn.turn} icon={ended()?"circle_alert":p.turn.state==="waiting"?"inbox":"activity"}
          tone={p.turn.state==="failed"?"failed":p.turn.state==="cancelled"?"normal":p.turn.state==="running"?"active":"waiting"}
          title={status()} detail={p.turn.state==="unknown"?"未收到最终回执。请先核对文件变更和执行详情，放回输入框不会自动发送。":undefined}/>
        <If when={p.turn.error}><FailureDetail error={p.turn.error||""}/></If>
      </View>
      <If when={p.turn.state==="waiting"}><Button primary label={pendingLabel(c.data().inbox,p.turn.turn).action} action={()=>c.openInbox({turn:p.turn.turn})}/></If>
      <If when={p.turn.state==="blocked"}><Button id="release-queue" label="核对并恢复" action={()=>c.organizer.set("queue")}/></If>
      <If when={p.turn.state==="queued"||p.turn.state==="blocked"}><Button label="取消任务" action={()=>void c.act("cancel",{id:p.turn.turn})}/></If>
      <If when={ended()&&!c.draft()}><Button label="放回输入框" action={()=>void c.reuse(p.turn,true)}/></If>
    </View>
  </View>;
}

function matchText(messages:{body:string}[],q:string){
  const term=q.toLowerCase();
  const content=messages.find(m=>m.body.toLowerCase().includes(term))?.body||"";
  const start=content.toLowerCase().indexOf(term);
  if(start<0)return q;
  return (start>36?"…":"")+content.slice(Math.max(0,start-36),start+q.length+80)+(content.length>start+q.length+80?"…":"");
}
function Conversation(p:Props) {
  const {c}=p;
  const session=c.sid();
  let scroll:ListRef|undefined,frame=0,scrollSerial=0,measure=0;
  let restoring=true,closed=false;
  let lastJump:ReturnType<typeof c.location>=null;
  const hit=computed(()=>c.location()?.session===session?c.location():null);
  const saved=c.scrollOffsets.get(session);
  const follow=signal(!saved);
  const end=()=>scroll?.scrollToEnd({animated:false});
  function scrollTo(turn:number,inset=0){
    const idx=c.stream().findIndex(v=>v.turn===turn);
    if(idx>=0)scroll?.scrollToIndex({index:idx,viewPosition:0,viewOffset:-inset,animated:false});
  }
  cleanup(()=>{closed=true;cancelAnimationFrame(frame);cancelAnimationFrame(measure)});
  effect(()=>{
    const items=c.stream(),jump=hit();
    if(!items.length)return;
    cancelAnimationFrame(frame);
    frame=requestAnimationFrame(()=>{
      if(closed||session!==c.sid())return;
      if(jump&&jump!==lastJump){follow.set(false);scrollTo(jump.turn);lastJump=jump}
      else if(restoring&&saved)scrollTo(saved.turn,saved.inset);
      else if(follow())end();
      restoring=false;
    });
  });
  const move=(delta:number)=>{
    const h=hit();if(!h)return;
    const list=h.matches;
    c.jumpTurn(session,list[(list.indexOf(h.turn)+list.length+delta)%list.length],list,h.query);
  };
  return <View style={{flex:1,minHeight:0}}>
    <If when={hit()?.query}>{q=>
      <View style={{...row,paddingHorizontal:18,gap:7,height:35}}>
        <Icon name="search" size={14}/><Text style={{...muted(),flex:1,numberOfLines:1}}>{q()}</Text>
        <Text style={muted()}>{(hit()?.matches.indexOf(hit()!.turn)??0)+1} / {hit()?.matches.length} 轮</Text>
        <IconButton id="match-prev" icon="chevron_left" label="上一处" action={()=>move(-1)}/>
        <IconButton id="match-next" icon="chevron_right" label="下一处" action={()=>move(1)}/>
        <IconButton id="match-close" icon="x" label="结束定位" action={()=>c.location.set(null)}/>
      </View>
    }</If>
    <List ref={v=>scroll=v} style={{flex:1}} testID="history" each={c.stream()} keyExtractor={turn=>String(turn.turn)}
      estimatedItemSize={288} initialScrollAtEnd={!saved&&!hit()} maintainVisibleContentPosition={{autoscrollToBottomThreshold:0.08,animated:false}}
      header={()=><View style={{...column,paddingHorizontal:22,gap:10}}>
        <FlowCards c={c} after={0}/>
        <Each of={c.data().inbox.filter(q=>q.session===c.sid()&&!c.stream().some(item=>item.turn===q.turn||item.turn===q.anchor))} key={q=>[q.session,q.turn,q.id].join("/")}>{q=>
          <Request c={c} q={q()} inline/>
        }</Each>
      </View>}
      contentStyle={{paddingHorizontal:c.visiblePanel()||c.chatWidth()<520?16:36,paddingTop:20,paddingBottom:22}}
      onScroll={e=>{
        if(c.sid()!==session||!c.current()||!e.size.height||restoring)return;
        const id=++scrollSerial;
        const atEnd=e.contentSize.height-e.size.height-e.offset.y<48;
        follow.set(atEnd);
        cancelAnimationFrame(measure);
        if(atEnd)c.scrollOffsets.delete(session);
        else {
          const y=e.offset.y;
          measure=requestAnimationFrame(()=>{
            if(closed||scrollSerial!==id)return;
            void scroll?.measureScrollPosition().then(pos=>{
              if(!pos||closed||scrollSerial!==id)return;
              const turn=c.stream()[pos.index]?.turn;
              if(turn)c.scrollOffsets.set(session,{y,turn,inset:pos.offset});
            });
          });
        }
      }}>
      {item=><Each of={[item()]} key={v=>v.turn}>{turn=>
          <View testID={"turn-"+turn().turn} style={{...column,gap:13,paddingBottom:28}}>
            <If when={hit()?.turn===turn().turn&&hit()?.query}><View style={{backgroundColor:t().faint,padding:9,borderRadius:9}}>
              <Text style={text(13,500,t().blue)}>{matchText(turn().messages,hit()?.query||"")}</Text>
            </View></If>
            <View selectable style={{alignSelf:"flex-end",maxWidth:"82%",backgroundColor:t().fill,paddingHorizontal:16,paddingVertical:11,borderRadius:18,gap:4}}>
              <If when={turn().options.images?.length}><SentImages c={c} ids={turn().options.images!}/></If>
              <Text style={{...text(15),lineHeight:23}}>{(turn().options.terminal?turn().prompt.replace(/^请分析以下用户选中的终端材料。[^\n]*\n要求：/,""):(turn().options.submitted||turn().prompt)).split("\n\n[Legato 附件 · ")[0]}</Text>
              <Each of={turn().prompt.split("\n\n[Legato 附件 · ").slice(1)}>{part=>
                <Text style={{...muted(11),marginTop:5,numberOfLines:1}}>↳ {part().split("]")[0]}</Text>
              }</Each>
            </View>
            <Versions c={c} turn={turn()}/>
            <Each of={c.current()?.guidance?.filter(g=>g.turn===turn().turn)||[]} key={g=>g.id}>{g=>
              <View selectable style={{alignSelf:"flex-end",gap:4,maxWidth:"86%"}}>
                <Text style={text(14)}>{g().body}</Text>
                <Text style={muted(11)}>{({queued:"等待引导",sent:"等待原生回执",accepted:"Codex 已接收补充",expired:"任务已经结束，补充未发出",unknown:"接收状态未知，请先核对原生记录",rejected:"原生接口拒绝了这条补充"})[g().state]}</Text>
                <If when={["rejected","expired","unknown"].includes(g().state)}><Button label="放回输入框" action={()=>c.compose(g().body,"codex")}/></If>
              </View>
            }</Each>
            <If when={turn().options.refs?.length||turn().options.images?.length}><View focusVisibleStyle={ring(true)} role="button" onPress={()=>void c.reuse(turn())} style={{alignSelf:"flex-end"}}>
              <Text style={text(12,500,t().blue)}>再次引用这组材料</Text>
            </View></If>
            <If when={turn().round}>{g=><View style={{gap:5}}>
              <RoundView c={c} g={g()}/>
              <If when={g().state==="done"&&(turn().written||turn().assessment||c.changes().some(e=>e.turn===turn().turn))}>
                <ResultSummary c={c} turn={turn()}/>
              </If>
            </View>}</If>
            <If when={!turn().round}>
            <View style={{gap:10}}>
              <View style={{...row,gap:8}}>
                <Icon name={turn().harness} size={20}/><Text style={text(13,600)}>{nameOf(turn().harness)}</Text>
                <If when={turn().handoff?.mode==="verbatim"}><Text style={muted(11)}>原文转交 · {turn().handoff?.items??turn().handoff?.transferred.length} 条</Text></If>
                <If when={turn().handoff?.mode==="compressed"}><Text style={muted(11)}>早期已压缩 · 原文已保留</Text></If>
              </View>
              <If when={turn().steps?.length&&(turn().state==="running"||turn().state==="waiting"||c.expanded()[turn().turn])}>
               <Each of={turn().steps||[]}>{step=>
                <View style={{...row,gap:7}}>
                 <Icon name={step().status==="completed"?"check":step().status==="inProgress"?"activity":"minus"} color={step().status==="inProgress"?t().blue:t().muted} size={13}/>
                 <Text style={{...text(13,step().status==="inProgress"?550:400,step().status==="inProgress"?t().copy:t().muted),flex:1}}>{step().step}</Text>
                </View>
               }</Each>
              </If>
              <Each of={c.current()?.activity.filter((e):e is InteractionActivity=>e.kind==="interaction"&&e.turn===turn().turn)} key={e=>e.id}>{e=>
                <View style={{...row,gap:7}}>
                  <Icon name={e().data.phase==="started"?"activity":["allowed","resolved","window"].includes(e().data.phase)?"check":"circle_help"} size={14}/>
                  <Text style={{...muted(12,500),flex:1,numberOfLines:2,color:["failed","unsupported","unknown","denied"].includes(e().data.phase)?t().orange:e().data.phase==="window"?t().green:t().muted}}>{e().data.label}</Text>
                </View>
              }</Each>
              <Each of={turn().messages.filter(m=>m.role!=="user"&&m.role!=="tool"&&m.role!=="guidance")} key={m=>m.seq}>{m=>
                <If when={m().role==="assistant"} else={<View selectable><Text style={muted(13)}>{m().role==="question"?"提问 · ":"你的回答 · "}{questionText(m().role,m().body)}</Text></View>}>
                  <If when={turn().options.terminal} else={<Body value={m().body} quote={v=>c.selection("reply-"+m().seq,"回答 #"+turn().turn+" · 消息 "+m().seq,v,turn().turn)}/>}>
                    <TerminalMessage value={m().body}/>
                  </If>
                </If>
              }</Each>
              <If when={turn().written||turn().checks||turn().assessment||c.changes().some(e=>e.turn===turn().turn)}>
                <ResultSummary c={c} turn={turn()}/>
              </If>
              <TurnActions c={c} turn={turn()}>
              <View style={{...row,gap:3,flexWrap:"wrap"}}>
              <If when={turn().messages.find(m=>m.role==="assistant")}>{m=><View style={{...row,gap:2}}>
                    <Copy value={m().body}/>
                    <If when={turn().handoff?.items!==undefined}><IconButton id={"receipt-"+turn().turn} icon="layers" size={14} label="核对此轮输入" action={()=>void c.inspectTurn(turn().turn)}/></If>
                    <IconButton id={"branch-"+m().seq} label="从此回答创建分支" icon="git_branch" size={14} action={()=>c.manage("分支",m().seq)}/>
                    <Pin c={c} id={"pin-"+m().seq} source={{kind:"answer",session:c.sid(),id:turn().turn}}/>
                    <Source c={c} label={"回答 #"+m().seq} value={m().body}/>

              </View>}</If>
              <ExecutionToggle c={c} turn={turn()}/>
              <If when={turn().options.access&&turn().options.access!=="read"}><Text style={text(11,500,t().orange)}>{accessName[turn().options.access!]}</Text></If>
              </View>
              </TurnActions>
              <If when={c.expanded()[turn().turn]}>
                <View style={{gap:8,padding:12,borderRadius:11,backgroundColor:t().fill}}>
                  <Text style={{...muted(12),lineHeight:20}}>{[turn().options.profile,turn().options.model||"本机默认模型",turn().options.effort?"强度 · "+levelName(turn().options.effort!):"",turn().elapsed!=null?turn().elapsed+" 秒":"",turn().usage?turn().usage+" tokens":"",turn().options.route?.reason].filter(Boolean).join(" · ")}</Text>
                  <If when={turn().codex}>{info=><CodexTime info={info()}/>}</If>
              <If when={c.cwd()&&turn().state==="done"&&!turn().written&&!turn().checks&&!turn().assessment}>
                  <Button label="设定验收标准" id={"criteria-"+turn().turn} action={()=>c.openResult(turn().turn,"验收")}/>
                </If>
                <ActivityTrail c={c} turn={turn().turn} waiting={turn().state==="waiting"}/>
                </View>
              </If>
              <If when={turn().state!=="done"}><InProgress c={c} turn={turn()}/></If>
            </View>
            </If>
            <Each of={c.data().inbox.filter(q=>q.turn===turn().turn||q.anchor===turn().turn)} key={q=>[q.session,q.turn,q.id].join("/")}>{q=>
              <Request c={c} q={q()} inline/>
            }</Each>
            <Each of={c.data().reviews.filter(r=>r.owner===c.sid()&&r.origin===turn().turn)} key={r=>r.id}>{r=><ReviewCard c={c} r={r()}/>}</Each>
            <FlowCards c={c} after={turn().turn}/>
          </View>
      }</Each>}
    </List>
    <If when={!follow()}><View style={{position:"absolute",bottom:10,alignSelf:"center",backgroundColor:t().raised,borderRadius:16,boxShadow:t().shadow}}>
      <IconButton id="jump-latest" icon="arrow_down" label="回到最新消息" action={()=>{c.location.set(null);follow.set(true);end();}}/>
    </View></If>
  </View>;
}

export function Chat(p:Props) {
  const {c}=p;
  const height=signal(0), form=signal({width:0,height:0});
  const remaining=()=>height()-form().height;
  const extra=()=>calloutHeight(form().width)+calloutGap;
  const guide=computed(()=>!c.sid()&&c.showHarnessCallout()&&form().width>0&&remaining()>=extra()+16);
  const bottom=()=>c.sid()?22:Math.max(0,Math.min(c.consoleOpen()?10:86,remaining()-16));
  // Keep the composer in its original position while there is room below it.
  const top=()=>guide()?Math.min(extra()-bottom(),remaining()-extra()-16):0;
  return <View onLayout={e=>height.set(e.bounds.size.height)} style={{flex:1,minHeight:0,justifyContent:c.sid()?"flex-end":"center"}}>
    <If when={c.sid()}><Each of={[c.sid()]} key={id=>id}>{id=><Conversation c={c}/>}</Each></If>
    <View style={{paddingHorizontal:c.visiblePanel()?16:36,paddingBottom:guide()?0:bottom(),paddingTop:top()}}>
      <View onLayout={e=>form.set(e.bounds.size)} style={{...column,gap:height()<480?16:30}}>
        <If when={!c.sid()&&(!height()||height()>360)}><Image src={dark()?Dark:Light} accessibilityLabel="Legato"
          style={{alignSelf:"center",width:168,height:61,objectFit:"contain"}}/></If>
        <Composer c={c}/>
      </View>
      <If when={guide()}><HarnessCallout width={form().width} open={()=>c.go("hub")} dismiss={c.dismissHarnessCallout}/></If>
    </View>
  </View>;
}

// Keep the full trail as the default. Badges and the parent summary remain
// visible even when the user narrows a large turn to file changes.
function ActivityTrail(p:Props & {turn:number;waiting:boolean}){
 const {c}=p,tab=signal(0);
 const events=computed(()=>c.feedback(p.turn)?.items||[]);
 const problem=(e:Operation)=>["unknown","failed"].includes(e.result);
 const changes=(e:Operation)=>e.kind==="diff";
 const problems=computed(()=>events().filter(problem));
 const edits=computed(()=>events().filter(changes));
 const visible=computed(()=>tab()===1?edits():tab()===2?problems():events());
 const showTabs=()=>events().length>=4||tab()!==0;
 return <View style={{gap:4}}>
   <If when={showTabs()}>
    <Segments compact tabs id={"activity-filter-"+p.turn} label="执行轨迹" selected={tab()} change={tab.set}
     options={["全部 "+events().length,"修改 "+edits().length,"待核对 "+problems().length]}/>
    <If when={!visible().length}><Text style={muted(12)}>{tab()===1?"本轮没有记录到文件修改":"没有需核对的操作"}</Text></If>
   </If>
   <Each of={activityGroups(visible())} key={g=>g.key}>{group=>{
    const open=signal(false);
    return <View style={{gap:3,borderLeftWidth:1,borderColor:t().border,marginLeft:5,paddingLeft:5}}>
     <If when={group().items.length>1}>
      <View focusVisibleStyle={ring(true)} role="button" onPress={()=>open.update(v=>!v)} accessibilityState={{expanded:open()}}
        style={{...row,gap:6,padding:5,borderRadius:7,...motion(95)}} hoverStyle={{backgroundColor:t().hover}}>
       <Icon name={open()?"chevron_down":"chevron_right"} size={12}/>
       <Text style={muted(12,500)}>{group().label} · {group().items.length} 项</Text>
      </View>
     </If>
     <Each of={open()||group().items.length===1?group().items:[]} key={e=>e.id}>{e=>
      <View focusVisibleStyle={ring(true)} role="button" testID={"operation-"+e().id} onPress={()=>c.show(e().kind==="diff"?"diff":"log",e().id)}
        style={{...row,...motion(90),gap:7,borderRadius:7,padding:5}} hoverStyle={{backgroundColor:t().hover}}>
       <StatusIcon op={e()}/>
       <Text style={{...text(12,500,t().copy),numberOfLines:1,flex:1}}>{operationTitle(e())}</Text>
       <If when={e().data.via&&c.chatWidth()>460}><Text style={{...muted(11),numberOfLines:1,maxWidth:126}}>{e().data.via}</Text></If>
       <If when={e().kind==="diff"}><Pin c={c} source={{kind:"diff",session:c.sid(),id:e().id}}/><Source c={c} label={"Diff · "+e().data.label} value={e().data.body}/></If>
       <Text style={text(11,480,problem(e())?t().orange:t().muted)}>{e().kind==="diff"?"查看 Diff":e().result==="active"&&p.waiting?"等待审批":resultLabel[e().result]}</Text>
       <Icon name="chevron_right" size={12}/>
      </View>
     }</Each>
    </View>;
   }}</Each>
 </View>;
}
