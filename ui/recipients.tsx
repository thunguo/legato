import { radii, actionLayout, design } from "./design";
import { Button as ActionButton, Input } from "nsh-longbridge";

import { Button, quiet as reduceMotion, fadeOut, Icon, row, center, text, muted, dark, theme as t, singleLine } from "./common";
import { searchText } from "./formControls";
import { linkedSignal, View, Text, Scroll, Overlay, signal, computed, effect, cleanup, untracked, batch, windowSize, keymap, type MouseEvent, type ViewRef, type LayoutAnimationAnimation } from "nsh";

import { type Client, type Instance, type Profile, letter, nameOf, accessName } from "./client";
import { tr } from "./i18n/index.ts";

import { SheetShield } from "./surfaces";
import { AgentMark } from "./agentMark";
import { effortOrder, groupTune, levelName, modelFor, modelSummary } from "./workbench";

type Pane="models"|"profiles"|"bulk"|"mode";
type Trigger="target"|"models";

const cell={...row,height:26,paddingHorizontal:7,borderRadius:radii.inner,gap:6};
const header={...row,height:26,paddingHorizontal:7,gap:4};
const oneLine={flex:1,numberOfLines:1} as const;
const quiet={...center,width:22,height:22,borderRadius:radii.inner};
const revealDuration=165;
const reveal:LayoutAnimationAnimation={type:"bezier",duration:revealDuration,bezier:[.16,1,.3,1]};
const modes=[
  {id:"compare",label:"并行",hint:"执行者各自独立回答，可对比或融合结果。"},
  {id:"talk",label:"讨论",hint:"由首位执行者主持，执行者轮流发言，全程只读。"}
] as const;

function Mark(p:{id:string}){
  return <If when={p.id==="auto"} else={<AgentMark id={p.id} size={15}/>}>
    <Icon name="git_branch" size={15}/>
  </If>
}

