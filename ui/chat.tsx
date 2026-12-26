import { radii, actionLayout, design, markdownOptions, markdownStyles } from "./design";
import { Badge, Button as ActionButton, InputGroup, InputGroupAddon, Kbd } from "nsh-longbridge";

import {ExecutionToggle,FailureDetail,OperationLine,burstOpened,closeBurst,rememberBurst,revealOperation,StatusIcon} from "./executionView";
import {Segments} from "./controls";
import {RunBoard,type BoardPosition} from "./runBoard";
import {RenderLab} from "./boardRenderer/Host";
import {type Operation, burstIcon, burstSummary, operationTitle,progressLabel,placedCuts,replyBlocks,replyPieces,replySource} from "./execution";
import {MetricPill, StateLine, WhisperTip} from "./surfaces";
import { AgentMark } from "./agentMark";
import { LegatoSlur, MiniLevels } from "./agentScore";
import { Request, pendingLabel } from "./interaction";
import { RunResumeAction } from "./runResume";
import { InlineAttentionCard } from "./attentionCard";
import {Goals} from "./goals";
import {Recovery} from "./continuity";
import {receiveFiles} from "./attachments";
import {ResultSummary} from "./results";
import {TurnActions} from "./turnActions";
import {Versions} from "./versions";
import { List, type ListRef, View, Text, Image, Scroll, Canvas, Clipboard, signal, linkedSignal, computed, effect, cleanup } from "nsh";
import {ContextButton} from "./budget";
import {composerPicker} from "./recipients";
import {handoffSentence,modelLine,terminalReply} from "./workbench";
import {letter,accessName} from "./client";
import {ReviewCard} from "./review";

import { Attachments,Pin,References,SentImages } from "./references";
import { SeatChips } from "./seats";
import { FlowCards,Source } from "./workflow";
import { RoundView } from "./team";
import { DiscussionCompactCard } from "./discussionRoom";
import { CompareMatrixCard } from "./compareView";
import { LivingPlanCard, WorkflowCompactProgress } from "./livingPlan";
import {
  ComposerAttachedTray,
  LiveActivityStrip,
  TurnEscalationBar,
  tryAcceptActiveIntentSuggestion,
} from "./flowControls";
import { WorkspaceDock } from "./workspaceDock";
import { HarnessCallout, calloutGap, calloutHeight } from "./harnessCallout";
import { TextView } from "nsh/base";
import { splitStreamingMarkdown } from "./streamingMarkdown";
import { type Client, type InteractionActivity, type Turn, type CodexStatus, nameOf, states, folderName } from "./client";
import { tr } from "./i18n/index.ts";
import {
  v2AgentSupportsToolPermissions,
  v2CachedMemoryItems,
  v2DiscussionForRun,
  v2RunHandoffContinue,
  v2RunsForThread,
  v2RunUuidForTurn,
  v2ThreadUuidForSession,
  v2TurnNumForRun,
} from "./v2Bridge";
import {
  detectRepeatedCorrection,
  inferMemoryKind,
  MemoryCaptureSheet,
  MemorySuggestionBar,
  MemoryUsageChip,
  parseQuickMemoryInput,
} from "./memoryCapture";
import { QuietButton } from "./formControls";
import { shortcutKbd } from "./shortcuts";
import { Button, Hint, Icon, IconButton, motion, singleAction, column, row, center, theme as t, dark, muted, text, tabular } from "./common";
import Light from "../docs/design/reference/Legato-Light.svg";
import Dark from "../docs/design/reference/Legato-Dark.svg";

type Props={c:Client};

import {suggestions} from "./suggestions";
import {ComposerField, type ComposerApi} from "./composerInput";
import type {ComposerWord} from "./composerText";

type ModeItem={id:string;label:string;color:string;tipTitle:string;tipSub:string;exitId:string;exitLabel:string;exit:()=>void};

function alphaHex(hex:string,a:number){
  return hex.slice(0,7)+Math.round(Math.max(0,Math.min(1,a))*255).toString(16).padStart(2,"0");
}

function ScrollEdgeFade(p:{height?:number}){
  const h=p.height??24;
  return <Canvas style={{position:"absolute",bottom:0,left:0,right:0,height:h,pointerEvents:"none"}} draw={(g,{width:w,height:ch})=>{
    if(w<=0||ch<=0)return;
    const base=t().paper.slice(0,7);
    const grad=g.createLinearGradient(0,0,0,ch);
    grad.addColorStop(0,alphaHex(base,0));
    grad.addColorStop(0.55,alphaHex(base,0.72));
    grad.addColorStop(1,alphaHex(base,1));
    g.fillStyle=grad;
    g.fillRect(0,0,w,ch);
  }}/>;
}

function ShapeTransitionDivider(p:{shape:"single"|"discuss"|"compare"|"dag"}){
  const label=()=>
    p.shape==="discuss"
      ? tr("切入多模型讨论 · 携带当前上下文与规则","Shifted to Discussion · carrying current context & rules")
      : p.shape==="compare"
        ? tr("展开并行方案对比 · 独立工作树隔离","Shifted to Parallel Compare · isolated worktrees")
        : p.shape==="dag"
          ? tr("进入多步工作流 · 自动验证与断点续跑","Shifted to Workflow · auto-verify & checkpoints")
          : tr("回到主线对话 · 已同步本轮决议与脉络","Back to Main Thread · ledger & decisions synced");
  return <View testID={"shape-transition-"+p.shape} style={{...row,gap:10,paddingBottom:12,paddingTop:2,alignItems:"center"}}>
    <View style={{flex:1,height:1,backgroundColor:t().line,opacity:0.7}}/>
    <Text style={muted(11,480)}>{label()}</Text>
    <View style={{flex:1,height:1,backgroundColor:t().line,opacity:0.7}}/>
  </View>;
}

function ComposerModeRibbon(p:{c:Client;focus:()=>void}){
  const {c,focus}=p;
  const modes=computed<ModeItem[]>(()=>{
    const list:ModeItem[]=[];
    if(c.choice().plan){
      list.push({id:"plan",label:tr("计划 · 只读","Plan · Read-only"),color:t().primary,tipTitle:tr("计划模式（只读）","Plan Mode (Read-only)"),tipSub:tr("仅读取并分析项目，不修改文件；确认方案后再动手。","Reads and analyzes without modifying files."),exitId:"exit-plan",exitLabel:tr("退出计划模式","Exit Plan Mode"),exit:c.togglePlan});
    }else if(c.planning()){
      const title=c.wf.intent()>0?tr("调整 · ","Refine · ")+(c.wf.current()?.title||tr("工作流","Workflow")):tr("工作流拟图","Draft Workflow");
      list.push({id:"wf",label:title,color:t().success,tipTitle:tr("工作流拟图","Draft Workflow"),tipSub:tr("将输入编排为多节点工作流图，确认后再开始调度。","Structures your prompt into a multi-step DAG before running."),exitId:"exit-wf-plan",exitLabel:tr("作为普通消息发送","Send as Regular Message"),exit:()=>c.wf.intent.set(-2)});
    }else if(c.policy()){
      list.push({id:"mission",label:tr("做到验收通过","Until Verified"),color:t().warning,tipTitle:tr("做到验收通过","Until Verified"),tipSub:tr("按设定条件自动执行修改与检查，验收通过后交付。","Iterates automatically until verification checks pass."),exitId:"exit-mission",exitLabel:tr("移除本次运行设置","Clear Run Policy"),exit:c.clearPolicy});
    }
    if(c.staging()){
      list.push({id:"queue",label:tr("安排队列","Queue Mode"),color:t().queue,tipTitle:tr("安排多条消息","Message Queue"),tipSub:tr("回车加入待发队列而非立即发送，确认后按序执行。","Enter appends to queue instead of sending immediately."),exitId:"exit-stage",exitLabel:tr("退出消息安排","Exit Queue Mode"),exit:()=>c.staging.set(false)});
    }
    return list;
  });
  function exitAll(){
    for(const m of modes())m.exit();
    focus();
  }
  return <If when={modes().length}>
    <View testID="composer-mode-ribbon" style={{width:"100%"}}>
      <Canvas style={{position:"absolute",top:-1,left:0,right:0,height:12,pointerEvents:"none"}} draw={(g,{width:w})=>{
        const list=modes();
        if(w<=0||!list.length)return;
        const c1=list[0]!.color.slice(0,7);
        const c2=(list[1]?.color||c1).slice(0,7);
        // Centered 40% soft silk bloom (matches HTML .silk-bloom width:40% height:9px)
        const bx=w*0.30,bw=w*0.40,bloomH=9;
        for(let y=0;y<bloomH;y++){
          const fade=1-y/bloomH;
          const peak=fade*fade*(dark()?0.18:0.13);
          const bg=g.createLinearGradient(bx,0,bx+bw,0);
          bg.addColorStop(0,alphaHex(c1,0));
          if(list.length>1){
            bg.addColorStop(0.28,alphaHex(c1,peak));
            bg.addColorStop(0.45,alphaHex(c1,peak*0.95));
            bg.addColorStop(0.55,alphaHex(c2,peak*0.95));
            bg.addColorStop(0.72,alphaHex(c2,peak));
          }else{
            bg.addColorStop(0.28,alphaHex(c1,peak*0.72));
            bg.addColorStop(0.5,alphaHex(c1,peak));
            bg.addColorStop(0.72,alphaHex(c1,peak*0.72));
          }
          bg.addColorStop(1,alphaHex(c2,0));
          g.fillStyle=bg;
          g.fillRect(bx,1.5+y,bw,1.15);
        }
        // Centered 46% top silk filament (matches HTML .silk-line width:46% height:1.5px)
        const lx=w*0.27,lw=w*0.46;
        const line=g.createLinearGradient(lx,0,lx+lw,0);
        line.addColorStop(0,alphaHex(c1,0));
        if(list.length>1){
          line.addColorStop(0.24,alphaHex(c1,0.7));
          line.addColorStop(0.38,alphaHex(c1,0.88));
          line.addColorStop(0.62,alphaHex(c2,0.88));
          line.addColorStop(0.76,alphaHex(c2,0.7));
        }else{
          line.addColorStop(0.24,alphaHex(c1,0.56));
          line.addColorStop(0.5,alphaHex(c1,0.88));
          line.addColorStop(0.76,alphaHex(c1,0.56));
        }
        line.addColorStop(1,alphaHex(c2,0));
        g.fillStyle=line;
        g.fillRect(lx,0,lw,1.5);
      }}/>
      <View style={{...row,justifyContent:"space-between",paddingHorizontal:16,paddingTop:9,paddingBottom:0,gap:6}}>
        <View style={{...row,gap:7,flexShrink:1,minWidth:0}}>
          <Each of={modes()} key={m=>m.id}>{(m,i)=>
            <View style={{...row,gap:7,flexShrink:1}}>
              <If when={i()>0}><Text style={muted(11)}>/</Text></If>
              <WhisperTip title={m().tipTitle} detail={m().tipSub} align="start" offset={15}>
                <View style={{...row,gap:5.5,paddingVertical:1,flexShrink:1}}>
                  <View style={{width:5,height:5,borderRadius:radii.round,backgroundColor:m().color,boxShadow:`0 0 5px ${m().color}66`}}/>
                  <Text style={{...muted(11.5,460),lineHeight:15,numberOfLines:1}}>{m().label}</Text>
                </View>
              </WhisperTip>
            </View>
          }</Each>
        </View>
        <WhisperTip title={modes().length>1?tr("恢复普通对话","Return to normal chat"):modes()[0]!.exitLabel} align="end" offset={14}>
          <ActionButton variant="ghost" size="sm" iconOnly testID={modes()[0]!.exitId}
            accessibilityLabel={modes()[0]!.exitLabel}
            onPress={exitAll}
            style={[actionLayout.square, {...center,minHeight:0,width:18,height:18,borderRadius:radii.small}]}
            hoverStyle={{backgroundColor:t().hover}}>
            <Icon name="x" size={11.5} color={t().muted}/>
          </ActionButton>
        </WhisperTip>
      </View>
    </View>
  </If>;
}


