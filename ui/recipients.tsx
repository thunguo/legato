import { radii, actionLayout, design } from "./design";
import { Button as ActionButton, Input } from "nsh-longbridge";

import { Button, quiet as reduceMotion, fadeOut, Icon, row, center, text, muted, dark, theme as t, singleLine } from "./common";
import { searchText } from "./formControls";
import { linkedSignal, View, Text, Scroll, Overlay, signal, computed, effect, cleanup, untracked, batch, windowSize, keymap, type MouseEvent, type ViewRef, type LayoutAnimationAnimation } from "nsh";

import { type Client, type Instance, letter, nameOf, accessName } from "./client";
import { tr } from "./i18n/index.ts";
import { v2AgentSourceBadge } from "./v2Bridge";

import { SheetShield } from "./surfaces";
import { AgentMark } from "./agentMark";
import { effortOrder, groupTune, levelName, modelFor, modelSummary, shortModel } from "./workbench";
import { menuTrigger, NavigationMenu, type MenuRow } from "./navigationMenu";

type Pane="models"|"bulk"|"mode";
type Trigger="target"|"models";

const cell={...row,height:26,paddingHorizontal:7,borderRadius:radii.inner,gap:6};
const header={...row,height:26,paddingHorizontal:7,gap:4};
const oneLine={flex:1,numberOfLines:1} as const;
const quiet={...center,width:22,height:22,borderRadius:radii.inner};
const revealDuration=165;
const reveal:LayoutAnimationAnimation={type:"bezier",duration:revealDuration,bezier:[.16,1,.3,1]};
const modes=[
  {id:"compare",label:()=>tr("并行","Parallel"),hint:()=>tr("执行者各自独立回答，可对比或融合结果。","Agents answer independently; compare or fuse results.")},
  {id:"talk",label:()=>tr("讨论","Discuss"),hint:()=>tr("由首位执行者主持，执行者轮流发言，全程只读。","First agent moderates a read-only multi-agent discussion.")}
] as const;

function Mark(p:{id:string}){
  return <If when={p.id==="auto"} else={<AgentMark id={p.id} size={15}/>}>
    <Icon name="git_branch" size={15}/>
  </If>
}

export function DrawingPicker(p:{c:Client;focus:()=>void}) {
  const {c}=p, menu=menuTrigger();
  const current=()=>modelFor({harness:"codex",model:c.drawing().model||c.config().model},c.catalog());
  const effort=()=>c.drawing().reasoning_effort||"low";
  const name=()=>c.drawing().model?shortModel(current()?.title||c.drawing().model!):tr("跟随主模型","Follow working model");
  function choose(model?:string,level=effort()) {
    const info=modelFor({harness:"codex",model:model||c.config().model},c.catalog());
    const levels=info?.levels||[];
    if(levels.length&&!levels.includes(level))level=levels.includes("low")?"low":info?.defaultEffort||levels[0];
    c.setDrawing(model,level);
    p.focus();
  }
  const rows=computed<MenuRow[]>(()=>{
    const choices=(c.catalog().codex||[]).filter(m=>m.id!=="default");
    const levels=current()?.levels||[];
    const source=v2AgentSourceBadge("codex");
    return [
      {id:"drawing-follow",label:tr("跟随主模型","Follow working model"),selected:!c.drawing().model,
        detail:tr("按本轮实际使用的 Codex 模型绘图","Use the Codex model selected for the run"),action:()=>choose()},
      ...choices.map(m=>({id:"drawing-model-"+m.id,label:m.title,hint:source.name,selected:m.id===c.drawing().model,action:()=>choose(m.id)})),
      ...(!choices.length?[{id:"drawing-refresh",label:c.loading()?tr("正在加载…","Loading…"):tr("刷新 Codex 模型","Refresh Codex models"),
        disabled:c.loading(),action:()=>void c.loadModels("codex",true),stay:true}]:[]),
      {id:"drawing-effort",divider:true,label:tr("绘图推理强度","Drawing effort"),hint:levelName(effort()),disabled:!levels.length,
        children:levels.map(level=>({id:"drawing-effort-"+level,label:levelName(level),selected:effort()===level,
          action:()=>choose(c.drawing().model,level)}))},
    ];
  });
  return <View>
    <ActionButton ref={menu.ref} variant="ghost" size="sm" testID="drawing-model"
      accessibilityLabel={tr("绘图模型","Drawing model")+" · "+name()+" · "+levelName(effort())}
      tooltip={tr("单个 Codex 执行时使用独立的绘图模型，消耗额外额度。更改在下次启动绘图时生效。","Single Codex runs use a separate drawing agent and extra quota. Changes apply the next time drawing starts.")}
      onPress={()=>{void c.loadModels("codex");menu.toggle()}} expanded={menu.open()}
      style={[actionLayout.row,{...row,height:26,paddingHorizontal:7,gap:5}]}>
      <Icon name="square_pen" size={13.5}/>
      <Text style={{...text(12,500,t().copy),numberOfLines:1,maxWidth:c.chatWidth()<620?126:220}}>{tr("绘图 · ","Draw · ")+name()+" · "+levelName(effort())}</Text>
      <Icon name="chevron_down" size={11}/>
    </ActionButton>
    <If when={menu.open()}>
      <NavigationMenu trigger={menu} placement="top" width={312} title={tr("Codex 绘图模型 · 额外消耗额度","Codex drawing model · Uses extra quota")} items={rows()}/>
    </If>
  </View>;
}