// Both composer buttons own the same overlay. Hover changes only this local
// preview. Never change the send target, permissions or draft on pointer travel.
export function composerPicker(c:Client,focus:()=>void){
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
  const isProfile=()=>pane()==="profiles";
  const recipients=computed(()=>c.recipients());
  const memberName=(x:Instance,i:number)=>{
    const same=picked().filter(v=>v.harness===x.harness);
    return nameOf(x.harness)+(same.length>1?" "+picked().slice(0,i+1).filter(v=>v.harness===x.harness).length:"");
  };
  const description=(x:Instance,i:number)=>[memberName(x,i),x.profile,modelSummary([x],c.catalog()),c.cwd()?accessName[x.access]:""].filter(Boolean).join(" · ");
  const allNames=()=>recipients().map(description).join("\n");
  const teamTitle=computed(()=>{
    if(c.inDiscussion())return "插话";
    const members=c.team();
    const ids=[...new Set(members.map(m=>m.harness))];
    if(c.chatWidth()<510)return members.length+" 个执行者";
    const names=ids.slice(0,2).map(id=>{
      const count=members.filter(m=>m.harness===id).length;
      return nameOf(id).replace(" Code","")+(count>1?" × "+count:"")
    });
    return names.join("、")+(ids.length>2?" 等 "+members.length+" 个":"")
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
      if(wide()&&!multiple()&&!isProfile()&&!choosingMode())switchTrigger("models");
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
    if(!session)untracked(()=>{pinned.set(true);keyboard.set(true);begin("models");syncTriggerRect()});
    else if(session!==id)untracked(()=>dismiss(false));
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
    else if(c.target()!==id||c.multi()||c.profile())c.select(id);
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
  function chooseProfile(v:Profile){
    if(c.pending()||session!==c.importScope())return;
    if(adding())add({...c.newRecipient(v.target),profile:v.name,model:v.model||"",effort:v.effort||"",access:v.access==="full"?"ask":v.access});
    else{c.useProfile(v);dismiss()}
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
    // Models with effort levels are intermediate: hover previews levels, only clicking an effort commits.
    if(m?.levels.length)return;
    commit(id,"");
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
    if(adding()||isProfile()||bulk()){adding.set(false);resetPreview();return}
    dismiss();
  }

  function Picker(){
    return <View style={{...row,flexShrink:1,gap:4}}>
      <Triggers/>
      <If when={c.choice().plan}>
        <ActionButton variant="ghost" size="sm" testID="exit-plan" accessibilityLabel="退出计划模式" onPress={c.togglePlan}
      style={[actionLayout.row, {...row,paddingHorizontal:8,height:24,gap:3,borderRadius:radii.round,borderWidth:1,borderColor:t().primary+"33",backgroundColor:t().faint}]}>
          <Text style={text(11.5,520,t().primary)}>{c.chatWidth()>525?"计划 · 只读":"计划"}</Text><Icon name="x" color={t().primary} size={12}/>
        </ActionButton>
      </If>
    </View>
  }
  function Triggers(){
    const expandLeft=()=>open()?wide():hovered()==="target";
    const highlightOn=()=>open()||!!hovered();
    return <View ref={v=>pickerRef=v} onMouseLeave={away} style={{...row,flexShrink:1,gap:1}}>
      <View ref={v=>highlightRef=v} testID="picker-highlight" style={{position:"absolute",top:0,bottom:0,right:0,left:expandLeft()?0:modelLeft(),
        backgroundColor:t().hover,borderRadius:radii.button,pointerEvents:"none",opacity:highlightOn()?1:0,transitionProperty:"opacity",transitionDuration:reduceMotion()?0:110}}/>
      <ActionButton variant="ghost" size="sm" class="hover:bg-transparent" testID="target" accessibilityLabel="切换执行者"
        expanded={open()&&wide()} onMouseEnter={()=>hover("target")}
        onPress={e=>{if(e.pointerType!=="mouse")show("target",true)}}
        style={{...row,flexShrink:1,maxWidth:c.chatWidth()<510?110:188,height:28,gap:5,paddingHorizontal:7,borderRadius:radii.button}}>
        <If when={c.multi()} else={
          <View style={{...row,flexShrink:1,gap:6}}>
            <Mark id={c.target()}/>
            <If when={c.chatWidth()>395||c.target()==="auto"}>
              <Text style={{...text(12.5,500,t().ink),flexShrink:1,numberOfLines:1}}>{nameOf(c.target())}{c.profile()?" "+c.profile():""}</Text>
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
      <Models/>
    </View>
  }
  function Models(){
    const revealW=22;
    return <View onLayout={e=>modelLeft.set(e.bounds.origin.x)} style={{flexShrink:1,minWidth:44}}>
      <If when={c.target()==="auto"}><Text style={{...muted(12),paddingHorizontal:4}}>{tr("跟随路由","Auto-routed")}</Text></If>
      <ActionButton variant="ghost" size="sm" class="hover:bg-transparent" testID="models" accessibilityLabel={tr("选择模型与推理强度 · ","Select model & effort · ")+title()} tooltip={allNames()} onMouseEnter={()=>hover("models")}
        onPress={e=>{if(e.pointerType!=="mouse")show("models",true)}} expanded={open()&&(!wide()||multiple())}
        style={[actionLayout.row, {...row,display:c.target()==="auto"?"none":"flex",paddingHorizontal:7,gap:4,height:28,borderRadius:radii.button}]}>
        <Text style={{...text(12.5,450,open()||hovered()==="models"?t().ink:t().muted),flexShrink:1,numberOfLines:1}}>{!c.showModel()?tr("模型","Model"):title()}</Text>
        <Icon name="chevron_down" size={11} color={open()||hovered()==="models"?t().ink:t().muted}/>
      </ActionButton>
      <If when={open()}>
        <If when={shielded()}><SheetShield close={()=>finish()} onMouseMove={onShieldMove}/></If>
        <Overlay anchor={pickerRef} align="start" placement={c.sid()?"top":"bottom"} offset={6} margin={10}
          onCancel={cancel} onPressOutside={()=>{if(!shielded())finish(false)}}
          style={{width:width()+revealW,height:height(),flexDirection:"row",justifyContent:"flex-end",alignItems:"stretch",pointerEvents:"box-none"}}>
          <If when={!wide()&&!multiple()&&!collapsing()}>
            <View style={{width:revealW,justifyContent:"center",alignItems:"flex-end",paddingRight:4,pointerEvents:"box-none"}}>
              <View testID="reveal-harnesses" accessibilityLabel="展开执行者列表"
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
              <If when={isProfile()||choosingMode()} else={
                <If when={(adding()?!h():multiple()&&!active())||h()==="auto"} else={
                  <View style={{flex:1,flexDirection:"row"}}>
                    <If when={bulk()} else={<ModelList/>}><TeamSummary/></If>
                    <If when={hasLevel()}><Levels/></If>
                  </View>
                }>
                  <View style={{...center,flex:1}}>
                    <Text style={muted(12)}>{h()==="auto"&&!multiple()?"跟随自动路由":"选择执行者"}</Text>
                  </View>
                </If>
              }>
                <If when={choosingMode()} else={<Profiles/>}><ModeList/></If>
              </If>
            </View>
          </View>
        </Overlay>
      </If>
    </View>
  }

  function HarnessList(){
    const full=()=>picked().length>=4;
    const showProfiles=()=>{if(!isProfile())resetPreview("profiles")};
    const showBulk=()=>resetPreview("bulk");
    const showMode=()=>resetPreview("mode");
    const back=()=>{adding.set(false);resetPreview()};
    return <View style={{width:railWidth(),flex:1,backgroundColor:dark()?t().fill+"b8":t().side,padding:4,borderRightWidth:1,borderColor:t().line}}>
      <If when={conflict()}>
        <View style={{gap:6,padding:6}}>
          <Text style={muted(12)}>草稿已保留。多选需退出{c.choice().plan?"计划模式":c.staging()?"消息安排":c.planning()?"拟图":"本次运行设置"}。</Text>
          <View style={{...row,gap:4}}>
            <Button id="switch-multi" label="退出并多选" action={()=>{
              if(c.pending())return;
              if(c.choice().plan)c.togglePlan();
              c.clearPolicy();c.staging.set(false);c.wf.intent.set(-2);conflict.set(false);toggleTeam()
            }}/>
            <Button label="取消" action={()=>conflict.set(false)}/>
          </View>
        </View>
      </If>
      <If when={adding()} else={
        <View style={{...header,paddingRight:2}}>
          <Text style={{...muted(11,500),flex:1}}>执行者</Text>
          <ActionButton variant="ghost" size="sm" focusable={keyboard()} testID="toggle-multi" accessibilityLabel={multiple()?"单选":"多选"} onPress={toggleTeam} selected={multiple()}
            style={[actionLayout.row, {...row,minHeight:0,height:19,paddingHorizontal:6,gap:2,borderRadius:radii.round,borderWidth:1,
              borderColor:multiple()?t().primary+"55":t().border,backgroundColor:multiple()?t().faint:t().raised}]}
            hoverStyle={{backgroundColor:multiple()?t().faint:t().hover,borderColor:t().primary+"44"}}>
            <If when={multiple()}><Icon name="check" color={t().primary} size={10}/></If>
            <Text style={text(10.5,500,multiple()?t().primary:t().copy)}>多选</Text>
          </ActionButton>
        </View>
      }>
        <ActionButton variant="ghost" size="sm" testID="back-recipients" onPress={back}
      style={[actionLayout.row, header]}><Icon name="chevron_left" size={13}/><Text style={text(12,500)}>添加执行者</Text></ActionButton>
      </If>
      <If when={!multiple()||adding()} else={
        <Scroll style={{flex:1}} contentStyle={{gap:1}}>
          <Each of={picked()} key="index">{(m,i)=>
            <View style={{...row,height:27,borderRadius:radii.inner,backgroundColor:pane()==="models"&&i()===member()?t().raised:undefined}}
              onMouseEnter={()=>{over.set(i());afterMove(()=>inspectMember(i()))}} onMouseLeave={()=>{over.set(-1);clearTimeout(move)}}
              hoverStyle={{backgroundColor:pane()==="models"&&i()===member()?t().raised:t().hover}}>
              <ActionButton variant="ghost" size="sm" ref={v=>refs.set("recipient-"+i(),v)} testID={"recipient-"+i()} accessibilityLabel={description(m(),i())} tooltip={description(m(),i())} onFocus={()=>{cursor="recipient-"+i();inspectMember(i())}} onPress={()=>{inspectMember(i());if(!pendingTeam()&&c.multi())c.editInstance(i())}}
      style={[actionLayout.row, {...row,gap:6,flex:1,paddingLeft:6,height:26}]}>
                <Mark id={m().harness}/><Text style={{...text(12,460,t().ink),...oneLine}}>{memberName(m(),i())}</Text>
              </ActionButton>
              <View style={{...row,marginRight:2,opacity:over()===i()?1:0}}>
                <If when={!full()}>
                  <ActionButton variant="ghost" size="sm" testID={"duplicate-"+i()} accessibilityLabel={"复制 "+memberName(m(),i())} onFocus={()=>over.set(i())} onPress={()=>add({...m()})}
      style={[actionLayout.square, quiet]}><Icon name="copy" size={11}/></ActionButton>
                </If>
                <ActionButton variant="ghost" size="sm" testID={"remove-"+i()} accessibilityLabel={"移除 "+memberName(m(),i())} onFocus={()=>over.set(i())} onPress={()=>remove(i())}
      style={[actionLayout.square, {...quiet}]}><Icon name="x" size={11}/></ActionButton>
              </View>
            </View>
          }</Each>
          <If when={!full()}>
            <ActionButton variant="ghost" size="sm" testID="add-recipient" onPress={startAdding}
      style={[actionLayout.row, cell]}>
              <Icon name="plus" size={13}/><Text style={muted(12)}>添加执行者</Text>
            </ActionButton>
          </If>
        </Scroll>
      }>
        <Scroll style={{flex:1}} contentStyle={{gap:1}}>
          <Each of={c.agents()} key={id=>id}>{id=>{
            const activeAgent=()=>!isProfile()&&h()===id();
            return <ActionButton variant="ghost" size="sm" ref={v=>refs.set("pick-"+id(),v)} testID={(adding()?"add-":"pick-")+id()} accessibilityLabel={nameOf(id())} tooltip={c.unavailable(id())||undefined} disabled={adding()&&!!c.unavailable(id())} onMouseEnter={()=>afterMove(()=>inspect(id()))} onMouseLeave={()=>clearTimeout(move)} onFocus={()=>{cursor="pick-"+id();inspect(id())}}
              onPress={e=>{if(adding())add(c.newRecipient(id()));else if(e.pointerType!=="mouse")selectTarget(id())}}
              style={[actionLayout.row, {...cell,opacity:c.unavailable(id())?0.5:1,backgroundColor:activeAgent()?t().raised:undefined}]}
              hoverStyle={{backgroundColor:activeAgent()?t().raised:t().hover}}>
              <Mark id={id()}/><Text style={{...text(12,460,t().ink),...oneLine}}>{nameOf(id())}</Text>
              <If when={activeAgent()}><Icon name="chevron_right" size={11} color={t().muted}/></If>
            </ActionButton>;
          }}</Each>
        </Scroll>
      </If>
      <View style={{borderTopWidth:1,borderColor:t().line,paddingTop:3,marginTop:3,gap:1}}>
        <If when={!multiple()||adding()} else={
          <View style={{gap:1}}>
            <If when={!c.inDiscussion()}>
              <ActionButton variant="ghost" size="sm" testID="team-mode" onMouseEnter={()=>afterMove(showMode)} onMouseLeave={()=>clearTimeout(move)} onFocus={showMode}
                onPress={e=>{if(e.pointerType!=="mouse")showMode()}} expanded={choosingMode()}
                style={[actionLayout.row, {...cell,backgroundColor:choosingMode()?t().raised:undefined}]}
                hoverStyle={{backgroundColor:choosingMode()?t().raised:t().hover}}>
                <Text style={{...text(12,460,t().ink),...oneLine}}>模式</Text>
                <Text style={muted(11.5)}>{mode()==="talk"?"讨论":"并行"}</Text><Icon name="chevron_right" size={11} color={t().muted}/>
              </ActionButton>
            </If>
            <ActionButton variant="ghost" size="sm" testID="uniform" disabled={!keys().length} onMouseEnter={()=>{if(keys().length)afterMove(showBulk)}} onMouseLeave={()=>clearTimeout(move)} onFocus={showBulk}
              onPress={e=>{if(e.pointerType!=="mouse")showBulk()}}
              style={[actionLayout.row, {...cell,opacity:keys().length?1:.5,backgroundColor:bulk()?t().raised:undefined}]}
              hoverStyle={{backgroundColor:bulk()?t().raised:t().hover}}>
              <Text style={{...text(12,460,t().ink),...oneLine}}>统一强度</Text><Icon name="chevron_right" size={11} color={t().muted}/>
            </ActionButton>
          </View>
        }>
          <ActionButton variant="ghost" size="sm" testID="profiles" onMouseEnter={()=>afterMove(showProfiles)} onMouseLeave={()=>clearTimeout(move)} onFocus={showProfiles}
            onPress={e=>{if(e.pointerType!=="mouse")showProfiles()}}
            style={[actionLayout.row, {...cell,backgroundColor:isProfile()?t().raised:undefined}]}
            hoverStyle={{backgroundColor:isProfile()?t().raised:t().hover}}>
            <Icon name="sliders_horizontal" size={13} color={t().muted}/><Text style={{...text(12,460,t().ink),...oneLine}}>{tr("执行者配置","Agent Profiles")}</Text><Icon name="chevron_right" size={11} color={t().muted}/>
          </ActionButton>
          <If when={!adding()}>
            <ActionButton variant="ghost" size="sm" ref={v=>refs.set("pick-auto",v)} testID="pick-auto" onFocus={()=>{cursor="pick-auto";inspect("auto")}} onMouseEnter={()=>afterMove(()=>inspect("auto"))} onMouseLeave={()=>clearTimeout(move)} onPress={()=>selectTarget("auto")}
              style={[actionLayout.row, {...cell,backgroundColor:!isProfile()&&h()==="auto"?t().raised:undefined}]}
              hoverStyle={{backgroundColor:!isProfile()&&h()==="auto"?t().raised:t().hover}}>
              <Mark id="auto"/><Text style={text(12,460,t().ink)}>{tr("自动","Auto")}</Text>
            </ActionButton>
          </If>
        </If>
      </View>
    </View>
  }

  function ModeList(){
    return <View style={{flex:1,padding:4}}>
      <View style={header}><Text style={muted(11,500)}>{tr("协作模式","Collaboration Mode")}</Text></View>
      <View style={{gap:2}}>
        <Each of={modes} key={m=>m.id}>{m=>
          <ActionButton variant="ghost" size="sm" testID={"mode-"+m().id} accessibilityLabel={m().label} accessibilityHint={m().hint} onPress={()=>mode.set(m().id)} selected={mode()===m().id}
            style={[actionLayout.row, {...cell,height:46,borderRadius:radii.field,backgroundColor:mode()===m().id?t().hover:undefined}]}
            hoverStyle={{backgroundColor:t().hover}}>
            <View style={{flex:1,gap:2}}>
              <Text style={text(12,500,t().ink)}>{m().label}</Text>
              <Text style={muted(11)}>{m().hint}</Text>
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
          <ActionButton variant="ghost" size="sm" focusable={false} testID="picker-search" accessibilityLabel={"搜索"+p.label} onPress={search}
            style={[actionLayout.square, {...quiet,minHeight:0}]}
            hoverStyle={{backgroundColor:t().hover}}><Icon name="search" size={13}/></ActionButton>
        </View>
      }>
        <View style={{...row,flex:1,height:24,paddingLeft:7,paddingRight:2,gap:5,borderRadius:radii.inner,backgroundColor:t().fill}}>
          <Icon name="search" size={12}/>
          <Input accessibilityLabel={"搜索"+p.label} cleanable={false} variant="unstyled" testID="picker-query" autoFocus autoCorrect={false} placeholder={"搜索"+p.label} value={query()}
            onChange={e=>query.set(e.value)} onSubmit={p.submit}
            style={searchText(22,12)}/>
          <ActionButton variant="ghost" size="sm" accessibilityLabel={query()?"清空":"关闭搜索"} onPress={()=>query()?query.set(""):clearSearch()}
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
          return <ActionButton variant="ghost" size="sm" ref={v=>refs.set("model-"+m().id,v)} testID={"model-"+(m().id==="default"?"native-default":m().id||"default")} accessibilityLabel={m().title} onMouseEnter={()=>afterMove(()=>inspectModel(m().id))} onMouseLeave={()=>clearTimeout(move)} onFocus={()=>{cursor="model-"+m().id;inspectModel(m().id)}} onPress={()=>chooseModel(m().id)} selected={pickedModel()}
            style={[actionLayout.row, {...cell,backgroundColor:model()===m().id?t().hover:undefined}]}
            hoverStyle={{backgroundColor:t().hover}}>
            <Text style={{...text(12,460,t().ink),...oneLine}}>{singleLine(m().id==="default"&&/^Default/i.test(m().title)?tr("执行者推荐","Recommended"):m().id?m().title:tr("跟随本机配置","Local Default"))}</Text>
            <If when={pickedModel()}><Icon name="check" size={13} color={t().primary}/></If>
          </ActionButton>;
        }}</Each>
        <If when={!!error()}>
          <ActionButton variant="ghost" size="sm" testID="refresh-models" tooltip={error()} onPress={()=>void c.loadModels(h(),true)}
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
          <ActionButton variant="ghost" size="sm" ref={v=>refs.set("effort-"+level(),v)} testID={(bulk()?"bulk-":"effort-")+(level()||"default")} accessibilityLabel={levelName(level())} onMouseEnter={()=>show(level())} onMouseLeave={()=>scope.set(null)} onFocus={()=>{cursor="effort-"+level();show(level())}} onBlur={()=>scope.set(null)} onPress={()=>chooseLevel(level())} selected={checked(level())}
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
      <View style={header}><Text style={muted(11,500)}>模型</Text></View>
      <Each of={result().members} key="index">{(m,i)=>
        <View style={{...cell,height:30,opacity:result().skipped.includes(letter(i()))?.48:1}}>
          <Mark id={m().harness}/><Text style={muted(11,500)}>{memberName(m(),i())}</Text>
          <Text style={{...text(12,460),...oneLine}}>{modelFor(m(),c.catalog())?.title||m().model||"默认"}</Text>
          <Text style={text(11.5,480,m().effort!==picked()[i()]?.effort?t().primary:t().muted)}>
            {supported(m()).length?levelName(m().effort||modelFor(m(),c.catalog())?.defaultEffort||""):"–"}
          </Text>
        </View>
      }</Each>
    </View>
  }

  function Profiles(){
    const summary=(v:Profile)=>modelSummary([{...v,harness:v.target}],c.catalog());
    const rows=computed(()=>c.profiles().filter(v=>[v.name,v.target,nameOf(v.target),v.model,summary(v)].join(" ").toLowerCase().includes(needle())));
    const submit=()=>{const first=rows()[0];if(first)chooseProfile(first)};
    return <View style={{flex:1,padding:4}}>
      <SearchHeader label="执行者配置" submit={submit}/>
      <Scroll style={{flex:1}} contentStyle={{gap:1}}>
        <Each of={rows()} key={v=>v.name}>{v=>{
          const selectedProfile=()=>!adding()&&v().name===c.profile();
          return <ActionButton variant="ghost" size="sm" testID={"profile-"+v().name} disabled={adding()&&!!c.unavailable(v().target)} onPress={()=>chooseProfile(v())}
            style={[actionLayout.row, {...cell,height:30,backgroundColor:selectedProfile()?t().hover:undefined}]}
            hoverStyle={{backgroundColor:t().hover}}>
            <Mark id={v().target}/>
            <Text style={{...text(12,480,t().ink),...oneLine}}>{v().name}</Text>
            <Text style={{...muted(11),maxWidth:136,numberOfLines:1}}>{summary(v())}</Text>
            <If when={selectedProfile()}><Icon name="check" color={t().primary} size={13}/></If>
          </ActionButton>;
        }}</Each>
        <If when={!rows().length}>
          <Text style={{...muted(11.5),padding:7}}>{needle()?"没有匹配的配置":"暂无执行者配置"}</Text>
        </If>
      </Scroll>
      <View style={{borderTopWidth:1,borderColor:t().line,paddingTop:3,marginTop:3}}>
        <ActionButton variant="ghost" size="sm" testID="manage-profiles" onPress={()=>{dismiss(false);c.openSettings("执行者配置")}}
      style={[actionLayout.row, cell]}>
          <Icon name="settings" size={13}/><Text style={muted(12)}>管理执行者配置</Text>
        </ActionButton>
      </View>
    </View>
  }
  return Picker;
}