function ComposerStatus(p:{c:Client;focus:()=>void}){
  const {c,focus}=p;
  const noToolPermissions=computed(()=>!c.multi()&&c.access()==="ask"&&c.target()!=="auto"&&!v2AgentSupportsToolPermissions(c.target()));
  const parts=computed(()=>{
    const items:string[]=[];
    if(c.importing())items.push(tr("读取本机附件","Reading attachment"));
    else if(c.imageWarning())items.push(c.imageWarning());
    if(noToolPermissions())items.push(tr(`${nameOf(c.target())} 内置工具不支持单步审批，询问模式下工具将直接执行（只读模式会限制为只读工具）`, `${nameOf(c.target())} built-in tools do not support per-step approval; tools run directly in Ask mode (Read-only restricts tools)`));
    if(c.multi()&&c.mode()==="talk")items.push(c.nextSpeaker()?tr("下一位 ","Next ")+letter(c.nextSpeaker()!.slot)+" · "+nameOf(c.nextSpeaker()!.prefs.harness):nameOf(c.team()[0]?.harness)+tr(" 主持"," moderates"));
    if(c.lineDraft())items.push(tr("行级请求 · 已保留原草稿","Line request · draft preserved"));
    if(c.sid()&&c.budgetTargets().some(a=>!["codex","claude","auto"].includes(a.harness)))items.push(tr("不能回读历史，可手动引用","Cannot read back native history; cite manually"));
    if(c.transfer())items.push(handoffSentence(c.willCompact()?"pending-compressed":"pending-verbatim",c.transfer())+(c.target()==="claude"?tr(" · 按来源标注"," · attributed"):""));
    const lastTurnAgent=c.stream().at(-1)?.harness;
    if(c.sid()&&!c.multi()&&!c.draft().trim()&&lastTurnAgent&&c.target()!=="auto"&&c.target()!==lastTurnAgent&&!c.transfer()){
      items.push(tr(`已预加载上下文 · 下一轮将无损交接给 ${nameOf(c.target())}`,`Context preloaded · next turn hands off seamlessly to ${nameOf(c.target())}`));
    }
    if(c.target()==="auto"&&c.draft().trim()){
      const route=c.route();
      items.push(route?nameOf(route.id)+(route.by?" · "+nameOf(route.by)+tr(" 推荐"," suggested"):"")+" · "+route.reason:tr("正在匹配本机规则","Matching routing rules"));
    }
    if(c.missing())items.push((c.multi()?"":nameOf(c.target())+" · ")+c.missing());
    if(c.excluded().length)items.push(tr(`本轮已排除 ${c.excluded().length} 项`,`${c.excluded().length} item(s) excluded this turn`));
    if(c.desk().projects.length>1)items.push(tr("执行于 ","Running in ")+folderName(c.desk().projects[0]||"")+tr(" · 参考 "," · Ref ")+c.desk().projects.slice(1).map(folderName).join("、"));
    if(c.intentChoice())items.push(tr("要一起讨论，还是各自做一版？","Discuss together or compare independently?"));
    return items;
  });
  const tone=computed(()=>c.intentChoice()?"accent":c.missing()||c.imageWarning()||noToolPermissions()?"warning":"neutral");
  const iconName=()=>c.missing()||c.imageWarning()||noToolPermissions()?"circle_alert":c.planning()?"workflow":c.target()==="auto"?"git_branch":"layers";
  const barStyle=()=>({
    ...row,gap:8,minWidth:0,minHeight:36,flexWrap:"wrap" as const,
    paddingHorizontal:12,paddingVertical:6,borderRadius:design.radius.sheet,borderWidth:1,
    backgroundColor:tone()==="warning"?t().warning+"12":tone()==="accent"?t().faint:t().fill,
    borderColor:tone()==="warning"?t().warning+"38":tone()==="accent"?t().primary+"33":t().line
  });
  const toneColor=()=>tone()==="warning"?t().warning:tone()==="accent"?t().primary:t().muted;
  return <If when={parts().length}>
      <View style={barStyle()}>
        <Icon name={iconName()} size={14} color={toneColor()}/>
        <Text style={{...text(12.5,tone()==="warning"?500:460,tone()==="warning"?t().ink:t().copy),flex:1,minWidth:72,numberOfLines:1}} tooltip={parts().join("\n")}>{parts().join(" · ")}</Text>
        <View style={{...row,gap:6,flexWrap:"wrap"}}>
          <If when={c.lineDraft()}><QuietButton compact accent label={tr("返回草稿","Back to Draft")} action={c.restoreLine}/></If>
          <If when={c.multi()&&c.mode()==="talk"&&c.index()>0&&!c.inDiscussion()}><QuietButton compact accent label={tr("由 ","Host: ")+letter(c.index())+tr(" 主持","")} action={c.host}/></If>
          <If when={c.target()==="auto"&&!!c.route()?.classifier}><QuietButton compact accent id="smart-route" disabled={c.classifying()} label={c.classifying()?tr("分类中","Classifying"):tr("请分类","Classify")} action={()=>void c.classify()}/></If>
          <If when={c.target()==="auto"&&!!c.route()}><QuietButton compact label={tr("固定本次选择","Pin Choice")} action={()=>c.select(c.route()!.id)}/></If>
          <If when={c.missing()}><QuietButton compact label={tr("重新检测","Re-probe")} action={()=>void c.refresh(true)}/></If>
          <If when={c.missing()}><QuietButton compact accent label={tr("执行者设置","Agent Settings")} action={()=>c.openSettings("执行者")}/></If>
          <If when={c.desk().projects.length>1}><QuietButton compact accent id="composer-projects" label={tr("项目","Projects")} action={()=>c.manage()}/></If>
          <If when={c.excluded().length}><QuietButton compact accent label={tr("查看排除","Excluded")} action={c.inspector}/></If>
          <If when={c.intentChoice()}>
            <QuietButton compact accent id="intent-talk" label={tr("讨论","Discuss")} action={()=>c.send(false,false,false,"talk")}/>
            <QuietButton compact primary id="intent-compare" label={tr("各自做一版","Compare")} action={()=>c.send(false,false,false,"compare")}/>
          </If>
        </View>
      </View>
  </If>;
}