// Both composer buttons own the same overlay. Hover changes only this local
// preview. Never change the send target, permissions or draft on pointer travel.
export function composerPicker(c:Client,focus:()=>void,stageActive?:()=>boolean){
  const onStage=()=>!!stageActive?.();
  const open=c.modelOpen,origin=signal<Trigger>("models"),pane=signal<Pane>("models");
  const multiple=signal(false),adding=signal(false),pendingTeam=signal(false);
  const picked=signal<Instance[]>([]),member=signal(0),over=signal(-1);
  const mode=signal(c.mode());
  const modeChanged=()=>multiple()&&picked().length>1&&mode()!==c.mode();
  const harness=signal(""),preview=signal<string|null>(null),scope=signal<string|null>(null);
  const searching=signal(false),query=signal(""),needle=computed(()=>query().trim().toLowerCase());
  const hovered=signal<Trigger|null>(null),keyboard=signal(false);
  let pickerRef!:ViewRef,panelRef:ViewRef|undefined,highlightRef:ViewRef|undefined;
  let triggerRect:{x:number;y:number;w:number;h:number}|null=null;
  const modelLeft=signal(0);
  const collapsing=linkedSignal(()=>{open();return false});
  let collapseTimer:number|undefined;
  let enter:number|undefined,leave:number|undefined,move:number|undefined;
  let session="";
  const pinned=signal(false);
  // Hover previews leave the adjacent trigger reachable. Once editing, the
  // outside click belongs to the picker, even when it's over Send.
  const shielded=()=>pinned()||pendingTeam()||modeChanged();
  const wide=()=>origin()==="target"||multiple();
  const active=()=>picked()[member()];
  const current=computed<Instance>(()=>{
    if(adding())return c.newRecipient(harness());
    if(multiple()&&active())return active();
    const h=harness()||c.target();
    return h===c.target()&&!c.multi()?{harness:h,access:c.access(),...c.config()}:c.newRecipient(h);
  });
  const h=()=>current().harness;
  const rows=computed(()=>[{id:"",title:tr("默认","Default")},...c.catalog()[h()]||[]]
    .filter(m=>(m.title+" "+(m.id||"default")).toLowerCase().includes(needle())));
  const model=()=>{
    const id=preview()??current().model;
    if(needle()&&!rows().some(v=>v.id===id))return rows()[0]?.id||"";
    return id;
  };
  const selected=computed(()=>modelFor({...current(),model:model()},c.catalog()));
  const bulk=()=>pane()==="bulk";
  const choosingMode=()=>pane()==="mode";
  const supported=(p:Instance)=>modelFor(p,c.catalog())?.levels||[];
  const keys=computed(()=>{
    const found=new Set(picked().flatMap(m=>supported(m)));
    return [...effortOrder.filter(k=>found.has(k)),...[...found].filter(k=>!effortOrder.includes(k))];
  });
  const levels=computed(()=>bulk()?keys():selected()?.levels||[]);
  const hasLevel=()=>bulk()||!!rows().length&&levels().length>0;
  const recipients=computed(()=>c.recipients());
  const memberName=(x:Instance,i:number)=>{
    const same=picked().filter(v=>v.harness===x.harness);
    return nameOf(x.harness)+(same.length>1?" "+picked().slice(0,i+1).filter(v=>v.harness===x.harness).length:"");
  };
  const description=(x:Instance,i:number)=>[memberName(x,i),modelSummary([x],c.catalog()),c.cwd()?accessName[x.access]:""].filter(Boolean).join(" · ");
  const allNames=()=>recipients().map(description).join("\n");
  const teamTitle=computed(()=>{
    if(c.inDiscussion())return tr("插话","Interject");
    const members=c.team();
    const ids=[...new Set(members.map(m=>m.harness))];
    if(c.chatWidth()<510)return tr(members.length+" 个执行者",members.length+" agents");
    const names=ids.slice(0,2).map(id=>{
      const count=members.filter(m=>m.harness===id).length;
      return nameOf(id).replace(" Code","")+(count>1?" × "+count:"")
    });
    return names.join("、")+(ids.length>2?tr(" 等 "+members.length+" 个"," +"+(members.length-2)):"")
  });
  const title=computed(()=>modelSummary(recipients(),c.catalog()," "));
  // Reserve the duplicate/remove column without squeezing the model list.
  const width=()=>Math.min(windowSize().width-28,multiple()?508:472);
  const railWidth=()=>Math.round(width()*(multiple()?.39:.34));
  const rightWidth=()=>width()-railWidth();
  const height=()=>Math.min(224,windowSize().height-52);
  // Keep the right edge fixed. The shell and the clipped rail grow by the
  // same amount, so neither the model list nor the effort column moves.
  function switchTrigger(from:Trigger){
    const animate=!multiple()&&origin()!==from&&!reduceMotion();
    clearTimeout(collapseTimer);
    if(animate){
      panelRef?.animateLayout(reveal);
      highlightRef?.animateLayout(reveal);
    }
    collapsing.set(animate&&from==="models");
    if(collapsing())collapseTimer=setTimeout(()=>collapsing.set(false),revealDuration);
    origin.set(from);
  }
  function syncTriggerRect(){
    void pickerRef?.measure().then(m=>{
      triggerRect=m?{x:m.pagePosition.x,y:m.pagePosition.y,w:m.bounds.size.width,h:m.bounds.size.height}:null;
    }).catch(()=>{triggerRect=null});
  }
  function onShieldMove(e:MouseEvent){
    if(!open()||!triggerRect)return;
    const {x,y}=e.pagePosition;
    const hit=x>=triggerRect.x&&x<=triggerRect.x+triggerRect.w&&y>=triggerRect.y&&y<=triggerRect.y+triggerRect.h;
    if(!hit)return;
    clearTimeout(leave);
    const overTarget=x<triggerRect.x+modelLeft();
    if(overTarget){
      if(hovered()!=="target")hovered.set("target");
      if(!wide())switchTrigger("target");
    }else{
      if(hovered()!=="models")hovered.set("models");
      if(wide()&&!multiple()&&!choosingMode())switchTrigger("models");
    }
  }

  function clearTimers(){clearTimeout(enter);clearTimeout(leave);clearTimeout(move)}
  function clearSearch(){searching.set(false);query.set("")}
  function resetPreview(next:Pane="models"){
    clearTimeout(move);pane.set(next);preview.set(null);scope.set(null);clearSearch();
  }
  function begin(from:Trigger){
    session=c.importScope();origin.set(from);multiple.set(c.multi());picked.set(c.recipients());mode.set(c.mode());
    member.set(c.index());over.set(-1);harness.set(c.target());adding.set(false);pendingTeam.set(false);resetPreview();
  }
  // Removing the shield can re-enter a trigger under a stationary pointer.
  // Explicit clicks still work throughout the dismissal animation.
  let ignoreEnterUntil=0;
  function dismiss(restore=true){
    conflict.set(false);
    hovered.set(null);keyboard.set(false);triggerRect=null;
    ignoreEnterUntil=Date.now()+design.motion.sheet;
    clearTimers();fadeOut();open.set(false);session="";
    if(restore)focus();
  }
  function show(from:Trigger,click=false){
    clearTimers();
    if(c.pending()||!c.ready())return;
    if(open()&&session===c.importScope()&&origin()===from){
      if(click){if(pinned())finish();else pinned.set(true)}
      return;
    }
    if(!open()){
      pinned.set(click);keyboard.set(false);begin(from);open.set(true);syncTriggerRect();
      for(const v of picked())void c.loadModels(v.harness);
    }else{
      if(click)pinned.set(true);
      switchTrigger(from);
      if(!multiple()&&from==="models"){harness.set(c.target());resetPreview()}
    }
  }
  function hover(from:Trigger){
    clearTimers();
    if(hovered()!==from&&!open()&&!reduceMotion())highlightRef?.animateLayout(reveal);
    hovered.set(from);
    if(open()){
      if(from==="target"&&!wide()){
        switchTrigger("target");
        return;
      }
      if(from==="models"&&wide()&&!multiple()){
        enter=setTimeout(()=>show("models"),120);
      }
      return;
    }
    const settling=Math.max(0,ignoreEnterUntil-Date.now());
    // A keyboard selection can expose its own trigger under an unmoved
    // pointer. Ignore this synthetic re-entry, but keep the adjacent control
    // available immediately and never delay an explicit press.
    if(settling&&from===origin())return;
    enter=setTimeout(()=>show(from),120+settling);
  }
  function away(){
    clearTimers();
    hovered.set(null);
    if(!shielded())leave=setTimeout(()=>dismiss(false),300);
  }
  // A short dwell lets the pointer cross intervening rows on its way right.
  function afterMove(action:()=>void){
    clearTimeout(move);
    move=setTimeout(()=>{if(open())action()},65);
  }
  effect(()=>{
    const id=c.importScope(),visible=open();
    if(!visible){clearTimers();clearTimeout(collapseTimer);session="";triggerRect=null;return}
    if(!session)queueMicrotask(()=>{if(open()){pinned.set(true);keyboard.set(true);begin("models");syncTriggerRect()}});
    else if(session!==id)queueMicrotask(()=>{if(open())dismiss(false)});
  });
  cleanup(()=>{clearTimers();clearTimeout(collapseTimer)});

  const refs=new Map<string,ViewRef>();
  let cursor="";
  const targetKey=()=>multiple()&&!adding()?"recipient-"+member():"pick-"+h();
  const modelKey=()=>"model-"+model();
  function focusRow(id:string){
    const ref=refs.get(id);
    if(!ref)return;
    clearTimeout(move);cursor=id;
    ref.focus();ref.reveal({vertical:"nearest",animated:false});
  }
  function step(delta:number){
    const ids=cursor.startsWith("effort-")?["",...levels()].map(v=>"effort-"+v):
      cursor.startsWith("model-")?rows().map(v=>"model-"+v.id):
      multiple()&&!adding()?picked().map((_,i)=>"recipient-"+i):
      (adding()?c.agents().filter(id=>!c.unavailable(id)):c.choices()).map(id=>"pick-"+id);
    if(!ids.length)return;
    const i=ids.indexOf(cursor);
    focusRow(ids[i<0?(delta>0?0:ids.length-1):(i+delta+ids.length)%ids.length]);
  }
  effect(()=>{
    if(!open()){refs.clear();cursor="";return}
    if(!shielded()||searching()||pane()!=="models")return;
    cursor=untracked(()=>origin()==="target"||adding()?targetKey():modelKey());
    const frame=keyboard()?requestAnimationFrame(()=>focusRow(cursor)):undefined;
    const release=keymap.bind({
      up:()=>step(-1),down:()=>step(1),
      left:()=>{if(cursor.startsWith("effort-"))focusRow(modelKey());else if(wide())focusRow(targetKey())},
      right:()=>{
        if(cursor.startsWith("model-")){if(hasLevel())focusRow("effort-")}
        else if(!cursor.startsWith("effort-")&&h()&&h()!=="auto")focusRow(modelKey());
      }
    },{when:"always",forFocus:true});
    return ()=>{if(frame!==undefined)cancelAnimationFrame(frame);release()};
  });

  function inspect(id:string){
    if(pane()==="models"&&harness()===id)return;
    resetPreview();harness.set(id);
    void c.loadModels(id);
  }
  function inspectMember(i:number){
    if(!picked()[i])return;
    if(i!==member()||pane()!=="models"){resetPreview();member.set(i)}
    void c.loadModels(picked()[i].harness);
  }
  function inspectModel(id:string){
    preview.set(id);
  }
  function selectTarget(id:string){
    if(c.pending()||session!==c.importScope())return;
    c.explicit.set(true);
    if(c.multi()&&picked().some(x=>x.harness===id))c.applyRecipients([picked().find(x=>x.harness===id)!]);
    else if(c.target()!==id||c.multi())c.select(id);
    dismiss();
  }
  const conflict=signal(false);
  function toggleTeam(){
    if(!multiple()&&(c.policy()||c.staging()||c.choice().plan||c.planning())){
      pinned.set(true);conflict.set(true);return
    }
    resetPreview();adding.set(false);over.set(-1);origin.set("target");
    multiple.set(!multiple());pendingTeam.set(false);member.set(c.index());harness.set(c.target());
    picked.set(c.recipients());mode.set(c.mode());
    if(multiple()&&!picked().length)startAdding();
  }
  function startAdding(){
    resetPreview();harness.set("");adding.set(true);
  }
  function stage(list:Instance[],at:number){
    picked.set(list);member.set(Math.max(0,Math.min(list.length-1,at)));over.set(-1);
    pendingTeam.set(true);adding.set(false);resetPreview();
    if(active())void c.loadModels(active().harness);
  }
  function add(x:Instance){
    if(picked().length<4&&!c.unavailable(x.harness))stage([...picked(),x],picked().length);
  }
  function remove(i:number){
    stage(picked().filter((_,j)=>j!==i),member()-(i<member()?1:0));
  }
  function finish(restore=true){
    if(session===c.importScope()&&!c.pending())batch(()=>{
      if(pendingTeam()){
        if(picked().length)c.applyRecipients(picked());
        else c.select("auto");
      }
      if(modeChanged()&&!c.inDiscussion())c.mode.set(mode());
    });
    dismiss(restore);
  }
  function commit(id:string,level:string){
    if(c.pending()||session!==c.importScope())return;
    const m=modelFor({harness:h(),model:id},c.catalog());
    if(level&&!m?.levels.includes(level))return;
    if(adding()){add({...c.newRecipient(h()),model:id,effort:level});return}
    if(multiple()){
      if(!active())return;
      const i=member();
      picked.set(picked().map((v,j)=>i===j?{...v,model:id,effort:level}:v));
      if(!pendingTeam()&&c.multi()){c.configureAt(i,id,level);c.editInstance(i)}
      else pendingTeam.set(true);
      preview.set(null);clearSearch();return;
    }
    batch(()=>{
      c.explicit.set(true);
      if(c.multi()||h()!==c.target())c.select(h());
      c.configure(id,level);
    });
    dismiss();
  }
  function chooseModel(id:string){
    clearTimeout(move);
    const m=modelFor({harness:h(),model:id},c.catalog());
    // Click-first selection: clicking any model commits immediately using current/default effort.
    // Hovering or moving right into the Effort column still allows picking a specific effort level.
    const preserved=m?.levels.includes(current().effort)?current().effort:(m?.defaultEffort||"");
    commit(id,m?.levels.length?preserved:"");
  }
  function chooseLevel(level:string){
    if(c.pending()||session!==c.importScope())return;
    if(!bulk()){commit(model(),level);return}
    const result=groupTune(picked(),level,c.catalog());
    if(!pendingTeam()&&c.multi())c.allEfforts(level);
    else pendingTeam.set(true);
    picked.set(result.members);scope.set(null);
  }
  function search(){
    clearTimeout(leave);pinned.set(true);searching.set(true);query.set("");
  }
  function cancel(){
    if(searching()){clearSearch();return}
    if(adding()||bulk()){adding.set(false);resetPreview();return}
    dismiss();
  }

  function Picker(){
    return <View style={{...row,flexShrink:1,gap:4}}>
      <Triggers/>
    </View>
  }
  function Triggers(){
    const stage=()=>onStage();
    const expandLeft=()=>stage()?false:(open()?wide():hovered()==="target");
    const highlightOn=()=>open()||!!hovered();
    return <View ref={v=>pickerRef=v} onMouseLeave={away} style={{...row,flexShrink:1,gap:1}}>
      <If when={!stage()||(c.target()!=="auto"&&!c.multi())||c.multi()}>
        <View ref={v=>highlightRef=v} testID="picker-highlight" style={{position:"absolute",top:0,bottom:0,right:0,left:expandLeft()?0:modelLeft(),
          backgroundColor:t().hover,borderRadius:radii.button,pointerEvents:"none",opacity:highlightOn()?1:0,transitionProperty:"opacity",transitionDuration:reduceMotion()?0:110}}/>
      </If>
      <If when={!stage()}>
        <ActionButton variant="ghost" size="sm" class="hover:bg-transparent" testID="target" accessibilityLabel={tr("切换执行者","Switch Agent")}
          expanded={open()&&wide()} onMouseEnter={()=>hover("target")}
          onPress={()=>show("target",true)}
          style={{...row,flexShrink:1,maxWidth:c.chatWidth()<510?110:188,height:28,gap:5,paddingHorizontal:7,borderRadius:radii.button}}>
          <If when={c.multi()} else={
            <View style={{...row,flexShrink:1,gap:6}}>
              <Mark id={c.target()}/>
              <If when={c.chatWidth()>395||c.target()==="auto"}>
                <Text style={{...text(12.5,500,t().ink),flexShrink:1,numberOfLines:1}}>{nameOf(c.target())}</Text>
              </If>
            </View>
          }>
            <If when={c.chatWidth()>=518}>
              <Each of={[...new Set(c.team().map(x=>x.harness))]} key={id=>id}>{id=><Mark id={id()}/>}</Each>
            </If>
            <View testID="team-summary" style={{flexShrink:1}}><Text style={{...text(12.5,500,t().ink),numberOfLines:1}}>{teamTitle()}</Text></View>
          </If>
          <If when={c.target()==="auto"||c.multi()}><Icon name="chevron_down" size={11} color={t().muted}/></If>
        </ActionButton>
        <If when={c.target()!=="auto"}>
          <View style={{width:1,height:11,flexShrink:0,rotate:21,backgroundColor:t().muted,opacity:highlightOn()&&expandLeft()?.18:.28,
            transitionProperty:"opacity",transitionDuration:reduceMotion()?0:revealDuration}}/>
        </If>
      </If>
      <If when={stage()&&c.multi()}>
        <ActionButton variant="ghost" size="sm" testID="stage-collab-mode"
          accessibilityLabel={c.mode()==="talk"?tr("切换为并行方案对比","Switch to Parallel Compare"):tr("切换为多模型讨论","Switch to Multi-Agent Discuss")}
          tooltip={tr("点击在「并行对比」与「多模型讨论」间切换","Click to toggle between Parallel Compare and Multi-Agent Discuss")}
          onPress={()=>c.mode.set(c.mode()==="talk"?"compare":"talk")}
          style={[actionLayout.row,{...row,height:28,paddingHorizontal:8,gap:5,borderRadius:radii.button,backgroundColor:t().primarySubtle,borderWidth:1,borderColor:t().primaryBorder}]}
          hoverStyle={{backgroundColor:t().faint}}>
          <Icon name={c.mode()==="talk"?"corner_down_right":"file_diff"} size={12} color={t().primary}/>
          <Text style={text(12,560,t().primary)}>{c.mode()==="talk"?tr("多模型讨论","Discuss"):tr("并行对比","Compare")}</Text>
        </ActionButton>
        <View style={{width:1,height:11,flexShrink:0,rotate:21,backgroundColor:t().muted,opacity:0.24,marginHorizontal:3}}/>
      </If>
      <Models/>
    </View>
  }
  function Models(){
    const revealW=22;
    const stage=()=>onStage();
    const modelLabel=()=>{
      if(stage()&&c.multi())return tr(`${c.team().length} 席模型配置`,`${c.team().length} seats · Models`);
      return !c.showModel()?tr("模型","Model"):title();
    };
    return <View onLayout={e=>modelLeft.set(e.bounds.origin.x)} style={{flexShrink:1,minWidth:44}}>
      <If when={c.target()==="auto"&&!c.multi()}>
        <If when={stage()} else={<Text style={{...muted(12),paddingHorizontal:4}}>{tr("跟随路由","Auto-routed")}</Text>}>
          <ActionButton variant="ghost" size="sm" testID="stage-auto-hint"
            tooltip={tr("根据任务类型自动路由，点击调整自动路由规则","Auto-routed by task intent — click to configure routing rules")}
            onPress={()=>c.openSettings("自动路由")}
            style={[actionLayout.row,{...row,height:28,paddingHorizontal:7,gap:5,borderRadius:radii.button}]}
            hoverStyle={{backgroundColor:t().hover}}>
            <Icon name="sparkles" size={12} color={t().primary}/>
            <Text style={text(12,480,t().muted)}>
              {c.route()?tr(`自动路由 → ${nameOf(c.route()!.id)}`,`Auto → ${nameOf(c.route()!.id)}`):tr("自动路由 · 按任务分配","Auto-routed by task")}
            </Text>
          </ActionButton>
        </If>
      </If>
      <ActionButton variant="ghost" size="sm" class="hover:bg-transparent" testID="models" accessibilityLabel={tr("选择模型与推理强度 · ","Select model & effort · ")+title()} tooltip={allNames()} onMouseEnter={()=>hover("models")}
        onPress={()=>show("models",true)} expanded={open()&&(!wide()||multiple())}
        style={[actionLayout.row, {...row,display:c.target()==="auto"&&!c.multi()?"none":"flex",paddingHorizontal:7,gap:4,height:28,borderRadius:radii.button}]}>
        <Text style={{...text(12.5,460,open()||hovered()==="models"?t().ink:t().copy),flexShrink:1,numberOfLines:1}}>{modelLabel()}</Text>
        <Icon name="chevron_down" size={11} color={open()||hovered()==="models"?t().ink:t().muted}/>
      </ActionButton>
      <If when={open()}>
        <If when={shielded()}><SheetShield close={()=>finish()} onMouseMove={onShieldMove}/></If>
        <Overlay anchor={pickerRef} align="start" placement={c.sid()?"top":"bottom"} offset={6} margin={10}
          onCancel={cancel} onPressOutside={()=>{if(!shielded())finish(false)}}
          style={{width:width()+revealW,height:height(),flexDirection:"row",justifyContent:"flex-end",alignItems:"stretch",pointerEvents:"box-none"}}>
          <If when={!wide()&&!multiple()&&!collapsing()}>
            <View style={{width:revealW,justifyContent:"center",alignItems:"flex-end",paddingRight:4,pointerEvents:"box-none"}}>
              <View testID="reveal-harnesses" accessibilityLabel={tr("展开执行者列表","Show agent list")}
                macos={{backdrop:{material:"popover",blending:"withinWindow"}}}
                onMouseEnter={()=>{clearTimeout(leave);if(open()&&!wide())switchTrigger("target")}}
                style={{...center,width:18,height:52,borderRadius:radii.round,
                  backgroundColor:dark()?t().raised+"d8":t().raised+"ec",
                  backdropFilter:"blur(18px)",borderWidth:1,borderColor:t().border,boxShadow:t().shadow}}
                hoverStyle={{backgroundColor:t().hover}}>
                <Icon name="chevron_left" size={11} color={t().muted}/>
              </View>
            </View>
          </If>
          <View ref={v=>panelRef=v} testID="model-picker"
            macos={{backdrop:{material:"popover",blending:"withinWindow"}}}
            onMouseEnter={()=>clearTimeout(leave)} onMouseLeave={away}
            style={{width:wide()?width():rightWidth(),height:"100%",padding:0,borderRadius:14,overflow:"hidden",flexDirection:"row",
              backgroundColor:dark()?t().raised+"e6":t().raised+"f2",
              backdropFilter:"blur(26px)",borderWidth:1,borderColor:t().border,boxShadow:t().popoverShadow}}>
            <View accessibilityElementsHidden={!wide()} style={{width:wide()?railWidth():0,overflow:"hidden",flexShrink:0,
              pointerEvents:wide()?"auto":"none",opacity:wide()?1:0,transitionProperty:"opacity",transitionDuration:reduceMotion()?0:110}}>
              <If when={wide()||collapsing()}><HarnessList/></If>
            </View>
            <View style={{width:rightWidth(),flexShrink:0,flexDirection:"row"}}>
              <If when={choosingMode()} else={
                <If when={(adding()?!h():multiple()&&!active())||h()==="auto"} else={
                  <View style={{flex:1,flexDirection:"row"}}>
                    <If when={bulk()} else={<ModelList/>}><TeamSummary/></If>
                    <If when={hasLevel()}><Levels/></If>
                  </View>
                }>
                  <View style={{...center,flex:1}}>
                    <Text style={muted(12)}>{h()==="auto"&&!multiple()?tr("跟随自动路由","Follows auto-routing"):tr("选择执行者","Choose an agent")}</Text>
                  </View>
                </If>
              }>
                <ModeList/>
              </If>
            </View>
          </View>
        </Overlay>
      </If>
    </View>
  }

  function HarnessList(){
    const full=()=>picked().length>=4;
    const showBulk=()=>resetPreview("bulk");
    const showMode=()=>resetPreview("mode");
    const back=()=>{adding.set(false);resetPreview()};
    return <View style={{width:railWidth(),flex:1,backgroundColor:dark()?t().fill+"b8":t().side,padding:4,borderRightWidth:1,borderColor:t().line}}>
      <If when={conflict()}>
        <View style={{gap:6,padding:6}}>
          <Text style={muted(12)}>{tr("草稿已保留。多选需退出","Draft preserved. Multi-select requires exiting ")}{c.choice().plan?tr("计划模式","Plan Mode"):c.staging()?tr("消息安排","Queue Mode"):c.planning()?tr("拟图","Workflow Plan"):tr("本次运行设置","Run Policy")}{tr("。",".")}</Text>
          <View style={{...row,gap:4}}>
            <Button id="switch-multi" label={tr("退出并多选","Exit & Multi-Select")} action={()=>{
              if(c.pending())return;
              if(c.choice().plan)c.togglePlan();
              c.clearPolicy();c.staging.set(false);c.wf.intent.set(-2);conflict.set(false);toggleTeam()
            }}/>
            <Button label={tr("取消","Cancel")} action={()=>conflict.set(false)}/>
          </View>
        </View>
      </If>
      <If when={adding()} else={
        <View style={{...header,paddingRight:2}}>
          <Text style={{...muted(11,500),flex:1}}>{tr("执行者","Agent")}</Text>
          <ActionButton variant="ghost" size="sm" focusable={keyboard()} testID="toggle-multi" accessibilityLabel={multiple()?tr("单选","Single"):tr("多选","Multi")} onPress={toggleTeam} selected={multiple()}
            style={[actionLayout.square, {...row,...center,minHeight:0,height:20,paddingHorizontal:7,paddingVertical:0,gap:3,borderRadius:radii.round,borderWidth:1,
              borderColor:multiple()?t().primary+"55":t().border,backgroundColor:multiple()?t().faint:t().raised}]}
            hoverStyle={{backgroundColor:multiple()?t().faint:t().hover,borderColor:t().primary+"44"}}>
            <If when={multiple()}><Icon name="check" color={t().primary} size={10}/></If>
            <Text style={{...text(10.5,500,multiple()?t().primary:t().copy),lineHeight:13}}>{tr("多选","Multi")}</Text>
          </ActionButton>
        </View>
      }>
        <ActionButton variant="ghost" size="sm" focusable={keyboard()} testID="back-recipients" onPress={back}
      style={[actionLayout.row, header]}><Icon name="chevron_left" size={13}/><Text style={text(12,500)}>{tr("添加执行者","Add Agent")}</Text></ActionButton>
      </If>
      <If when={!multiple()||adding()} else={
        <Scroll style={{flex:1}} contentStyle={{gap:1}}>
          <Each of={picked()} key="index">{(m,i)=>
            <View style={{...row,height:27,borderRadius:radii.inner,backgroundColor:pane()==="models"&&i()===member()?t().raised:undefined}}
              onMouseEnter={()=>{over.set(i());afterMove(()=>inspectMember(i()))}} onMouseLeave={()=>{over.set(-1);clearTimeout(move)}}
              hoverStyle={{backgroundColor:pane()==="models"&&i()===member()?t().raised:t().hover}}>
              <ActionButton variant="ghost" size="sm" focusable={keyboard()} ref={v=>refs.set("recipient-"+i(),v)} testID={"recipient-"+i()} accessibilityLabel={description(m(),i())} tooltip={description(m(),i())} onFocus={()=>{cursor="recipient-"+i();inspectMember(i())}} onPress={()=>{inspectMember(i());if(!pendingTeam()&&c.multi())c.editInstance(i())}}
      style={[actionLayout.row, {...row,gap:6,flex:1,paddingLeft:6,height:26}]}>
                <Mark id={m().harness}/><Text style={{...text(12,460,t().ink),...oneLine}}>{memberName(m(),i())}</Text>
              </ActionButton>
              <View style={{...row,marginRight:2,opacity:over()===i()?1:0}}>
                <If when={!full()}>
                  <ActionButton variant="ghost" size="sm" focusable={keyboard()} testID={"duplicate-"+i()} accessibilityLabel={tr("复制 ","Duplicate ")+memberName(m(),i())} onFocus={()=>over.set(i())} onPress={()=>add({...m()})}
      style={[actionLayout.square, quiet]}><Icon name="copy" size={11}/></ActionButton>
                </If>
                <ActionButton variant="ghost" size="sm" focusable={keyboard()} testID={"remove-"+i()} accessibilityLabel={tr("移除 ","Remove ")+memberName(m(),i())} onFocus={()=>over.set(i())} onPress={()=>remove(i())}
      style={[actionLayout.square, {...quiet}]}><Icon name="x" size={11}/></ActionButton>
              </View>
            </View>
          }</Each>
          <If when={!full()}>
            <ActionButton variant="ghost" size="sm" focusable={keyboard()} testID="add-recipient" onPress={startAdding}
      style={[actionLayout.row, cell]}>
              <Icon name="plus" size={13}/><Text style={muted(12)}>{tr("添加执行者","Add Agent")}</Text>
            </ActionButton>
          </If>
        </Scroll>
      }>
        <Scroll style={{flex:1}} contentStyle={{gap:1}}>
          <Each of={c.agents()} key={id=>id}>{id=>{
            const activeAgent=()=>h()===id();
            const source=()=>{c.data();return v2AgentSourceBadge(id());};
            return <ActionButton variant="ghost" size="sm" focusable={keyboard()} ref={v=>refs.set("pick-"+id(),v)} testID={(adding()?"add-":"pick-")+id()} accessibilityLabel={nameOf(id())} tooltip={c.unavailable(id())||tr("点击切换，按住 Shift 点击可多选对比","Click to switch · Shift+Click to multi-select Compare")} disabled={adding()&&!!c.unavailable(id())} onMouseEnter={()=>afterMove(()=>inspect(id()))} onMouseLeave={()=>clearTimeout(move)} onFocus={()=>{cursor="pick-"+id();inspect(id())}}
              onPress={(e)=>{
                const multiMod=Boolean(e.modifiers?.shift||e.modifiers?.platform);
                if(adding()){add(c.newRecipient(id()));}
                else if(multiMod&&!c.unavailable(id())){
                  c.toggleStageMember(id());
                  dismiss();
                }else{selectTarget(id());}
              }}
              style={[actionLayout.row, {...cell,opacity:c.unavailable(id())?0.5:1,backgroundColor:activeAgent()?t().raised:undefined}]}
              hoverStyle={{backgroundColor:activeAgent()?t().raised:t().hover}}>
              <Mark id={id()}/><Text style={{...text(12,460,t().ink),...oneLine}}>{nameOf(id())}</Text>
              <If when={!c.unavailable(id())}>
                <Text style={{...text(10,500,source().mode==="gateway"?t().primary:t().muted),maxWidth:54,numberOfLines:1,flexShrink:0}}>
                  {source().mode==="gateway"?(source().name||tr("网关","GW")):tr("官方","Official")}
                </Text>
              </If>
              <If when={activeAgent()}><Icon name="chevron_right" size={11} color={t().muted}/></If>
            </ActionButton>;
          }}</Each>
        </Scroll>
      </If>
      <If when={!adding()}>
        <View style={{borderTopWidth:1,borderColor:t().line,paddingTop:3,marginTop:3,gap:1}}>
          <If when={!multiple()} else={
            <View style={{gap:1}}>
              <If when={!c.inDiscussion()}>
                <ActionButton variant="ghost" size="sm" focusable={keyboard()} testID="team-mode" onMouseEnter={()=>afterMove(showMode)} onMouseLeave={()=>clearTimeout(move)} onFocus={showMode}
                  onPress={showMode} expanded={choosingMode()}
                  style={[actionLayout.row, {...cell,backgroundColor:choosingMode()?t().raised:undefined}]}
                  hoverStyle={{backgroundColor:choosingMode()?t().raised:t().hover}}>
                  <Text style={{...text(12,460,t().ink),...oneLine}}>{tr("模式","Mode")}</Text>
                  <Text style={muted(11.5)}>{mode()==="talk"?tr("讨论","Discuss"):tr("并行","Parallel")}</Text><Icon name="chevron_right" size={11} color={t().muted}/>
                </ActionButton>
              </If>
              <ActionButton variant="ghost" size="sm" focusable={keyboard()} testID="uniform" disabled={!keys().length} onMouseEnter={()=>{if(keys().length)afterMove(showBulk)}} onMouseLeave={()=>clearTimeout(move)} onFocus={showBulk}
                onPress={showBulk}
                style={[actionLayout.row, {...cell,opacity:keys().length?1:.5,backgroundColor:bulk()?t().raised:undefined}]}
                hoverStyle={{backgroundColor:bulk()?t().raised:t().hover}}>
                <Text style={{...text(12,460,t().ink),...oneLine}}>{tr("统一强度","Set All Effort")}</Text><Icon name="chevron_right" size={11} color={t().muted}/>
              </ActionButton>
            </View>
          }>
            <ActionButton variant="ghost" size="sm" focusable={keyboard()} ref={v=>refs.set("pick-auto",v)} testID="pick-auto" onFocus={()=>{cursor="pick-auto";inspect("auto")}} onMouseEnter={()=>afterMove(()=>inspect("auto"))} onMouseLeave={()=>clearTimeout(move)} onPress={()=>selectTarget("auto")}
              style={[actionLayout.row, {...cell,backgroundColor:h()==="auto"?t().raised:undefined}]}
              hoverStyle={{backgroundColor:h()==="auto"?t().raised:t().hover}}>
              <Mark id="auto"/><Text style={text(12,460,t().ink)}>{tr("自动","Auto")}</Text>
            </ActionButton>
          </If>
        </View>
      </If>
    </View>
  }

  function ModeList(){
    return <View style={{flex:1,padding:4}}>
      <View style={header}><Text style={muted(11,500)}>{tr("协作模式","Collaboration Mode")}</Text></View>
      <View style={{gap:2}}>
        <Each of={modes} key={m=>m.id}>{m=>
          <ActionButton variant="ghost" size="sm" focusable={keyboard()} testID={"mode-"+m().id} accessibilityLabel={m().label()} accessibilityHint={m().hint()} onPress={()=>mode.set(m().id)} selected={mode()===m().id}
            style={[actionLayout.row, {...cell,height:46,borderRadius:radii.field,backgroundColor:mode()===m().id?t().hover:undefined}]}
            hoverStyle={{backgroundColor:t().hover}}>
            <View style={{flex:1,gap:2}}>
              <Text style={text(12,500,t().ink)}>{m().label()}</Text>
              <Text style={muted(11)}>{m().hint()}</Text>
            </View>
            <If when={mode()===m().id}><Icon name="check" color={t().primary} size={13}/></If>
          </ActionButton>
        }</Each>
      </View>
    </View>
  }

  function SearchHeader(p:{label:string;submit:()=>void}){
    return <View style={{...header,paddingHorizontal:searching()?1:7}}>
      <If when={searching()} else={
        <View style={{...row,flex:1}}>
          <Text style={{...muted(11,500),flex:1}}>{p.label}</Text>
          <ActionButton variant="ghost" size="sm" focusable={false} testID="picker-search" accessibilityLabel={tr("搜索","Search ")+p.label} onPress={search}
            style={[actionLayout.square, {...quiet,minHeight:0}]}
            hoverStyle={{backgroundColor:t().hover}}><Icon name="search" size={13}/></ActionButton>
        </View>
      }>
        <View style={{...row,flex:1,height:24,paddingLeft:7,paddingRight:2,gap:5,borderRadius:radii.inner,backgroundColor:t().fill}}>
          <Icon name="search" size={12}/>
          <Input accessibilityLabel={tr("搜索","Search ")+p.label} cleanable={false} variant="unstyled" testID="picker-query" autoFocus autoCorrect={false} placeholder={tr("搜索","Search ")+p.label} value={query()}
            onChange={e=>query.set(e.value)} onSubmit={p.submit}
            style={searchText(22,12)}/>
          <ActionButton variant="ghost" size="sm" accessibilityLabel={query()?tr("清空","Clear"):tr("关闭搜索","Close Search")} onPress={()=>query()?query.set(""):clearSearch()}
      style={[actionLayout.square, quiet]}><Icon name="x" size={11}/></ActionButton>
        </View>
      </If>
    </View>
  }

  function ModelList(){
    const error=()=>c.catalogErrors()[h()];
    const submit=()=>{if(rows().length)chooseModel(model())};
    return <View style={{flex:1,padding:4}}>
      <SearchHeader label={tr("模型","Model")} submit={submit}/>
      <Scroll style={{flex:1}} contentStyle={{gap:1}}>
        <Each of={rows()} key={v=>v.id}>{m=>{
          const pickedModel=()=>current().model===m().id;
          return <ActionButton variant="ghost" size="sm" focusable={keyboard()} ref={v=>refs.set("model-"+m().id,v)} testID={"model-"+(m().id==="default"?"native-default":m().id||"default")} accessibilityLabel={m().title} onMouseEnter={()=>afterMove(()=>inspectModel(m().id))} onMouseLeave={()=>clearTimeout(move)} onFocus={()=>{cursor="model-"+m().id;inspectModel(m().id)}} onPress={()=>chooseModel(m().id)} selected={pickedModel()}
            style={[actionLayout.row, {...cell,backgroundColor:model()===m().id?t().hover:undefined}]}
            hoverStyle={{backgroundColor:t().hover}}>
            <Text style={{...text(12,460,t().ink),...oneLine}}>{singleLine(m().id==="default"&&/^Default/i.test(m().title)?tr("执行者推荐","Recommended"):m().id?m().title:tr("跟随本机配置","Local Default"))}</Text>
            <If when={pickedModel()}><Icon name="check" size={13} color={t().primary}/></If>
          </ActionButton>;
        }}</Each>
        <If when={!!error()}>
          <ActionButton variant="ghost" size="sm" focusable={keyboard()} testID="refresh-models" tooltip={error()} onPress={()=>void c.loadModels(h(),true)}
      style={[actionLayout.row, cell]}>
            <Icon name="rotate_ccw" size={12}/><Text style={muted(12)}>{tr("重新读取模型","Reload Models")}</Text>
          </ActionButton>
        </If>
        <If when={!error()&&(!rows().length||!c.catalog()[h()])}>
          <Text style={{...muted(11.5),padding:7}}>{c.unavailable(h())||(!c.catalog()[h()]?tr("正在读取模型…","Loading models…"):tr("没有匹配的模型","No matching models"))}</Text>
        </If>
      </Scroll>
    </View>
  }

  function Levels(){
    const checked=(level:string)=>{
      if(!bulk())return current().model===model()&&current().effort===level;
      return picked().filter(x=>supported(x).length).every(x=>x.effort===level);
    };
    const show=(level:string)=>{if(bulk())scope.set(level)};
    return <View style={{width:96,borderLeftWidth:1,borderColor:t().line,padding:4}}>
      <View style={header}><Text style={muted(11,500)}>{tr("推理强度","Effort")}</Text></View>
      <Scroll style={{flex:1}} contentStyle={{gap:1}}>
        <Each of={["",...levels()]} key={v=>v}>{level=>
          <ActionButton variant="ghost" size="sm" focusable={keyboard()} ref={v=>refs.set("effort-"+level(),v)} testID={(bulk()?"bulk-":"effort-")+(level()||"default")} accessibilityLabel={levelName(level())} onMouseEnter={()=>show(level())} onMouseLeave={()=>scope.set(null)} onFocus={()=>{cursor="effort-"+level();show(level())}} onBlur={()=>scope.set(null)} onPress={()=>chooseLevel(level())} selected={checked(level())}
            style={[actionLayout.row, {...cell,backgroundColor:checked(level())?t().hover:undefined}]}
            hoverStyle={{backgroundColor:t().hover}}>
            <Text style={{...text(12,460,t().ink),...oneLine}}>{levelName(level())}</Text>
            <If when={checked(level())}><Icon name="check" color={t().primary} size={13}/></If>
          </ActionButton>
        }</Each>
      </Scroll>
    </View>
  }

  function TeamSummary(){
    const result=computed(()=>scope()===null?{members:picked(),skipped:[] as string[]}:groupTune(picked(),scope()!,c.catalog()));
    return <View style={{flex:1,padding:4}}>
      <View style={header}><Text style={muted(11,500)}>{tr("模型","Model")}</Text></View>
      <Each of={result().members} key="index">{(m,i)=>
        <View style={{...cell,height:30,opacity:result().skipped.includes(letter(i()))?.48:1}}>
          <Mark id={m().harness}/><Text style={muted(11,500)}>{memberName(m(),i())}</Text>
          <Text style={{...text(12,460),...oneLine}}>{modelFor(m(),c.catalog())?.title||m().model||tr("默认","Default")}</Text>
          <Text style={text(11.5,480,m().effort!==picked()[i()]?.effort?t().primary:t().muted)}>
            {supported(m()).length?levelName(m().effort||modelFor(m(),c.catalog())?.defaultEffort||""):"–"}
          </Text>
        </View>
      }</Each>
    </View>
  }
  return Picker;
}