function Composer(p:Props&{stageActive?:()=>boolean;multiPicking?:()=>boolean}) {
  const {c}=p;
  let input:ComposerApi|undefined;
  const token=signal<ComposerWord|null>(null);
  const focused=signal(false);
  const focus=()=>input?.focus();
  // The run sheet owns the next click. Do not re-focus the composer behind it.
  effect(()=>{if(c.missionOpen())input?.blur()});
  const Picker=composerPicker(c,focus,p.stageActive);
  const suggest=suggestions(c,()=>input,focused,token);
  const keys={onEnter:()=>suggest.submit(c.draft(),()=>{if(!stopping())runSubmit()}),onSteer:()=>void c.steerNow(),onTab:()=>!token()&&tryAcceptActiveIntentSuggestion(),onArrow:suggest.move,onEscape:()=>suggest.dismiss()||c.softPauseRun()};
  const Choices=suggest.Choices;
  effect(()=>{
    const id=c.target(),content=c.draft();
    if(id==="auto"&&content.trim()){
      const timer=setTimeout(()=>void c.previewRoute(),240);
      return ()=>clearTimeout(timer);
    }
  });
  effect(()=>{c.target();c.cwd();c.sid();c.team();queueMicrotask(()=>void c.choicesForProject());});
  const quickMemory=computed(()=>parseQuickMemoryInput(c.draft()));
  const correctionPrompt=signal<string|null>(null);
  const dismissedCorrections=signal<string[]>([]);
  const workspacePromptHistory=new Map<string,string[]>();
  const canSend=()=>!c.policyConflict()&&!c.missionOpen()&&!suggest.composing()&&!c.importing()&&!c.importIssues().length&&!c.imageWarning()&&!c.classifying()&&c.ready()&&!!c.draft().trim()&&!c.pending()&&!c.missing()&&!c.data().draining;
  const running=computed(()=>c.jobs().find(j=>c.owner(j.turn)===c.goalId()&&!j.anchor&&(j.state==="running"||j.state==="waiting")));
  const stopping=()=>!!running()&&!c.draft().trim();
  const runSubmit=()=>{
    const raw=c.draft();
    const captured=parseQuickMemoryInput(raw);
    if(captured){
      c.openMemoryCapture({
        text:captured,
        defaultScope:c.cwd()?"workspace":"personal",
        defaultKind:inferMemoryKind(captured),
        source:"manual",
        restoreDraftOnCancel:raw
      });
      c.draft.set("");
      return;
    }
    const job=running();
    if(stopping()&&job){if(!c.pending())void c.act("cancel",{id:job.turn})}
    else if(canSend()){
      const wsKey=c.cwd()||"__personal__";
      const wsPrev=workspacePromptHistory.get(wsKey)||[];
      const turnPrev=(c.current()?.turns||[]).map(turn=>turn.options.submitted||turn.prompt);
      const prevPrompts=[...wsPrev,...turnPrev];
      const repeated=detectRepeatedCorrection(prevPrompts,raw);
      if(repeated&&!dismissedCorrections().includes(repeated)){
        correctionPrompt.set(repeated);
      }
      workspacePromptHistory.set(wsKey,[...wsPrev.slice(-30),raw]);
      c.send();
    }
  };
  const submit=singleAction(runSubmit);
  effect(()=>{
    c.sid();
    const f=requestAnimationFrame(focus);
    return ()=>cancelAnimationFrame(f);
  });
  return <View style={{...column,maxWidth:c.visiblePanel()||c.chatWidth()<540?undefined:design.reading,gap:8}}>
    <Choices/>
    <If when={c.memoryToast()}>
      <View testID="memory-saved-toast" style={{...row,gap:8,paddingHorizontal:12,paddingVertical:7,borderRadius:radii.field,borderWidth:1,borderColor:t().line,backgroundColor:t().fill,alignItems:"center"}}>
        <Icon name="check" size={14} color={t().success}/>
        <Text style={{...text(12,500,t().ink),flex:1}}>{c.memoryToast()}</Text>
        <ActionButton variant="ghost" size="xs" onPress={()=>c.openMemoryItem()}>{tr("查看","View")}</ActionButton>
      </View>
    </If>
    <If when={c.memoryCapture()?null:correctionPrompt()}>
      {prompt=>
        <View testID="correction-sediment-bar" style={{...row,gap:8,paddingHorizontal:12,paddingVertical:8,borderRadius:radii.field,borderWidth:1,borderColor:t().line,backgroundColor:t().fill,alignItems:"center",flexWrap:"wrap"}}>
          <Icon name="book_open" size={14} color={t().primary}/>
          <Text style={{...text(12,500,t().ink),flex:1,minWidth:140,numberOfLines:1}}>
            {tr(`要把「${prompt().slice(0,36)}」记成规则吗？`,`Save "${prompt().slice(0,36)}" as a rule?`)}
          </Text>
          <ActionButton variant="outline" size="xs" testID="correction-save-rule" onPress={()=>{
            const textVal=prompt();
            correctionPrompt.set(null);
            c.openMemoryCapture({text:textVal,defaultScope:c.cwd()?"workspace":"personal",defaultKind:"rule",source:"correction"});
          }}>{tr("记成规则","Save as rule")}</ActionButton>
          <ActionButton variant="ghost" size="xs" testID="correction-dismiss" onPress={()=>{
            const textVal=prompt();
            dismissedCorrections.update(list=>[...list,textVal]);
            correctionPrompt.set(null);
          }}>{tr("不用","No thanks")}</ActionButton>
        </View>
      }
    </If>
    <If when={quickMemory()&&!c.memoryCapture()}>
      <View testID="quick-memory-hint" style={{...row,gap:6,paddingHorizontal:12,paddingVertical:4,alignItems:"center"}}>
        <Icon name="book_open" size={12} color={t().primary}/>
        <Text style={muted(12)}>
          {tr("回车将保存为规则或记忆，不会发送给执行者","Press Enter to save as a rule or memory instead of sending")}
        </Text>
      </View>
    </If>
    <MemoryCaptureSheet c={c} onDone={focus}/>
    <If when={!c.sid()}><LivingPlanCard c={c}/></If>
    <ComposerStatus c={c} focus={focus}/>
    <View testID="composer-box" ref={c.composerBox} onFileDragEnter={()=>c.into.set(true)} onFileDragLeave={()=>c.into.set(false)}
      onFileDrop={e=>{c.into.set(false);receiveFiles(c,e.files.flatMap(p=>p.file?[p.file]:[]),e.uris,e.files.some(f=>!f.file))}}
      style={{
        width:"100%",
        borderRadius:design.radius.composer+3,
        backgroundColor:t().dock,
        borderWidth:1,
        borderColor:t().line,
        padding:3
      }}>
      <View style={{
        width:"100%",
        borderRadius:design.radius.composer,
        backgroundColor:t().raised,
        borderWidth:1,
        borderColor:c.into()?t().primary:focused()?t().ring+"88":t().border,
        boxShadow:c.into()||focused()?t().focusShadow:t().shadow,
        overflow:"hidden",
        ...motion(120,"borderColor")
      }}>
        <ComposerAttachedTray c={c}/>
        <InputGroup style={{
          width:"100%",borderRadius:0,
          backgroundColor:"transparent",
          borderWidth:0,
          boxShadow:"none"
        }}>
          <If when={c.choice().plan||c.planning()||!!c.policy()||c.staging()||c.materials().length||c.importIssues().length||c.called().length}>
            <InputGroupAddon align="blockStart" style={{height:"auto",minHeight:0,flexDirection:"column",alignItems:"stretch",paddingStart:0,paddingEnd:0,paddingLeft:0,paddingRight:0,paddingTop:0,paddingBottom:0}}>
              <ComposerModeRibbon c={c} focus={focus}/>
              <If when={c.materials().length||c.importIssues().length||c.called().length}>
                <View style={{paddingHorizontal:10,paddingTop:8,paddingBottom:2}}>
                  <If when={c.called().length}><SeatChips c={c}/></If>
                  <If when={c.materials().length}><Attachments c={c} focus={focus}/></If>
                  <If when={c.importIssues().length}>
                    <Scroll style={{maxHeight:96}}>
                      <Each of={c.importIssues()} key={v=>v.id}>{v=>
                        <View style={{...row,gap:6,minHeight:36,paddingLeft:8}}>
                          <Icon name="circle_alert" color={t().warning}/>
                          <Text style={{...text(12,480,t().warning),flex:1,numberOfLines:2}}>{v().name} · {v().message}</Text>
                          <If when={v().retry}><Button disabled={c.importing()} id={"retry-import-"+v().id} label={tr("重试","Retry")} action={()=>v().retry?.()}/></If>
                          <IconButton icon="x" label={tr("跳过此附件","Dismiss attachment")} action={()=>{const id=v().id;c.importIssues.update(a=>a.filter(x=>x.id!==id));focus()}}/>
                        </View>
                      }</Each>
                    </Scroll>
                  </If>
                </View>
              </If>
            </InputGroupAddon>
          </If>
          <ComposerField c={c} token={token} keys={keys} onReady={v=>{input=v}}
            onFocus={()=>focused.set(true)} onBlur={()=>focused.set(false)}
            onComposition={v=>suggest.composing.set(v)}/>
          <InputGroupAddon align="blockEnd" style={{height:"auto",minHeight:42,alignItems:"center",paddingStart:10,paddingEnd:10,paddingLeft:10,paddingRight:10,paddingTop:4,paddingBottom:8,gap:c.chatWidth()<510?2:4,flexWrap:"wrap",justifyContent:"flex-end"}}>
            <References c={c} focus={focus} onTrigger={sigil=>input?.insertTrigger(sigil)} strategies={!stopping()&&!c.lineDraft()&&!c.inDiscussion()}/>
            <Picker/>
            <If when={!!p.stageActive?.()&&!!p.multiPicking?.()&&!c.multi()}>
              <Text testID="stage-multi-hint" style={{...text(11.5,480,t().primary),paddingLeft:4}}>
                {tr("再点选 1 位执行者开启协作","Pick 1 more agent above to collaborate")}
              </Text>
            </If>
            <View style={{flex:1}}/>
            <If when={c.sid()||c.draft()||c.materials().length||c.planning()}><ContextButton c={c}/></If>
            <ActionButton iconOnly size="sm" variant={stopping()||canSend()?"default":"secondary"}
              testID={stopping()?"stop":"send"} accessibilityLabel={stopping()?tr("停止任务","Stop Run"):c.staging()?tr("加入队列","Queue Message"):tr("发送","Send")}
              tooltip={c.importIssues().length&&!stopping()?tr("请重试或移除未导入的附件","Retry or remove failed attachments"):stopping()?tr("停止任务","Stop Run"):c.staging()?tr("加入队列，确认后执行","Queue until confirmed"):tr("回车发送，Shift + 回车换行","Enter to send, Shift + Enter for newline")}
              disabled={stopping()?c.pending():!canSend()} onPress={submit.onPress}
              style={{width:29,height:29,borderRadius:radii.round,marginLeft:c.chatWidth()<520?1:3}}>
              <If when={stopping()} else={<Icon name={c.staging()?"plus":"arrow_up"} size={16} color={canSend()?t().contrast:t().muted}/>}>
                <View style={{width:10,height:10,backgroundColor:t().contrast,borderRadius:radii.mark}}/>
              </If>
            </ActionButton>
          </InputGroupAddon>
        </InputGroup>
      </View>
      <WorkspaceDock c={c} focus={focus}/>
    </View>
  </View>;
}

function promptBody(turn:Turn){
  const raw=turn.options.terminal?turn.prompt.replace(/^请分析以下用户选中的终端材料。[^\n]*\n要求：/,""):(turn.options.submitted||turn.prompt);
  return raw.split("\n\n[Legato 附件 · ")[0];
}
function richPrompt(value:string){
  return /(^|\n)\s{0,3}(#{1,6}\s|[-*+]\s|\d+\.\s|>\s|```)|\*\*[^*\n]+\*\*|~~[^~\n]+~~|`[^`\n]+`|(?<!\*)\*(?!\*)[^*\n]+\*(?!\*)/.test(value);
}
function UserBody(p:{turn:Turn}){
  const value=promptBody(p.turn);
  if(p.turn.options.terminal||!richPrompt(value))return <Text style={{...text(14.5,420,t().ink),lineHeight:22.5}}>{value}</Text>;
  return <TextView markdown={value} selectable options={markdownOptions()} styles={markdownStyles()}/>;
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
  return <IconButton confirmed={done()} color={done()?t().success:undefined} icon={done()?"check":"copy"} label={done()?tr("已复制","Copied"):tr("复制回复","Copy reply")} size={14} action={()=>void copy()}/>;
}

function TerminalMessage(p:{value:string}){
  const item=computed(()=>terminalReply(p.value));
  return <If when={item()} else={<Body value={p.value}/>}>{v=>
    <View selectable style={{gap:8}}>
      <Text style={{...text(15,400,t().copy),lineHeight:23}}>{v().reason||(v().command?"建议在终端运行以下命令":"没有建议执行的命令")}</Text>
      <If when={v().command}>
        <View style={{backgroundColor:t().fill,borderRadius:radii.sheet,padding:12}}>
          <Text style={{...text(13,450),fontFamily:"Menlo",lineHeight:20}}>{v().command}</Text>
        </View>
      </If>
    </View>
  }</If>
}
function Body(p:{value:string;quote?:(text:string)=>void;streaming?:boolean}) {
  const split=computed(()=>p.streaming&&p.value.length>500?splitStreamingMarkdown(p.value):null);
  const onSel=(e:{text?:string;dragging?:boolean})=>{if(e.text&&!e.dragging)p.quote?.(e.text)};
  return <If
    when={split()&&split()!.settled.length>0}
    else={
      <TextView markdown={p.value} selectable onSelectionChange={onSel} links="report" options={markdownOptions(!!p.streaming)}
        codeBlockLanguageLabel codeBlockScrollbar tableScrollbar
        styles={markdownStyles()}/>
    }
  >
    <View style={{gap:10}}>
      <Each of={split()!.settled} key={(_,i)=>i}>
        {block=><TextView markdown={block()} selectable onSelectionChange={onSel} links="report" options={markdownOptions(false)}
          codeBlockLanguageLabel codeBlockScrollbar tableScrollbar
          styles={markdownStyles()}/>}
      </Each>
      <If when={split()!.tail}>
        <TextView markdown={split()!.tail} selectable onSelectionChange={onSel} links="report" options={markdownOptions(true)}
          codeBlockLanguageLabel codeBlockScrollbar tableScrollbar
          styles={markdownStyles()}/>
      </If>
    </View>
  </If>;
}
function OperationEntry(p:{c:Client;turn:Turn;op:Operation}){
  return <View style={{...row,gap:2,alignItems:"center",maxWidth:"100%"}}>
    <OperationLine op={p.op} waiting={p.turn.state==="waiting"} testID={"operation-"+p.op.id} onPress={()=>p.c.show(p.op.kind==="diff"?"diff":"log",p.op.id)}/>
    <If when={p.op.kind==="diff"}>
      <Pin c={p.c} source={{kind:"diff",session:p.c.sid(),id:p.op.id}}/>
      <Source c={p.c} label={"Diff · "+p.op.data.label} value={p.op.data.body}/>
    </If>
  </View>;
}
function OperationBurst(p:{c:Client;turn:Turn;ops:Operation[]}){
  const id=p.ops[0].id,open=signal(false);
  for(const op of p.ops)rememberBurst(op.id,id);
  const live=()=>p.ops.some(op=>op.result==="active");
  const shown=()=>open()||live()||trouble()||burstOpened(id);
  const trouble=()=>p.ops.some(op=>op.result==="failed"||op.result==="unknown");
  const summary=()=>burstSummary(p.ops.map(op=>({label:op.data.label,via:op.data.via})));
  function toggle(){if(shown()&&!live()){open.set(false);closeBurst(id);return}open.set(true)}
  return <View style={{gap:4,maxWidth:"100%"}}>
    <ActionButton variant="ghost" size="sm" testID={"operation-group-"+id} accessibilityLabel={summary()} expandable expanded={shown()}
      tooltip={<Hint label={shown()?tr("收起这组操作","Collapse operations"):tr("展开这组操作","Expand operations")}/>} onPress={toggle}
      style={[actionLayout.row,{...row,gap:7,paddingHorizontal:2,paddingVertical:2,maxWidth:"100%"}]}>
      <Icon name={trouble()?"circle_alert":burstIcon(p.ops.map(op=>({label:op.data.label,via:op.data.via,kind:op.kind})))} size={14} color={trouble()?t().warning:t().muted}/>
      <Text style={{...muted(13,500),flexShrink:1,numberOfLines:1}}>{summary()}</Text>
      <Icon name={shown()?"chevron_down":"chevron_right"} size={12}/>
    </ActionButton>
    <If when={shown()}>
      <View style={{gap:2,marginLeft:7,paddingLeft:8,borderLeftWidth:1,borderColor:t().border}}>
        <Each of={p.ops} key={op=>op.id}>{op=><OperationEntry c={p.c} turn={p.turn} op={op()}/>}</Each>
      </View>
    </If>
  </View>;
}
type ReplyRow={key:string;text?:string;ops?:Operation[]};
function ReplyStream(p:{c:Client;turn:Turn;body:string;tools?:boolean;live?:boolean;quote?:(text:string)=>void;dedupeDoneDiff?:boolean}){
  const blocks=computed(():ReplyRow[]=>{
    const rawOps=p.tools===false?[]:p.c.feedback(p.turn.turn)?.items||[];
    const ops=p.dedupeDoneDiff&&p.turn.state==="done"&&rawOps.every(o=>o.kind==="diff")
      ?[]
      :rawOps;
    const source=replySource(p.turn,p.body);
    const byId=new Map(ops.map(op=>[op.id,op]));
    const cuts=placedCuts(source.cuts,p.c.current()?.activity||[],ops);
    const pieces=replyPieces(source.text,cuts,ops.map(op=>op.id)).flatMap(piece=>{
      if(!piece.id)return [piece];
      return byId.has(piece.id)?[piece]:[];
    });
    return replyBlocks(pieces).flatMap((block):ReplyRow[]=>{
      const rows=block.ids?.map(id=>byId.get(id)).filter((op):op is Operation=>!!op)||[];
      if(rows.length)return [{key:block.key,ops:rows}];
      if(block.text)return [{key:block.key,text:block.text}];
      return [];
    });
  });
  return <View style={{gap:6}}>
    <Each of={blocks()} key={block=>block.key}>{block=>{
      const row=()=>block(),count=()=>row().ops?.length||0;
      return <If when={count()>1} else={count()?<OperationEntry c={p.c} turn={p.turn} op={row().ops![0]}/>:<Body value={row().text||""} quote={p.quote} streaming={!!p.live}/>}>
        <OperationBurst c={p.c} turn={p.turn} ops={row().ops||[]}/>
      </If>;
    }}</Each>
  </View>;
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

function InProgress(p:{c:Client;turn:Turn;hasAttentionCard?:boolean}){
  const {c}=p;
  const ended=()=>["failed","cancelled","unknown"].includes(p.turn.state);

  function status(){
    if(p.turn.cancel_requested&&!ended())return tr("正在停止","Stopping");
    if(p.turn.state==="queued"){
      const wait=p.turn.waitingReason;
      if(wait?.kind==="waiting_concurrency_slot")return tr(`排队中 · 第 ${wait.position} 位`,`Queue position ${wait.position}`);
      if(wait?.kind==="waiting_cooldown")return tr("等待冷却结束","Waiting for cooldown");
      return states.queued;
    }
    if(p.turn.state==="waiting")return pendingLabel(c.data().inbox,p.turn.turn).state;
    const info=p.turn.codex;
    const active=c.feedback(p.turn.turn)?.active;
    if(p.turn.state==="running"&&active?.length&&info?.phase!=="retrying"){
      const latest=active[active.length-1].data;
      return active.length>1?tr(`正在执行 ${active.length} 项操作`,`Running ${active.length} operations`):progressLabel(latest.label,latest.via);
    }
    if(p.turn.state!=="running"||!info)return states[p.turn.state];
    const suffix=info.phase==="retrying"?tr(` · 第 ${info.retries} 次`,` · attempt ${info.retries}`):"";
    return (stages[info.phase]??states.running)+suffix;
  }
  function detail(){
    if(p.turn.state==="unknown")return tr("未收到最终回执。请先核对文件变更和执行详情，放回输入框不会自动发送。","No final receipt received. Inspect diffs and activity before retrying.");
    if(p.turn.state!=="queued"||p.turn.cancel_requested)return;
    const wait=p.turn.waitingReason;
    if(wait?.kind==="waiting_concurrency_slot")return tr(
      `已达到并发上限 ${wait.limit}，有空位时将自动开始。`,
      `Concurrency limit of ${wait.limit} reached. Starts automatically when a slot opens.`,
    );
    if(wait?.kind==="waiting_cooldown"){
      const reset=new Date(wait.reset_at_ms);
      const when=reset.toDateString()===new Date().toDateString()?reset.toLocaleTimeString():reset.toLocaleString();
      const [agent,source,...target]=wait.slot_key.split("::");
      const name=nameOf(agent==="agy"?"antigravity":agent);
      const slot=source==="native_official"?tr(`${name} 官方登录`,`${name} (Official)`)
        :source==="gateway"?`${name} · ${target.join("::")}`:wait.slot_key;
      return tr(`${slot} · ${when} 后自动重试`,`${slot} · Retries automatically after ${when}`);
    }
  }
  return <View style={{gap:9}}>
    <If when={p.turn.recovery && !p.turn.recovery.resolved}>
      <Recovery c={c} session={c.sid()} turn={p.turn.turn} harness={p.turn.harness} target={p.turn.recovery?.target||""} access={p.turn.options.access}/>
    </If>
    <If when={p.turn.recovery?.successor}><Text style={muted(12)}>{tr(`已从此处继续 · 第 ${p.turn.recovery?.successor} 轮`,`Continued here · Turn ${p.turn.recovery?.successor}`)}</Text></If>
    <View style={{...row,gap:10,flexWrap:"wrap",alignItems:"center"}}>
      <View style={{flex:1,minWidth:180,overflow:"hidden"}}>
        <StateLine id={"progress-"+p.turn.turn} icon={ended()?"circle_alert":p.turn.state==="waiting"?"inbox":p.turn.state==="queued"?"clock":"activity"}
          tone={p.turn.state==="failed"?"failed":p.turn.state==="cancelled"?"normal":p.turn.state==="running"?"active":"waiting"}
          title={status()} detail={detail()}/>
        <If when={p.turn.error}><FailureDetail error={p.turn.error||""}/></If>
        <If when={p.turn.failoverOffer}>
          {offer => (
            <View
              testID={"failover-offer-" + p.turn.turn}
              style={{
                ...row,
                gap: 10,
                marginTop: 8,
                paddingVertical: 8,
                paddingHorizontal: 10,
                borderRadius: design.radius.field,
                borderWidth: 1,
                borderColor: t().line,
                backgroundColor: t().fill,
                alignItems: "center",
              }}
            >
              <Icon name="git_branch" size={14} color={t().primary} />
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <Text style={text(12, 560)}>
                  {offer().changed_files_count > 0
                    ? tr(
                        `已修改 ${offer().changed_files_count} 个文件 · 为避免混写已暂停自动切换`,
                        `${offer().changed_files_count} file(s) modified · paused before switching`,
                      )
                    : tr("已检测到可用的接力槽位", "Backup execution slot available")}
                </Text>
                <Text style={muted(11)}>
                  {tr(
                    `将保留上下文与当前 Diff 交接给 ${offer().suggested_slot.label || offer().suggested_slot.agent_id}`,
                    `Hand off context & current diff to ${offer().suggested_slot.label || offer().suggested_slot.agent_id}`,
                  )}
                </Text>
              </View>
              <Button
                primary
                id={"failover-continue-" + p.turn.turn}
                label={tr(
                  `交给 ${offer().suggested_slot.label || offer().suggested_slot.agent_id} 接着做`,
                  `Continue with ${offer().suggested_slot.label || offer().suggested_slot.agent_id}`,
                )}
                action={() => void v2RunHandoffContinue(offer().run_id, offer().suggested_slot)}
              />
            </View>
          )}
        </If>
      </View>
      <If when={p.turn.state==="waiting"&&!p.hasAttentionCard}><Button primary label={pendingLabel(c.data().inbox,p.turn.turn).action} action={()=>c.openInbox({turn:p.turn.turn})}/></If>
      <If when={p.turn.state==="blocked"}><Button id="release-queue" label={tr("核对并恢复","Review & Resume")} action={()=>c.organizer.set("queue")}/></If>
      <If when={p.turn.state==="queued"||p.turn.state==="blocked"}><Button label={tr("取消任务","Cancel")} action={()=>void c.act("cancel",{id:p.turn.turn})}/></If>
      <If when={ended()&&!c.draft()}><Button label={tr("放回输入框","Restore to Composer")} action={()=>void c.reuse(p.turn,true)}/></If>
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
  const activeAttention=computed(()=>c.threadAttention().filter((item)=>item.blocking&&(item.status==="pending"||item.status==="needs_redo"||item.status==="awaiting_delivery")));
  const unlinkedAttention=computed(()=>activeAttention().filter((item)=>!item.run_id||!c.stream().some((t)=>t.turn===v2TurnNumForRun(item.run_id!))));
  const attentionForTurn=(turnNum:number)=>activeAttention().filter((item)=>item.run_id&&v2TurnNumForRun(item.run_id)===turnNum);
  // Group only adjacent completed checks on one run. All original turns remain
  // in the session and a search hit or a direct link reveals its exact turn.
  const history=signal<number[]>([]);
  const checkGroups=computed(()=>{
    const turns=c.stream(),ends=new Map<number,number>(),hidden=new Map<number,number>();
    for(let i=0;i<turns.length;i++){
      const start=turns[i],run=start.options.mission;
      if(!run||!start.deliveryResult||start.state!=="done")continue;
      let j=i;
      while(j+1<turns.length&&turns[j+1].options.mission===run&&turns[j+1].deliveryResult&&turns[j+1].state==="done")j++;
      if(j>i){
        ends.set(turns[j].turn,j-i);
        for(let k=i;k<j;k++)hidden.set(turns[k].turn,turns[j].turn);
      }
      i=j;
    }
    return {ends,hidden};
  });
  const shown=computed(()=>{
    const map=checkGroups().hidden;
    if(!map.size)return c.stream();
    return c.stream().filter(v=>!map.has(v.turn)||history().includes(map.get(v.turn)!)||hit()?.turn===v.turn||
      c.data().inbox.some(q=>q.turn===v.turn||q.anchor===v.turn)||c.data().reviews.some(r=>r.owner===session&&r.origin===v.turn));
  });
  const saved=c.scrollOffsets.get(session);
  const follow=signal(!saved);
  const end=()=>scroll?.scrollToEnd({animated:false});
  function scrollTo(turn:number,inset=0){
    let idx=shown().findIndex(v=>v.turn===turn);
    if(idx<0)idx=shown().findIndex(v=>v.turn===checkGroups().hidden.get(turn));
    if(idx>=0)scroll?.scrollToIndex({index:idx,viewPosition:0,viewOffset:-inset,animated:false});
  }
  cleanup(()=>{closed=true;cancelAnimationFrame(frame);cancelAnimationFrame(measure)});
  effect(()=>{
    const items=shown(),jump=hit();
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
  const outputs=signal<number[]>([]);
  const handoffOpen=signal<number[]>([]);
  const checkStatus=(turn:Turn)=>{
    const r=turn.deliveryResult;
    return r?.empty?"未发现用例":r?.skipped?"部分检查已跳过":r?.ok?"检查通过":"检查未通过";
  };
  const move=(delta:number)=>{
    const h=hit();if(!h)return;
    const list=h.matches;
    c.jumpTurn(session,list[(list.indexOf(h.turn)+list.length+delta)%list.length],list,h.query);
  };
  const latestDoneTurn=computed(()=>{
    const done=shown().filter(item=>item.state==="done");
    return done.length?done[done.length-1]!.turn:0;
  });
  const readingColumn=()=>c.visiblePanel()||c.chatWidth()<540
    ? {width:"100%" as const,maxWidth:undefined}
    : {width:"100%" as const,maxWidth:design.reading,alignSelf:"center" as const};
  return <View style={{flex:1,minHeight:0}}>
    <If when={hit()?.query}>{q=>
      <View style={{...row,paddingHorizontal:18,gap:7,height:35}}>
        <Icon name="search" size={14}/><Text style={{...muted(),flex:1,numberOfLines:1}}>{q()}</Text>
        <Text style={muted()}>{(hit()?.matches.indexOf(hit()!.turn)??0)+1} / {hit()?.matches.length} {tr("轮","turns")}</Text>
        <IconButton id="match-prev" icon="chevron_left" label={tr("上一处","Previous match")} action={()=>move(-1)}/>
        <IconButton id="match-next" icon="chevron_right" label={tr("下一处","Next match")} action={()=>move(1)}/>
        <IconButton id="match-close" icon="x" label={tr("结束定位","Clear match")} action={()=>c.location.set(null)}/>
      </View>
    }</If>
    <List ref={v=>scroll=v} style={{flex:1}} testID="history" each={shown()} keyExtractor={turn=>String(turn.turn)}
      estimatedItemSize={288} initialScrollAtEnd={!saved&&!hit()} maintainVisibleContentPosition={{autoscrollToBottomThreshold:0.08,animated:false}}
      header={()=><View style={{...column,...readingColumn(),gap:10}}>
        <FlowCards c={c} after={0}/>
        <Each of={unlinkedAttention()} key={item=>item.id}>{item=>
          <InlineAttentionCard c={c} item={item()}/>
        }</Each>
        <Each of={c.data().inbox.filter(q=>!q.attentionId&&q.session===c.sid()&&!c.stream().some(item=>item.turn===q.turn||item.turn===q.anchor))} key={q=>[q.session,q.turn,q.id].join("/")}>{q=>
          <Request c={c} q={q()} inline/>
        }</Each>
      </View>}
      footer={()=><View style={{...column,...readingColumn(),paddingTop:4,paddingBottom:8}}>
        <LivingPlanCard c={c}/>
      </View>}
      contentStyle={{paddingHorizontal:c.visiblePanel()||c.chatWidth()<540?18:32,paddingTop:20,paddingBottom:44}}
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
              const turn=shown()[pos.index]?.turn;
              if(turn)c.scrollOffsets.set(session,{y,turn,inset:pos.offset});
            });
          });
        }
      }}>
      {item=><Each of={[item()]} key={v=>v.turn}>{turn=>{
          const inboxLocated=()=>hit()?.turn===turn().turn&&!hit()?.query;
          const hovered=signal(false);
          const isFrontier=()=>turn().turn===latestDoneTurn();
          const shapeOf=(tItem:Turn):"single"|"discuss"|"compare"|"dag"=>{
            const rid=tItem.handoff?.runUuid||v2RunUuidForTurn(tItem.turn)||"";
            const tid=v2ThreadUuidForSession(c.sid())||"";
            const run=tid&&rid?v2RunsForThread(tid).find(r=>r.id===rid):undefined;
            if(run)return run.shape;
            if(tItem.round)return tItem.round.mode==="talk"?"discuss":"compare";
            return "single";
          };
          const transitionShape=computed(()=>{
            c.flowRevision();
            const list=shown();
            const idx=list.findIndex(x=>x.turn===turn().turn);
            if(idx<=0)return null;
            const cur=shapeOf(list[idx]!);
            const prev=shapeOf(list[idx-1]!);
            return cur!==prev?cur:null;
          });
          return <View testID={"turn-"+turn().turn}
            onMouseEnter={()=>hovered.set(true)}
            onMouseLeave={()=>hovered.set(false)}
            style={{
            ...column,
            ...readingColumn(),
            gap:12,
            paddingBottom:30,
            ...(inboxLocated()?{
              borderWidth:1,
              borderColor:t().primary+"44",
              borderRadius:radii.composer,
              backgroundColor:t().faint,
              paddingHorizontal:16,
              paddingTop:12,
              paddingBottom:18,
              marginBottom:14,
            }:{})
          }}>
            <If when={transitionShape()}>{sh=><ShapeTransitionDivider shape={sh()}/>}</If>
            <If when={inboxLocated()}>
              <View testID={"turn-located-"+turn().turn} style={{...row,gap:8,alignItems:"center"}}>
                <Icon name="inbox" size={13} color={t().primary}/>
                <Text style={{...text(12,560,t().primary),flex:1}}>{tr("来自收件箱定位","Located from Inbox")}</Text>
                <IconButton id={"clear-locate-"+turn().turn} icon="x" size={12} label={tr("清除高亮","Dismiss highlight")} action={()=>c.location.set(null)}/>
              </View>
            </If>
            <If when={hit()?.turn===turn().turn&&hit()?.query}><View style={{backgroundColor:t().faint,padding:9,borderRadius:radii.field}}>
              <Text style={text(13,500,t().primary)}>{matchText(turn().messages,hit()?.query||"")}</Text>
            </View></If>
            <If when={turn().state==="done"&&turn().deliveryResult}>
             <View style={{...row,gap:7}}>
              <Icon name={turn().deliveryResult?.ok?"check":"circle_alert"} size={14} color={turn().deliveryResult?.ok?t().success:t().warning}/>
              <Text style={{...text(13,530,t().copy),flex:1,numberOfLines:2}}>{(checkGroups().ends.has(turn().turn)?"最近一次":"")+checkStatus(turn())}</Text>
              <If when={checkGroups().ends.get(turn().turn)}>{n=>
               <Button id="earlier-checks" label={history().includes(turn().turn)?"收起历史":"此前 "+n()+" 次"} action={()=>history.update(ids=>ids.includes(turn().turn)?ids.filter(id=>id!==turn().turn):[...ids,turn().turn])}/>
              }</If>
              <Button id={"output-"+turn().turn} label={outputs().includes(turn().turn)?"收起":"查看输出"} action={()=>outputs.update(ids=>ids.includes(turn().turn)?ids.filter(id=>id!==turn().turn):[...ids,turn().turn])}/>
             </View>
            </If>
            <If when={turn().state!=="done"||!turn().deliveryResult||outputs().includes(turn().turn)||hit()?.turn===turn().turn}>
            <View selectable testID={"user-prompt-"+turn().turn} style={{
              width:"100%",
              backgroundColor:t().fill,
              borderWidth:1,
              borderColor:t().line,
              borderLeftWidth:2.5,
              borderLeftColor:t().primaryBorder,
              paddingHorizontal:15,
              paddingVertical:11,
              borderRadius:radii.sheet,
              gap:5,
            }}>
              <If when={turn().options.images?.length}><SentImages c={c} ids={turn().options.images!}/></If>
              <UserBody turn={turn()}/>
              <Each of={turn().prompt.split("\n\n[Legato 附件 · ").slice(1)}>{part=>
                <Text style={{...muted(11),marginTop:4,numberOfLines:1}}>↳ {part().split("]")[0]}</Text>
              }</Each>
            </View>
            <Versions c={c} turn={turn()} revealed={hovered()}/>
            <Each of={c.current()?.guidance?.filter(g=>g.turn===turn().turn)||[]} key={g=>g.id}>{g=>
              <View selectable style={{alignSelf:"stretch",gap:4,paddingLeft:12,borderLeftWidth:2,borderColor:t().primary+"66"}}>
                <Text style={text(13.5,430,t().ink)}>{g().body}</Text>
                <Text style={muted(11)}>{({queued:"等待引导",sent:"等待原生回执",accepted:"Codex 已接收补充",expired:"任务已经结束，补充未发出",unknown:"接收状态未知，请先核对原生记录",rejected:"原生接口拒绝了这条补充"})[g().state]}</Text>
                <If when={["rejected","expired","unknown"].includes(g().state)}><Button label="放回输入框" action={()=>c.compose(g().body,"codex")}/></If>
              </View>
            }</Each>
            <If when={turn().options.refs?.length||turn().options.images?.length}><ActionButton variant="ghost" size="sm" onPress={()=>void c.reuse(turn())}
      style={[actionLayout.stack, {alignSelf:"flex-start"}]}>
              <Text style={text(12,500,t().primary)}>{tr("再次引用这组材料","Reuse Attachments")}</Text>
            </ActionButton></If>
            <If when={turn().round&&turn().state==="queued"}><InProgress c={c} turn={turn()}/></If>
            <If when={turn().round}>{g=>{
              const runUuid=()=>turn().handoff?.runUuid||v2RunUuidForTurn(turn().turn)||"";
              const threadUuid=()=>v2ThreadUuidForSession(c.sid())||"";
              const discussRoom=computed(()=>{
                c.flowRevision();
                const tid=threadUuid(),rid=runUuid();
                return tid&&rid?v2DiscussionForRun(tid,rid):undefined;
              });
              const v2Run=computed(()=>{
                c.flowRevision();
                const tid=threadUuid(),rid=runUuid();
                return tid&&rid?v2RunsForThread(tid).find(r=>r.id===rid):undefined;
              });
              return <View style={{gap:8}}>
                <If when={discussRoom()} else={
                  <If when={v2Run()?.shape==="compare"&&runUuid()} else={<RoundView c={c} g={g()}/>}>
                    <CompareMatrixCard c={c} runId={runUuid()}/>
                  </If>
                }>{rm=><DiscussionCompactCard c={c} room={rm()}/>}</If>
                <If when={g().state==="done"&&(turn().written||turn().assessment||c.changes().some(e=>e.turn===turn().turn))}>
                  <ResultSummary c={c} turn={turn()}/>
                </If>
              </View>;
            }}</If>
            <If when={!turn().round}>
            {()=>{
              const runUuid=()=>turn().handoff?.runUuid||v2RunUuidForTurn(turn().turn)||"";
              const threadUuid=()=>v2ThreadUuidForSession(c.sid())||"";
              const v2Run=computed(()=>{
                c.flowRevision();
                const tid=threadUuid(),rid=runUuid();
                return tid&&rid?v2RunsForThread(tid).find(r=>r.id===rid):undefined;
              });
              const isDag=()=>v2Run()?.shape==="dag";
              return <View style={{gap:10}}>
              <If when={!isDag()}>
                <View style={{gap:4}}>
                  <View style={{...row,gap:8,alignItems:"center"}}>
                    <AgentMark id={turn().harness} size={18}/>
                    <Text style={text(13,600,t().ink)}>{nameOf(turn().harness)}</Text>
                    <If when={modelLine({harness:turn().harness,model:turn().options.model||"",effort:turn().options.effort||""},c.catalog())}>
                      {ml=><MetricPill label={ml()} mono/>}
                    </If>
                    <If when={turn().state==="running"}><MiniLevels active color={t().primary}/></If>
                    <View style={{flex:1}}/>
                    <If when={turn().state==="done"&&(turn().elapsed!=null||!!turn().usage)}>
                      <Text style={{...muted(11,480),...tabular}}>
                        {[turn().elapsed!=null?turn().elapsed+tr("s","s"):"",turn().usage?`${turn().usage} tok`:""].filter(Boolean).join(" · ")}
                      </Text>
                    </If>
                  </View>
                  <MemoryUsageChip c={c} turn={turn().turn} memoryIds={turn().handoff?.memoryIds||[]}/>
                </View>
              </If>
              <If when={turn().handoff?.mode==="verbatim"||turn().handoff?.mode==="compressed"}>
                {()=>{
                  const h=()=>turn().handoff!;
                  const open=()=>handoffOpen().includes(turn().turn);
                  const toggle=()=>handoffOpen.update(ids=>ids.includes(turn().turn)?ids.filter(id=>id!==turn().turn):[...ids,turn().turn]);
                  const fromId=()=>h().fromAgent||"";
                  const toId=()=>h().toAgent||turn().harness;
                  const isCrossAgent=()=>!!fromId()&&fromId()!==toId();
                  const title=()=>{
                    if(isCrossAgent())return tr(`已无缝交接 · ${nameOf(fromId())} → ${nameOf(toId())}`,`Seamless handoff · ${nameOf(fromId())} → ${nameOf(toId())}`);
                    return handoffSentence(h().mode,h().items??h().transferred.length);
                  };
                  return <View
                    testID={"handoff-receipt-"+turn().turn}
                    style={{
                      gap:8,
                      paddingVertical:9,
                      paddingHorizontal:12,
                      borderRadius:design.radius.field,
                      borderWidth:1,
                      borderColor:t().line,
                      backgroundColor:t().fill,
                    }}
                  >
                    <View style={{...row,gap:10,alignItems:"center"}}>
                      <If when={isCrossAgent()} else={<Icon name="git_branch" size={14} color={t().primary}/>}>
                        <View style={{...row,gap:4,alignItems:"center",flexShrink:0}}>
                          <AgentMark id={fromId()} size={15}/>
                          <LegatoSlur fromId={fromId()} toId={toId()} width={40} height={14}/>
                          <AgentMark id={toId()} size={15}/>
                        </View>
                      </If>
                      <View style={{flex:1,minWidth:0,gap:4}}>
                        <Text style={{...text(12,560,t().ink),numberOfLines:1}}>{title()}</Text>
                        <View style={{...row,gap:5,flexWrap:"wrap",alignItems:"center"}}>
                          <If when={h().rulesCount}><MetricPill label={tr(`${h().rulesCount} 条规则`,`${h().rulesCount} rules`)}/></If>
                          <If when={h().diffFilesCount}><MetricPill label={tr(`${h().diffFilesCount} 个 Diff`,`${h().diffFilesCount} diffs`)} tone="primary"/></If>
                          <MetricPill label={tr("Skills & MCP 随行","Skills & MCP synced")} tone="success"/>
                        </View>
                      </View>
                      <ActionButton
                        variant="ghost"
                        size="xs"
                        testID={"handoff-toggle-"+turn().turn}
                        onPress={toggle}
                      >
                        {open()?tr("收起","Hide"):tr("交接详情","Details")}
                      </ActionButton>
                    </View>
                    <If when={open()}>
                      <View selectable style={{gap:6,paddingTop:7,borderTopWidth:1,borderColor:t().line}}>
                        <Text style={{...muted(12),lineHeight:18}}>
                          {h().summary||handoffSentence(h().mode,h().items??h().transferred.length)}
                        </Text>
                        <View style={{...row,gap:8}}>
                          <ActionButton
                            variant="outline"
                            size="xs"
                            testID={"handoff-inspect-ctx-"+turn().turn}
                            onPress={()=>void c.inspectTurn(turn().turn)}
                          >
                            {tr("核对完整上下文","Inspect Full Context")}
                          </ActionButton>
                        </View>
                      </View>
                    </If>
                  </View>;
                }}
              </If>
              <If when={turn().steps?.length&&(turn().state==="running"||turn().state==="waiting"||c.expanded()[turn().turn])}>
               <Each of={turn().steps||[]}>{step=>
                <View style={{...row,gap:7}}>
                 <Icon name={step().status==="completed"?"check":step().status==="inProgress"?"activity":"minus"} color={step().status==="inProgress"?t().primary:t().muted} size={13}/>
                 <Text style={{...text(13,step().status==="inProgress"?550:400,step().status==="inProgress"?t().copy:t().muted),flex:1}}>{step().step}</Text>
                </View>
               }</Each>
              </If>
              <Each of={c.current()?.activity.filter((e):e is InteractionActivity=>e.kind==="interaction"&&e.turn===turn().turn)} key={e=>e.id}>{e=>
                <View style={{...row,gap:7}}>
                  <Icon name={e().data.phase==="started"?"activity":["allowed","resolved","window"].includes(e().data.phase)?"check":"circle_help"} size={14}/>
                  <Text style={{...muted(12,500),flex:1,numberOfLines:2,color:["failed","unsupported","unknown","denied"].includes(e().data.phase)?t().warning:e().data.phase==="window"?t().success:t().muted}}>{e().data.label}</Text>
                </View>
              }</Each>
              <If when={!turn().messages.some(m=>m.role==="assistant"&&m.tag!=="followup_answer")&&(!!turn().partial||!!c.feedback(turn().turn)?.items.length)}>
                <ReplyStream c={c} turn={turn()} body={turn().partial||""} live/>
              </If>
              <If when={isDag()&&runUuid()}>
                <WorkflowCompactProgress c={c} runId={runUuid()}/>
              </If>
              <If when={runUuid()}>
                <LiveActivityStrip c={c} runId={runUuid()} active={turn().state==="running"}/>
              </If>
              <Each of={turn().messages.filter(m=>(m.role!=="user"||m.tag==="followup_question")&&m.role!=="tool"&&m.role!=="guidance")} key={m=>m.seq}>{m=>
                <If when={m().tag==="followup_question"||m().tag==="followup_answer"} else={
                  <If when={m().role==="assistant"} else={<View selectable><Text style={muted(13)}>{m().role==="question"?"提问 · ":"你的回答 · "}{questionText(m().role,m().body)}</Text></View>}>
                    <If when={turn().options.terminal} else={<ReplyStream c={c} turn={turn()} body={m().body} dedupeDoneDiff={!!(turn().written||turn().checks||turn().assessment||c.changes().some(e=>e.turn===turn().turn))} tools={m().seq===turn().messages.findLast(item=>item.role==="assistant"&&item.tag!=="followup_answer")?.seq} quote={v=>c.selection("reply-"+m().seq,"回答 #"+turn().turn+" · 消息 "+m().seq,v,turn().turn)}/>}>
                      <TerminalMessage value={m().body}/>
                    </If>
                  </If>
                }>
                  <View
                    testID={"followup-msg-"+m().seq}
                    selectable
                    style={{
                      gap:5,
                      paddingHorizontal:14,
                      paddingVertical:10,
                      borderRadius:radii.sheet,
                      backgroundColor:t().fill,
                      alignSelf:m().tag==="followup_question"?"flex-end":"stretch",
                      maxWidth:m().tag==="followup_question"?"82%":"100%",
                    }}
                  >
                    <View style={{...row,gap:6,alignItems:"center"}}>
                      <Badge variant={m().tag==="followup_question"?"outline":"secondary"}>
                        {m().tag==="followup_question"?tr("追问","Follow-up"):tr("追问回复","Follow-up Reply")}
                      </Badge>
                      <Text style={muted(11.5)}>
                        {m().tag==="followup_question"?tr("来自收件箱","From Inbox"):tr("只读旁路答复","Read-only bypass")}
                      </Text>
                    </View>
                    <If when={m().tag==="followup_answer"} else={<Text style={{...text(13.5,440,t().ink),lineHeight:21}}>{m().body}</Text>}>
                      <Body value={m().body}/>
                    </If>
                  </View>
                </If>
              }</Each>
              <If when={turn().written||turn().checks||turn().assessment||c.changes().some(e=>e.turn===turn().turn)}>
                <ResultSummary c={c} turn={turn()}/>
              </If>
              <View style={{...row,gap:4,flexWrap:"nowrap",alignItems:"center",opacity:isFrontier()||hovered()||!!c.expanded()[turn().turn]?1:0,pointerEvents:isFrontier()||hovered()||!!c.expanded()[turn().turn]?"auto":"none"}}>
                <View style={{...row,gap:2,alignItems:"center"}}>
                <If when={turn().messages.find(m=>m.role==="assistant"&&m.tag!=="followup_answer")}>{m=><View style={{...row,gap:2}}>
                      <Copy value={m().body}/>
                      <IconButton id={"remember-turn-"+turn().turn} icon="book_open" size={14} label={tr("记住这条内容","Remember this")} action={()=>c.openMemoryCapture({text:m().body.slice(0,240),defaultScope:c.cwd()?"workspace":"personal",defaultKind:inferMemoryKind(m().body),source:"selection"})}/>
                </View>}</If>
                <ExecutionToggle c={c} turn={turn()}/>
                <If when={turn().state!=="done"&&turn().options.access&&turn().options.access!=="read"}><Text style={text(11,500,t().warning)}>{accessName[turn().options.access!]}</Text></If>
                </View>
                <If when={turn().state==="done"&&!!runUuid()}>
                  <View style={{width:1,height:11,backgroundColor:t().line,marginHorizontal:2}}/>
                </If>
                <TurnEscalationBar c={c} turn={turn()} runId={runUuid()} shape={isDag()?"dag":"single"} activeFrontier={isFrontier()} hovered={hovered()}/>
              </View>
              <If when={c.expanded()[turn().turn]}>
                <View style={{gap:8,padding:12,borderRadius:radii.sheet,backgroundColor:t().fill}}>
                  <Text style={{...muted(12),lineHeight:20}}>{[turn().elapsed!=null?turn().elapsed+tr(" 秒","s"):"",turn().usage?turn().usage+" tokens":"",turn().options.route?.reason].filter(Boolean).join(" · ")}</Text>
                  <If when={turn().codex}>{info=><CodexTime info={info()}/>}</If>
                <ActivityTrail c={c} turn={turn().turn} waiting={turn().state==="waiting"}/>
                </View>
              </If>
              <If when={turn().state!=="done"&&turn().state!=="interrupted"&&!(turn().state==="waiting"&&attentionForTurn(turn().turn).length>0)}><InProgress c={c} turn={turn()} hasAttentionCard={attentionForTurn(turn().turn).length>0}/></If>
            </View>;
            }}
            </If>
            </If>
            <If when={turn().state==="interrupted"}>
              <If when={turn().interruptedEpoch != null} else={<Text testID={"turn-interrupted-"+v2RunUuidForTurn(turn().turn)} style={text(13,500,t().warning)}>{states.interrupted}</Text>}>
                <RunResumeAction c={c} runId={v2RunUuidForTurn(turn().turn)||""} threadId={v2ThreadUuidForSession(c.sid())||""} epoch={turn().interruptedEpoch}/>
              </If>
            </If>
            <Each of={attentionForTurn(turn().turn)} key={item=>item.id}>{item=>
              <InlineAttentionCard c={c} item={item()}/>
            }</Each>
            {()=>{
              const runUuid=()=>turn().handoff?.runUuid||v2RunUuidForTurn(turn().turn);
              const suggestionsForTurn=computed(()=>{
                c.data();
                if(turn().state!=="done")return [];
                const rid=runUuid();
                if(!rid)return [];
                return v2CachedMemoryItems().filter(
                  m=>m.state==="suggested"&&(m.source.kind==="agent_suggested"||m.source.kind==="auto_extracted")&&m.source.run_id===rid
                );
              });
              const activePool=computed(()=>{
                c.data();
                return v2CachedMemoryItems().filter(m=>m.state==="active");
              });
              return <Each of={suggestionsForTurn()} key={m=>m.id}>{item=>
                <MemorySuggestionBar c={c} item={item()} activeItems={activePool()}/>
              }</Each>;
            }}
            <Each of={c.data().inbox.filter(q=>!q.attentionId&&(q.turn===turn().turn||q.anchor===turn().turn))} key={q=>[q.session,q.turn,q.id].join("/")}>{q=>
              <Request c={c} q={q()} inline/>
            }</Each>
            <Each of={c.data().reviews.filter(r=>r.owner===c.sid()&&r.origin===turn().turn)} key={r=>r.id}>{r=><ReviewCard c={c} r={r()}/>}</Each>
            <FlowCards c={c} after={turn().turn}/>
          </View>;
      }}</Each>}
    </List>
    <ScrollEdgeFade height={26}/>
    <If when={!follow()}><View style={{position:"absolute",bottom:10,left:0,right:0,alignItems:"center",pointerEvents:"box-none"}}>
      <View style={{backgroundColor:t().raised,borderWidth:1,borderColor:t().line,borderRadius:radii.round,boxShadow:t().shadow}}>
        <IconButton id="jump-latest" icon="arrow_down" label={tr("回到最新消息","Jump to latest")} action={()=>{c.location.set(null);follow.set(true);end();}}/>
      </View>
    </View></If>
  </View>;
}

export function Chat(p:Props) {
  const c=p.c,tab=signal(0);
  const positions=new Map<number,BoardPosition>();
  return <View style={{flex:1,minHeight:0}}>
    <View style={{...row,paddingHorizontal:18,paddingVertical:5,borderBottomWidth:1,borderBottomColor:t().line}}>
      <View style={{width:300,maxWidth:"100%"}}>
        <Segments compact tabs id="chat-view" label={tr("会话视图","Conversation view")}
          options={[tr("对话","Chat"),tr("白板","Whiteboard"),tr("渲染测试","Render Lab")]} selected={tab()} change={i=>tab.set(i)}/>
      </View>
    </View>
    <If when={tab()===0}><ChatConversation c={c}/></If>
    <If when={tab()===1}>
      <Each of={[c.sid()]} key={sid=>sid}>{sid=>
        <RunBoard c={c} chat={()=>tab.set(0)} positions={positions}/>
      }</Each>
    </If>
    <If when={tab()===2}><RenderLab/></If>
  </View>;
}

function ChatConversation(p:Props) {
  const {c}=p;
  const height=signal(0), form=signal({width:0,height:0});
  const remaining=()=>height()-form().height;
  const extra=()=>calloutHeight(form().width)+calloutGap;
  const hasReadyAgent=computed(()=>c.agents().some(h=>h!=="legato-demo"&&!c.unavailable(h)));
  const guide=computed(()=>!c.sid()&&c.ready()&&!hasReadyAgent()&&c.showHarnessCallout()&&form().width>0&&remaining()>=extra()+16);
  const compactGuide=computed(()=>!c.sid()&&c.ready()&&!hasReadyAgent()&&c.showHarnessCallout()&&!guide());
  const showStarters=computed(()=>!c.sid()&&c.ready()&&hasReadyAgent()&&!c.draft().trim()&&!c.activeLivingPlan()&&(!height()||height()>=440));
  const bottom=()=>c.sid()?10:Math.max(0,Math.min(c.consoleOpen()?10:86,remaining()-16));
  // Keep the composer in its original position while there is room below it.
  const top=()=>guide()?Math.min(extra()-bottom(),remaining()-extra()-16):0;
  const stageVisible=computed(()=>!c.sid()&&!c.focusMode()&&hasReadyAgent()&&(!height()||height()>360));
  const multiPickMode=linkedSignal(()=>{c.sid();return false;});
  const isMultiStage=()=>c.multi()||multiPickMode();
  const autoSelected=()=>!isMultiStage()&&c.target()==="auto";
  function exitMultiToLead(){
    multiPickMode.set(false);
    if(c.multi()&&c.team().length){
      c.applyRecipients([c.team()[0]]);
    }
  }
  function toggleStageMulti(){
    if(isMultiStage()){
      exitMultiToLead();
      return;
    }
    if(c.target()==="auto"){
      const firstReady=c.agents().find(h=>h!=="legato-demo"&&!c.unavailable(h));
      if(firstReady)c.select(firstReady);
    }
    multiPickMode.set(true);
  }
  type StarterItem={id:string;icon:string;label:string;active?:boolean;action:()=>void};
  const starters=computed<StarterItem[]>(()=>c.focusMode()?[
    {id:"starter-think",icon:"corner_down_right",label:tr("理清复杂思路","Think Through a Problem"),action:()=>c.draft.set(tr("帮我从不同视角梳理这个问题的关键取舍：","Help me think through the key trade-offs of: "))},
    {id:"starter-write",icon:"square_pen",label:tr("润色与重写文稿","Draft or Refine Writing"),action:()=>c.draft.set(tr("请帮我把下面这段文字写得更清晰、有说服力：","Please rewrite and sharpen the following draft: "))},
    {id:"starter-plan-calm",icon:"book_open",label:tr("拆解执行清单","Break Down a Goal"),action:()=>c.draft.set(tr("帮我把这个目标拆解为清晰的阶段步骤：","Break this goal down into clear actionable milestones: "))},
  ]:[
    {id:"starter-discuss",icon:"corner_down_right",label:tr("多模型讨论","Multi-Agent Discuss"),active:c.multi()&&c.mode()==="talk",action:()=>{if(c.multi()&&c.mode()==="talk")exitMultiToLead();else{multiPickMode.set(false);c.enterCollab("talk");}}},
    {id:"starter-compare",icon:"file_diff",label:tr("并行方案对比","Parallel Compare"),active:c.multi()&&c.mode()==="compare",action:()=>{if(c.multi()&&c.mode()==="compare")exitMultiToLead();else{multiPickMode.set(false);c.enterCollab("compare");}}},
    {id:"starter-plan",icon:"workflow",label:tr("规划多步工作流","Plan a Workflow"),active:c.planning(),action:()=>{multiPickMode.set(false);c.toggleWorkflowPlan();}},
  ]);
  return <View onLayout={e=>height.set(e.bounds.size.height)} style={{flex:1,minHeight:0,justifyContent:c.sid()?"flex-end":"center"}}>
    <If when={c.sid()}><Each of={[c.sid()]} key={id=>id}>{id=><Conversation c={c}/>}</Each></If>
    <View style={{paddingHorizontal:c.visiblePanel()||c.chatWidth()<540?18:32,paddingBottom:guide()?0:bottom(),paddingTop:top()}}>
      <View onLayout={e=>form.set(e.bounds.size)} style={{...column,gap:height()<480?16:c.focusMode()?24:26,...(c.visiblePanel()||c.chatWidth()<540?{width:"100%",maxWidth:undefined}:{width:"100%",maxWidth:design.reading,alignSelf:"center"})}}>
        <If when={!c.sid()&&(!height()||height()>360)}>
          <View style={{alignItems:"center",gap:10}}>
            <Image src={dark()?Dark:Light} accessibilityLabel="Legato"
              style={{alignSelf:"center",width:168,height:61,objectFit:"contain"}}/>
            <If when={stageVisible()}>
              <View testID="ensemble-readiness-strip" style={{...row,gap:2,flexWrap:"wrap",justifyContent:"center",alignItems:"center",paddingHorizontal:5,paddingVertical:3,borderRadius:radii.round,backgroundColor:t().fill,borderWidth:1,borderColor:t().line}}>
                <ActionButton variant="ghost" size="xs" testID="launchpad-agent-auto"
                  accessibilityLabel={tr("自动路由","Auto Route")}
                  tooltip={tr("自动路由 · 根据任务类型自动选择最优执行者","Auto Route · Picks the best agent for your task")}
                  selected={autoSelected()}
                  onPress={()=>{multiPickMode.set(false);c.select("auto")}}
                  style={[actionLayout.row,{
                    ...row,gap:4,height:22,paddingHorizontal:8,borderRadius:radii.round,
                    backgroundColor:autoSelected()?t().raised:"transparent",
                    borderWidth:autoSelected()?1:0,
                    borderColor:autoSelected()?t().border:"transparent",
                  }]}
                  hoverStyle={{backgroundColor:autoSelected()?t().raised:t().hover}}>
                  <Icon name="sparkles" size={11} color={autoSelected()?t().primary:t().muted}/>
                  <Text style={text(11,autoSelected()?600:460,autoSelected()?t().ink:t().muted)}>{tr("自动","Auto")}</Text>
                </ActionButton>
                <View style={{width:1,height:12,backgroundColor:t().line,marginHorizontal:3}}/>
                <Each of={c.agents().filter(h=>h!=="legato-demo"&&!c.unavailable(h))} key={id=>id}>{id=>{
                  const seatCount=()=>c.multi()?c.team().filter(m=>m.harness===id()).length:(!c.multi()&&c.target()===id()?1:0);
                  const active=()=>seatCount()>0;
                  const multiHighlighted=()=>isMultiStage()&&active();
                  const singleHighlighted=()=>!isMultiStage()&&active();
                  return <ActionButton variant="ghost" size="xs" testID={"launchpad-agent-"+id()}
                    accessibilityLabel={nameOf(id())}
                    tooltip={isMultiStage()
                      ?tr(`点击将 ${nameOf(id())} 加入或移出协作阵容`,`Click to add or remove ${nameOf(id())} from the crew`)
                      :tr(`切换至 ${nameOf(id())}（按住 ⌘ 点击可加入多选）`,`Switch to ${nameOf(id())} (⌘+Click to multi-select)`)}
                    selected={active()}
                    onPress={e=>{
                      const mod=Boolean(e.modifiers?.platform||e.modifiers?.control||e.modifiers?.shift);
                      if(mod||isMultiStage()){
                        c.toggleStageMember(id());
                      }else{
                        c.select(id());
                      }
                    }}
                    style={[actionLayout.row,{
                      ...row,gap:4,height:22,paddingHorizontal:7.5,borderRadius:radii.round,
                      backgroundColor:multiHighlighted()?t().primarySubtle:singleHighlighted()?t().raised:"transparent",
                      borderWidth:active()?1:0,
                      borderColor:multiHighlighted()?t().primaryBorder:singleHighlighted()?t().border:"transparent",
                    }]}
                    hoverStyle={{backgroundColor:multiHighlighted()?t().faint:singleHighlighted()?t().raised:t().hover}}>
                    <If when={multiHighlighted()&&seatCount()===1}>
                      <Icon name="check" size={10} color={t().primary}/>
                    </If>
                    <AgentMark id={id()} size={11.5}/>
                    <Text style={text(11,active()?600:460,active()?t().ink:t().muted)}>{nameOf(id()).replace(" Code","").replace(" CLI","")}</Text>
                    <If when={seatCount()>1}>
                      <Text style={{...text(10,600,t().primary),...tabular}}>×{seatCount()}</Text>
                    </If>
                  </ActionButton>;
                }}</Each>
                <View style={{width:1,height:12,backgroundColor:t().line,marginHorizontal:3}}/>
                <ActionButton variant="ghost" size="xs" testID="launchpad-multi-toggle"
                  accessibilityLabel={isMultiStage()?tr("退出多选","Exit Multi-Select"):tr("开启多选协同","Enable Multi-Select")}
                  tooltip={isMultiStage()
                    ?tr("点击退出多选，回到单执行者模式","Click to exit multi-select")
                    :tr("多选执行者协同（或按住 ⌘ 点击任意执行者）","Multi-select agents (or ⌘+Click any agent)")}
                  selected={isMultiStage()}
                  onPress={toggleStageMulti}
                  style={[actionLayout.row,{
                    ...row,gap:3.5,height:22,paddingHorizontal:8,borderRadius:radii.round,
                    backgroundColor:isMultiStage()?t().primarySubtle:"transparent",
                    borderWidth:isMultiStage()?1:0,
                    borderColor:isMultiStage()?t().primaryBorder:"transparent",
                  }]}
                  hoverStyle={{backgroundColor:isMultiStage()?t().faint:t().hover}}>
                  <Icon name={isMultiStage()?"check":"plus"} size={10.5} color={isMultiStage()?t().primary:t().muted}/>
                  <Text style={{...text(11,isMultiStage()?600:480,isMultiStage()?t().primary:t().muted),...tabular}}>
                    {c.multi()?tr(`多选 · ${c.team().length}`,`Multi · ${c.team().length}`):tr("多选","Multi")}
                  </Text>
                </ActionButton>
              </View>
            </If>
          </View>
        </If>
        <Composer c={c} stageActive={stageVisible} multiPicking={multiPickMode}/>
        <If when={compactGuide()}>
          <View testID="compact-harness-callout" style={{...row,gap:10,paddingHorizontal:12,paddingVertical:8,borderRadius:radii.field,borderWidth:1,borderColor:t().line,backgroundColor:t().fill,alignItems:"center"}}>
            <Icon name="sparkles" size={14} color={t().primary}/>
            <Text style={{...text(12.5,500),flex:1}}>{tr("尚未连接可用执行者","No agent connected yet")}</Text>
            <ActionButton variant="default" size="xs" onPress={()=>c.openSettings("执行者")}>
              {tr("连接你的第一个执行者","Connect Agent")}
            </ActionButton>
          </View>
        </If>
        <If when={showStarters()}>
          <View testID="welcome-starters" style={{gap:10,alignItems:"center"}}>
            <If when={c.badge()>0}>
              <ActionButton variant="ghost" size="xs" testID="launchpad-inbox-whisper" onPress={()=>c.go("inbox")}
                style={[actionLayout.row,{...row,gap:7,height:26,paddingHorizontal:11,borderRadius:radii.round,borderWidth:1,borderColor:t().warning+"44",backgroundColor:t().warning+"12"}]}
                hoverStyle={{backgroundColor:t().warning+"20"}}>
                <View style={{width:6,height:6,borderRadius:radii.round,backgroundColor:t().warning}}/>
                <Text style={{...text(11.5,540,t().ink),...tabular}}>{tr(`${c.badge()} 项待处理审批与决定`,`${c.badge()} pending inbox item(s)`)}</Text>
                <Text style={text(11.5,560,t().primary)}>{tr("查看 →","Review →")}</Text>
              </ActionButton>
            </If>
            <View style={{...row,gap:8,flexWrap:"wrap",justifyContent:"center"}}>
              <Each of={starters()} key={s=>s.id}>{st=>
                <ActionButton variant="ghost" size="sm" testID={st().id} selected={!!st().active} onPress={()=>st().action()}
                  style={[actionLayout.row,{...row,gap:6,height:30,paddingHorizontal:12,borderRadius:radii.round,borderWidth:1,borderColor:st().active?t().primaryBorder:t().line,backgroundColor:st().active?t().faint:t().raised}]}
                  hoverStyle={{backgroundColor:st().active?t().faint:t().hover,borderColor:t().border}}>
                  <Icon name={st().icon} size={13} color={t().primary}/>
                  <Text style={text(12,st().active?580:500,st().active?t().primary:t().copy)}>{st().label}</Text>
                </ActionButton>
              }</Each>
            </View>
            <If when={!c.focusMode()}>
              <View style={{...row,gap:10,flexWrap:"wrap",justifyContent:"center",alignItems:"center"}}>
                <View style={{...row,gap:4,alignItems:"center"}}><Kbd>@</Kbd><Text style={muted(11)}>{tr("执行者 / MCP","Agents / MCP")}</Text></View>
                <View style={{...row,gap:4,alignItems:"center"}}><Kbd>#</Kbd><Text style={muted(11)}>{tr("引用","Context")}</Text></View>
                <View style={{...row,gap:4,alignItems:"center"}}><Kbd>$</Kbd><Text style={muted(11)}>{tr("技能","Skills")}</Text></View>
                <View style={{...row,gap:4,alignItems:"center"}}><Kbd>/</Kbd><Text style={muted(11)}>{tr("命令","Commands")}</Text></View>
                <View style={{...row,gap:4,alignItems:"center"}}><Kbd>&</Kbd><Text style={muted(11)}>{tr("随手记","Remember")}</Text></View>
                <If when={shortcutKbd("command_palette")}>
                  <View style={{...row,gap:4,alignItems:"center"}}><Kbd>{shortcutKbd("command_palette")}</Kbd><Text style={muted(11)}>{tr("命令面板","Palette")}</Text></View>
                </If>
              </View>
            </If>
          </View>
        </If>
      </View>
      <If when={guide()}><HarnessCallout width={form().width} open={()=>c.openSettings("执行者")} dismiss={c.dismissHarnessCallout}/></If>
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
    <Segments compact tabs id={"activity-filter-"+p.turn} label={tr("执行轨迹","Activity")} selected={tab()} change={tab.set}
     options={[tr("全部 ","All ")+events().length,tr("修改 ","Edits ")+edits().length,tr("待核对 ","Issues ")+problems().length]}/>
    <If when={!visible().length}><Text style={muted(12)}>{tab()===1?tr("本轮没有记录到文件修改","No file edits recorded"):tr("没有需核对的操作","No issues to check")}</Text></If>
   </If>
   <Each of={visible()} key={e=>e.id}>{e=>
    <ActionButton variant="ghost" size="sm" testID={"operation-index-"+e().id} tooltip={operationTitle(e())} onPress={()=>revealOperation(e().id)}
      style={[actionLayout.row, {...row,gap:7,paddingHorizontal:4,paddingVertical:2}]}>
      <StatusIcon op={e()}/>
      <Text style={{...text(12,500,t().copy),numberOfLines:1,flex:1}}>{operationTitle(e())}</Text>
    </ActionButton>
   }</Each>
 </View>;
}
