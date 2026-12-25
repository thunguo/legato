import { design, radii, actionLayout, codeMetrics, diffStyles } from "./design";
import { Button as ActionButton, Input } from "nsh-longbridge";
import { searchText } from "./formControls";
import {menuTrigger,NavigationMenu} from "./navigationMenu";
import {Sheet,SheetShield,reveal} from "./surfaces";
import {ImageViewer, type ViewerImage} from "./imageViewer";
import {chooseFiles} from "./attachments";
import { Image, Overlay, View, Text, Scroll, computed, signal, PanResponder, effect, untracked, linkedSignal, windowSize, cleanup, type ViewRef } from "nsh";
import { DiffView } from "nsh/base";
import {type Citation,type Client,type Material,request} from "./client";
import {inferMemoryKind} from "./memoryCapture";
import {barHeight} from "./windowBar";
import {tr} from "./i18n/index.ts";
import type {TriggerSigil} from "./composerInput";
import { fadeOut, quiet, reflow, theme as t, Hint, Icon, IconButton, Button, motion, ring, text, muted, row, center, singleLine } from "./common";

export function dragReference(c:Client,source:()=>Citation){
  return PanResponder.create({
    onMoveShouldSetPanResponder:(_,e)=>Math.abs(e.dx)>6||Math.abs(e.dy)>8,
    onPanResponderGrant:()=>c.into.set(true),
    onPanResponderTerminate:()=>c.into.set(false),
    // macOS has no active touches on release. Read the released pointer.
    onPanResponderRelease:e=>void c.drop(source(),e.pageX,e.pageY)
  }).panHandlers;
}
export function Pin(p:{c:Client;source:Citation;label?:string;id?:string}){
  const {c}=p;
  const drag=dragReference(c,()=>p.source);
  return <View focusVisibleStyle={ring(true)} {...drag} role="button" testID={p.id} tooltip={<Hint label={p.label||"引用到输入框，也可拖放"}/>} accessibilityLabel={p.label||"引用到输入框"}
    onPress={()=>c.pin(p.source)} style={{...row,gap:5,padding:7,borderRadius:radii.inner}} hoverStyle={{backgroundColor:t().hover}}>
    <Icon name="paperclip" size={14}/><If when={p.label}><Text style={muted(12,500)}>{p.label}</Text></If>
  </View>;
}
function references(c:Client,query:string){
  const items:{label:string;title:string;badge:string;source:Citation}[]=[];
  const session=c.sid();
  for(const m of (c.current()?.messages||[]).filter(m=>m.role==="assistant").reverse()){
    const body=singleLine(m.body)||"空回答";
    items.push({label:"回答 #"+m.seq+" · "+body,title:body,badge:"回答 #"+m.seq,source:{kind:"answer",session,id:m.turn}});
  }
  for(const e of c.changes().slice().reverse()){
    const path=singleLine(e.data.path);
    items.push({label:"Diff #"+e.id+" · "+path,title:path,badge:"Diff #"+e.id,source:{kind:"diff",session,id:e.id}});
  }
  for(const f of c.wf.items())for(const r of f.runs.slice().reverse())for(const [node,a] of Object.entries(r.steps))
    if(a.output){
      const title=singleLine(a.title+" · "+f.title);
      items.push({label:"节点 · "+title+" #"+r.id,title,badge:"节点 #"+r.id,source:{kind:"node",session,id:f.id,node,run:r.id}});
    }
  for(const s of c.data().sessions)if(!s.archived){
    const title=singleLine(s.title)||"未命名会话";
    items.push({label:"会话 #"+s.session+" · "+title,title,badge:"会话",source:{kind:"session",session:s.session}});
  }
  const needle=query.trim().toLowerCase();
  return (needle?items.filter(m=>m.label.toLowerCase().includes(needle)):items).slice(0,60);
}

export function References(p:{c:Client;query?:string;clear?:()=>void;focus?:()=>void;anchorRef?:()=>ViewRef|undefined;sheetWidth?:()=>number;onTrigger?:(sigil:TriggerSigil)=>void;strategies?:boolean}){
  const {c}=p,open=signal(false),filter=signal("");
  const shown=signal(false),above=signal(true),availH=signal(windowSize().height);
  const boxTop=signal(0),measuredW=signal(0);
  let anchor!:ViewRef,frame=0;
  cleanup(()=>cancelAnimationFrame(frame));
  const allItems=computed(()=>open()?references(c,p.query||""):[]);
  const items=computed(()=>filter().trim()?references(c,p.query||filter()):allItems());
  const close=()=>{cancelAnimationFrame(frame);fadeOut();open.set(false);shown.set(false);filter.set("");p.focus?.()};
  const pickTrigger=(sigil:TriggerSigil)=>{
    cancelAnimationFrame(frame);fadeOut();open.set(false);shown.set(false);filter.set("");
    requestAnimationFrame(()=>p.onTrigger?.(sigil));
  };
  async function openSheet(){
    const host=p.anchorRef?.()||anchor;
    try{
      const m=await host?.measure();
      if(m){
        boxTop.set(Math.round(m.pagePosition.y));
        if(m.bounds.size.width>0)measuredW.set(Math.round(m.bounds.size.width));
      }
    }catch{}
    shown.set(false);
    open.set(true);
    cancelAnimationFrame(frame);
    frame=requestAnimationFrame(()=>shown.set(true));
  }
  const toggle=()=>open()?close():void openSheet();
  const ready=()=>shown()||quiet();
  const companion=()=>!p.clear;
  const sheetW=()=>Math.min(Math.max(p.sheetWidth?.()||measuredW()||design.reading,280),windowSize().width-24);
  const sheetMaxH=()=>{
    const y=boxTop();
    const room=y>0
      ? Math.max(140,y-barHeight-16)
      : Math.max(140,Math.min(availH()-16,windowSize().height-barHeight-160));
    return Math.min(344,room);
  };
  const airyRow=()=>({...row,height:34,paddingHorizontal:10,borderRadius:9,gap:10,alignItems:"center" as const,...motion(85)});
  const compactRow=()=>({...row,height:30,paddingHorizontal:8,borderRadius:radii.inner,gap:8,alignItems:"center" as const,...motion(85)});
  const itemStyle=()=>companion()?airyRow():compactRow();
  const rowHover=()=>({backgroundColor:companion()?t().fill:t().hover});
  const secLabel=(first=false)=>companion()
    ? {...muted(12,450),paddingHorizontal:10,paddingTop:first?2:10,paddingBottom:4}
    : {...muted(10.5,500),paddingHorizontal:8,paddingTop:first?4:8,paddingBottom:3};
  const titleStyle=(active=false)=>companion()
    ? {...text(13.5,active?520:440,t().ink),flexShrink:0}
    : {...text(12.5,active?520:450,t().ink),flexShrink:0};
  const descStyle=()=>companion()
    ? {...muted(13,400),opacity:0.66,flexShrink:1,minWidth:0,numberOfLines:1 as const}
    : {...muted(11.5,400),opacity:0.8,flexShrink:1,minWidth:0,numberOfLines:1 as const};
  const iconSize=()=>companion()?15.5:14;
  const iconWrap=()=>companion()?{...center,width:17,height:17,flexShrink:0 as const}:{...center,width:15,height:15,flexShrink:0 as const};
  const showStrategies=()=>!p.clear&&!!p.strategies;
  const hasPolicy=()=>!!c.policy();
  const canContinue=()=>!c.planning()&&!c.multi()&&!c.choice().plan&&!c.staging()&&["codex","claude"].includes(c.target())&&["read","ask"].includes(c.access());
  const modeDot=(color:string)=>({width:6,height:6,borderRadius:radii.round,backgroundColor:color,flexShrink:0} as const);
  const triggerItems:{id:string;sigil:TriggerSigil;icon:string;label:string;desc:string}[]=[
    {id:"trigger-at",sigil:"@",icon:"sparkles",label:tr("调用执行者或 MCP","Agents & MCP"),desc:tr("点名协作或调用连接工具","Mention agents or connected MCP tools")},
    {id:"trigger-hash",sigil:"#",icon:"files",label:tr("引用文件与上下文","Files & Context"),desc:tr("按路径或符号定位项目代码","Reference project files or symbols")},
    {id:"trigger-skill",sigil:"$",icon:"layers",label:tr("调用技能","Skills"),desc:tr("按需注入工作技能与检查清单","Inject specialized skills on demand")},
    {id:"trigger-slash",sigil:"/",icon:"terminal",label:tr("快捷命令","Slash Commands"),desc:tr("输入斜杠指令快速切换模式","Run inline slash commands quickly")},
    {id:"trigger-amp",sigil:"&",icon:"book_open",label:tr("随手记住规则","Quick Remember"),desc:tr("将约束直接沉淀为规则或记忆","Save a rule or memory directly")}
  ];
  const sheetBody=()=><View style={{gap:2}}>
    <Text style={secLabel(true)}>{tr("添加","Add")}</Text>
    <ActionButton variant="ghost" size="sm" testID="attach-files" onPress={()=>{close();p.clear?.();chooseFiles(c)}}
      style={[actionLayout.row, itemStyle()]} hoverStyle={rowHover()}>
      <View style={iconWrap()}><Icon name="paperclip" size={iconSize()} color={t().copy}/></View>
      <View style={{...row,flex:1,minWidth:0,gap:9,alignItems:"center"}}>
        <Text style={titleStyle()}>{tr("图片或文件…","Image or File…")}</Text>
      </View>
    </ActionButton>
    <If when={c.cwd()}>
      <ActionButton variant="ghost" size="sm" testID="browse-references" onPress={()=>{open.set(false);shown.set(false);filter.set("");p.clear?.();c.show("files")}}
        style={[actionLayout.row, itemStyle()]} hoverStyle={rowHover()}>
        <View style={iconWrap()}><Icon name="folder" size={iconSize()} color={t().copy}/></View>
        <View style={{...row,flex:1,minWidth:0,gap:9,alignItems:"center"}}>
          <Text style={titleStyle()}>{tr("浏览项目文件…","Browse Project Files…")}</Text>
          <If when={companion()}><Text style={descStyle()}>{tr("在侧栏浏览并勾选源码","Browse and select files in sidebar")}</Text></If>
        </View>
      </ActionButton>
    </If>
    <If when={!p.clear&&!!p.onTrigger}>
      <Each of={triggerItems}>{item=>
        <ActionButton variant="ghost" size="sm" testID={item().id} onPress={()=>pickTrigger(item().sigil)}
          style={[actionLayout.row, itemStyle()]} hoverStyle={rowHover()}>
          <View style={iconWrap()}><Icon name={item().icon} size={iconSize()} color={t().copy}/></View>
          <View style={{...row,flex:1,minWidth:0,gap:9,alignItems:"center"}}>
            <Text style={titleStyle()}>{item().label}</Text>
            <Text style={descStyle()}>{item().desc}</Text>
          </View>
        </ActionButton>
      }</Each>
    </If>
    <If when={showStrategies()}>
      <Text style={secLabel()}>{tr("执行策略","Execution Strategy")}</Text>
      <If when={!c.multi()}>
        <ActionButton variant="ghost" size="sm" testID="plan" selected={c.choice().plan}
          disabled={hasPolicy()||c.staging()||c.planning()}
          onPress={()=>{close();c.togglePlan()}}
          style={[actionLayout.row, {...itemStyle(),opacity:hasPolicy()||c.staging()||c.planning()?0.5:1,backgroundColor:c.choice().plan?t().fill:"transparent"}]}
          hoverStyle={rowHover()}>
          <View style={iconWrap()}><View style={modeDot(t().primary)}/></View>
          <View style={{...row,flex:1,minWidth:0,gap:9,alignItems:"center"}}>
            <Text style={titleStyle(c.choice().plan)}>{c.choice().plan?"退出计划模式":c.target()==="codex"?"先做计划":"用 Codex 做计划"}</Text>
            <Text style={descStyle()}>{c.choice().plan?"恢复默认可写":"只读分析，确认方案后再修改"}</Text>
          </View>
          <If when={c.choice().plan}><Icon name="check" size={14} color={t().primary}/></If>
        </ActionButton>
      </If>
      <If when={!c.multi()&&!c.choice().plan&&!c.staging()&&!hasPolicy()}>
        <ActionButton variant="ghost" size="sm" testID="strategy-workflow" selected={c.planning()}
          onPress={()=>{close();c.wf.intent.set(c.planning()?-2:0)}}
          style={[actionLayout.row, {...itemStyle(),backgroundColor:c.planning()?t().fill:"transparent"}]}
          hoverStyle={rowHover()}>
          <View style={iconWrap()}><View style={modeDot(t().success)}/></View>
          <View style={{...row,flex:1,minWidth:0,gap:9,alignItems:"center"}}>
            <Text style={titleStyle(c.planning())}>{c.planning()?"退出工作流拟图":"拟定工作流"}</Text>
            <Text style={descStyle()}>将输入编排为多节点工作流</Text>
          </View>
          <If when={c.planning()}><Icon name="check" size={14} color={t().success}/></If>
        </ActionButton>
      </If>
      <If when={canContinue()}>
        <ActionButton variant="ghost" size="sm" testID="mission-settings" selected={hasPolicy()}
          onPress={()=>{close();c.missionOpen.set(true)}}
          style={[actionLayout.row, {...itemStyle(),backgroundColor:hasPolicy()?t().fill:"transparent"}]}
          hoverStyle={rowHover()}>
          <View style={iconWrap()}><View style={modeDot(t().warning)}/></View>
          <View style={{...row,flex:1,minWidth:0,gap:9,alignItems:"center"}}>
            <Text style={titleStyle(hasPolicy())}>{hasPolicy()?"本次运行设置…":"做到验收通过…"}</Text>
            <Text style={descStyle()}>自动执行修改并校验验收标准</Text>
          </View>
          <If when={hasPolicy()}><Icon name="check" size={14} color={t().warning}/></If>
        </ActionButton>
      </If>
      <If when={!c.multi()&&!c.choice().plan}>
        <ActionButton variant="ghost" size="sm" testID="stage-message" selected={c.staging()}
          disabled={hasPolicy()||c.planning()||c.access()==="full"||c.target()==="auto"}
          onPress={()=>{close();if(c.staging()){c.staging.set(false)}else{c.staging.set(true);c.queue.set(false)}}}
          style={[actionLayout.row, {...itemStyle(),opacity:hasPolicy()||c.planning()||c.access()==="full"||c.target()==="auto"?0.5:1,backgroundColor:c.staging()?t().fill:"transparent"}]}
          hoverStyle={rowHover()}>
          <View style={iconWrap()}><View style={modeDot(t().queue)}/></View>
          <View style={{...row,flex:1,minWidth:0,gap:9,alignItems:"center"}}>
            <Text style={titleStyle(c.staging())}>{c.staging()?"退出消息队列":"安排消息队列"}</Text>
            <Text style={descStyle()}>回车暂存队列，确认后按序发送</Text>
          </View>
          <If when={c.staging()}><Icon name="check" size={14} color={t().queue}/></If>
        </ActionButton>
      </If>
      <If when={!c.staging()&&!hasPolicy()&&!c.choice().plan&&!c.planning()}>
        <ActionButton variant="ghost" size="sm" testID="send-rule"
          tooltip={<Hint label="由所选执行者拟定工作流、自动化、项目指令、审查规则或记忆"/>}
          disabled={!c.draft().trim()||!!c.materials().length}
          onPress={()=>{close();c.propose.update(v=>v+1)}}
          style={[actionLayout.row, {...itemStyle(),opacity:!c.draft().trim()||!!c.materials().length?0.5:1}]}
          hoverStyle={rowHover()}>
          <View style={iconWrap()}><Icon name="workflow" size={iconSize()} color={t().copy}/></View>
          <View style={{...row,flex:1,minWidth:0,gap:9,alignItems:"center"}}>
            <Text style={titleStyle()}>根据输入拟定…</Text>
            <Text style={descStyle()}>只读 · 拟定工作流、规则或记忆</Text>
          </View>
        </ActionButton>
      </If>
    </If>
    <View style={{...row,paddingHorizontal:companion()?10:8,paddingTop:companion()?10:8,paddingBottom:companion()?4:3,gap:6}}>
      <Text style={{...muted(companion()?12:10.5,companion()?450:500),flex:1}}>{tr("引用会话或结果","Cite Chat or Result")}</Text>
      <If when={items().length}><Text style={muted(companion()?11.5:10.5)}>{items().length}</Text></If>
    </View>
    <If when={!p.query&&(allItems().length>6||!!filter())}>
      <View style={{...row,gap:7,height:companion()?30:26,marginHorizontal:companion()?10:6,marginBottom:4,paddingLeft:10,paddingRight:4,borderRadius:companion()?8:radii.inner,backgroundColor:t().fill}}>
        <Icon name="search" size={companion()?13:12}/>
        <Input cleanable={false} variant="unstyled" testID="reference-filter" accessibilityLabel="筛选引用" value={filter()} placeholder="筛选引用…" autoCorrect={false}
          onChange={e=>filter.set(e.value)} style={searchText(companion()?26:24,companion()?12.5:12)}/>
        <If when={filter()}><IconButton label="清除筛选" icon="x" size={12} action={()=>filter.set("")}/></If>
      </View>
    </If>
    <If when={items().length} else={<Text style={{...muted(companion()?12.5:12),paddingHorizontal:companion()?10:8,paddingVertical:6}}>{filter().trim()?"没有匹配的引用":"暂无可引用的会话或结果"}</Text>}>
      <If when={companion()} else={
        <Scroll style={{height:Math.min(items().length*30,196,windowSize().height/2-120)}}>
          <Each of={items()}>{(m,i)=>
            <ActionButton variant="ghost" size="sm" testID={"reference-"+i()} tooltip={m().label} accessibilityLabel={m().label} onPress={()=>{const source=m().source;close();c.pin(source,p.clear)}}
              style={[actionLayout.row, {...itemStyle(),height:30}, {overflow:"hidden"}]} hoverStyle={rowHover()}>
              <View style={iconWrap()}><Icon name={m().source.kind==="node"?"workflow":m().source.kind==="diff"?"file_diff":m().source.kind==="session"?"clock_3":"corner_down_right"} size={13.5} color={t().muted}/></View>
              <Text style={{...text(12.5,450),flex:1,minWidth:0,numberOfLines:1}}>{m().title}</Text>
              <Text style={{...muted(10.5),flexShrink:0}}>{m().badge}</Text>
            </ActionButton>
          }</Each>
        </Scroll>
      }>
        <View style={{gap:2}}>
          <Each of={items()}>{(m,i)=>
            <ActionButton variant="ghost" size="sm" testID={"reference-"+i()} tooltip={m().label} accessibilityLabel={m().label} onPress={()=>{const source=m().source;close();c.pin(source,p.clear)}}
              style={[actionLayout.row, itemStyle(), {overflow:"hidden"}]} hoverStyle={rowHover()}>
              <View style={iconWrap()}><Icon name={m().source.kind==="node"?"workflow":m().source.kind==="diff"?"file_diff":m().source.kind==="session"?"clock_3":"corner_down_right"} size={15} color={t().copy}/></View>
              <View style={{...row,flex:1,minWidth:0,gap:9,alignItems:"center"}}>
                <Text style={{...text(13.5,440,t().ink),flexShrink:1,minWidth:0,numberOfLines:1}}>{m().title}</Text>
              </View>
              <Text style={{...muted(11.5),opacity:0.75,flexShrink:0}}>{m().badge}</Text>
            </ActionButton>
          }</Each>
        </View>
      </If>
    </If>
  </View>;
  return <View ref={v=>anchor=v}>
    <If when={p.clear} else={
      <ActionButton variant="ghost" size="sm" iconOnly testID="references" accessibilityLabel={tr("插入材料与执行策略","Attach & Execution Strategy")}
        tooltip={<Hint label={tr("插入图片、文件、原语或切换执行策略","Attach images, files, sigils, or execution strategies")}/>} expanded={open()} onPress={toggle}
        style={[actionLayout.square, {...center,width:28,height:28,borderRadius:radii.round,backgroundColor:open()?t().hover:"transparent"}]}>
        <View style={{...center,transform:[{rotate:open()?"45deg":"0deg"}],...motion(160,"transform")}}>
          <Icon name="plus" size={16} color={open()?t().ink:t().muted}/>
        </View>
      </ActionButton>
    }>
      <Button id="cite-picker" label={tr("引用会话或结果…","Cite chat or result…")} action={toggle}/>
    </If>
    <If when={open()}>
      <If when={companion()} else={
        <Sheet anchor={anchor} width={286} top={!!c.sid()} close={close}>
          <View style={{padding:2}}>{sheetBody()}</View>
        </Sheet>
      }>
        <>
          <SheetShield close={close}/>
          <Overlay anchor={p.anchorRef?.()||anchor} testID="sheet-surface" placement="top" offset={6} margin={12} align="start"
            onPosition={e=>{above.set(e.placement==="top");availH.set(e.available.height)}}
            onCancel={close}
            style={{
              width:sheetW(),
              borderRadius:design.radius.composer,
              borderWidth:1,borderColor:t().line,
              backgroundColor:t().raised,
              boxShadow:t().floatShadow,
              opacity:ready()?1:0,
              transformOrigin:above()?"center bottom":"center top",
              transform:[{translateY:ready()?0:above()?6:-6},{scale:ready()?1:0.99}],
              ...motion(150,"opacity, transform")
            }}>
            <View style={{width:"100%",borderRadius:design.radius.composer-1,overflow:"hidden"}}>
              <Scroll scrollbar={false} fadingEdgeLength={{end:28}} style={{maxHeight:sheetMaxH()}} contentStyle={{paddingHorizontal:10,paddingTop:10,paddingBottom:16}}>
                {sheetBody()}
              </Scroll>
            </View>
          </Overlay>
        </>
      </If>
    </If>
  </View>
}
const key=(m:Material)=>m.selection||m.image|| (m.id?"pin-"+m.id:m.name);
const fileExt=(name:string)=>{
  const m=/\.([a-zA-Z0-9]{1,4})$/.exec(name.trim());
  return m?m[1].toUpperCase():"";
};
const stemName=(name:string)=>fileExt(name)?name.replace(/\.[^.]+$/,""):name;
export function Attachments(p:{c:Client;focus:()=>void}){
  const {c}=p,changes=signal(true);
  const active=linkedSignal(()=>{c.importScope();return ""});
  const view=linkedSignal<Material|null>(()=>{c.importScope();return null});
  const item=computed(()=>c.materials().find(m=>key(m)===active()));
  const thumbs=signal<Record<string,string>>({});
  const viewerIndex=signal<number|null>(null);
  const requested=new Set<string>();
  let token=0,scope=c.importScope();
  const failure=linkedSignal(()=>{c.importScope();return ""}),appear=reveal(120,3),picker=menuTrigger();
  const caption=(m:Material)=>[m.parent,m.name].filter(Boolean).join(" / ");
  const viewerImages=computed<ViewerImage[]>(()=>c.materials()
    .filter(m=>!!m.image&&!!thumbs()[m.image!])
    .map(m=>({src:thumbs()[m.image!],name:m.name})));
  async function openImage(f:Material){
    const img=f.image;
    if(!img)return;
    if(!thumbs()[img]){
      try{
        const url=await request<string>("media",{preview:img,_space:c.desk().id});
        if(url)thumbs.update(prev=>({...prev,[img]:url}));
      }catch(e){
        failure.set((e as Error).message);
        active.set(key(f));
        return;
      }
    }
    const list=c.materials().filter(m=>!!m.image&&!!thumbs()[m.image!]);
    const at=list.findIndex(m=>m.image===img);
    if(at>=0){active.set("");viewerIndex.set(at)}
  }
  effect(()=>{const next=c.importScope();if(scope!==next){scope=next;++token;untracked(()=>picker.close())}});
  effect(()=>{
    const space=c.desk().id;
    for(const m of c.materials()){
      const img=m.image;
      if(!img||requested.has(img))continue;
      requested.add(img);
      void request<string>("media",{preview:img,_space:space}).then(url=>{
        if(url)thumbs.update(prev=>({...prev,[img]:url}));
      }).catch(()=>{});
    }
  });
  async function preview(f:Material){
    const n=++token;failure.set("");active.set(key(f));view.set(null);changes.set(true);
    if(f.image){
      try{const url=await request<string>("media",{preview:f.image,_space:c.desk().id});if(n===token)view.set({...f,url})}
      catch(e){if(token===n)failure.set((e as Error).message)}
      return;
    }
    if(!f.id){view.set(f);return}
    try{
      const v=await request<Material>("cite",{action:"preview",id:f.id,live:!!f.live,_space:c.desk().id});
      if(token===n)view.set(v);
    }catch(e){if(token===n){view.set(f);failure.set((e as Error).message)}}
  }
  let tray:import("nsh").ViewRef|undefined;
  function remove(f:Material){
    reflow(tray);fadeOut();
    if(active()===key(f)){
      ++token;active.set("");view.set(null);
    }
    c.materials.update(list=>list.filter(x=>key(x)!==key(f)));
    // Persist the last unlink immediately, even if the window closes next.
    if(f.image)void c.flushDraft();p.focus();
  }
  function toggle(f:Material){
    const next={...f,live:!f.live};
    c.materials.update(ms=>ms.map(m=>key(m)===key(f)?next:m));void preview(next);
  }
  return <View ref={v=>tray=v} style={{gap:5,...appear()}}>
    <View style={{...row,gap:4}}>
    <If when={c.materials().length>3}>
      <ActionButton variant="ghost" size="sm" ref={picker.ref} testID="all-materials" accessibilityLabel="查看全部材料" onPress={picker.toggle} expanded={picker.open()}
      style={[actionLayout.row, {...row,height:30,gap:4,paddingHorizontal:7,backgroundColor:t().fill}]}>
        <Icon name="layers" size={13}/><Text style={muted(12,550)}>{c.materials().length}</Text><Icon name="chevron_down" size={10}/>
        <If when={picker.open()}>
          <NavigationMenu trigger={picker} width={320} placement={c.sid()?"top":"bottom"} title="本轮材料"
            items={c.materials().map((m,i)=>({id:"material-row-"+i,label:caption(m),selected:active()===key(m),
              icon:m.live?"rotate_ccw":"paperclip",hint:m.image?"图片":m.live?"动态":"快照",action:()=>void preview(m)}))}/>
        </If>
      </ActionButton>
    </If>
    <Scroll horizontal style={{height:58,flex:1}} contentStyle={{gap:8,paddingHorizontal:4,paddingTop:6,paddingBottom:4,flexDirection:"row",alignItems:"center"}}>
      <Each of={c.materials()} key={key}>{f=>{
        const isImg=()=>!!f().image;
        const thumb=()=>f().image?thumbs()[f().image!]:"";
        const ext=()=>fileExt(f().name);
        const isActive=()=>active()===key(f());
        const closeBtn=()=><ActionButton variant="ghost" size="sm" iconOnly
          testID={f().image?"remove-image-"+c.images().indexOf(f().image!):"remove-"+key(f())}
          accessibilityLabel={"移除 "+f().name} onPress={()=>remove(f())}
          style={[actionLayout.square, {...center,position:"absolute",top:-5,right:-5,width:20,height:20,borderRadius:radii.round,
            backgroundColor:t().raised,borderWidth:1,borderColor:t().line,boxShadow:t().shadow}]}>
          <Icon name="x" size={11} color={t().ink}/>
        </ActionButton>;
        return <View style={{position:"relative",flexShrink:0}}>
          <If when={isImg()} else={
            <View role="button" testID={"cite-"+key(f())} focusVisibleStyle={ring(true)} accessibilityState={{expanded:isActive()}}
              captureKeys={["backspace","delete"]} onKeyDown={e=>{if(e.defaultPrevented&&!e.repeat&&(e.key==="Backspace"||e.key==="Delete"))remove(f())}}
              accessibilityLabel={caption(f())} tooltip={caption(f())} onPress={()=>isActive()?active.set(""):void preview(f())}
              style={{...row,height:44,paddingLeft:8,paddingRight:12,gap:8,borderRadius:radii.sheet,borderWidth:1,
                borderColor:isActive()?t().primary+"44":t().line,backgroundColor:isActive()?t().faint:t().fill,...motion(90)}}>
              <If when={ext()} else={
                <View style={{...center,width:28,height:28,borderRadius:7,backgroundColor:t().raised,borderWidth:1,borderColor:t().line,flexShrink:0}}>
                  <Icon name={f().live?"rotate_ccw":"paperclip"} size={13} color={f().live?t().primary:t().muted}/>
                </View>
              }>
                <View style={{...center,minWidth:30,height:28,paddingHorizontal:5,borderRadius:7,backgroundColor:t().muted,flexShrink:0}}>
                  <Text style={text(9.5,700,t().paper)}>{ext()}</Text>
                </View>
              </If>
              <View style={{gap:1,maxWidth:132}}>
                <Text style={{...text(12.5,540,t().ink),numberOfLines:1,textOverflow:"ellipsis-middle"}}>{ext()?stemName(f().name):caption(f())}</Text>
                <If when={f().live||f().parent}><Text style={{...text(10.5,480,f().live?t().primary:t().muted),numberOfLines:1}}>{f().live?"动态引用":f().parent}</Text></If>
              </View>
            </View>
          }>
            <View role="button" testID={"cite-"+key(f())} focusVisibleStyle={ring(true)} accessibilityState={{expanded:isActive()}}
              captureKeys={["backspace","delete"]} onKeyDown={e=>{if(e.defaultPrevented&&!e.repeat&&(e.key==="Backspace"||e.key==="Delete"))remove(f())}}
              accessibilityLabel={caption(f())} tooltip={caption(f())} onPress={()=>void openImage(f())}
              style={{...center,width:48,height:48,borderRadius:radii.sheet,borderWidth:1,overflow:"hidden",
                borderColor:isActive()?t().primary:t().line,backgroundColor:t().fill,...motion(90)}}>
              <If when={thumb()} else={<Icon name="paperclip" size={16} color={t().muted}/>}>
                <Image src={thumb()} accessibilityLabel={f().name} style={{width:48,height:48,objectFit:"cover"}}/>
              </If>
            </View>
          </If>
          {closeBtn()}
        </View>;
      }}</Each>
    </Scroll>
    </View>
    <If when={c.materials().some(m=>!!m.selection&&!!m.text.trim())}>
      {()=>{
        const sel=()=>c.materials().find(m=>!!m.selection&&!!m.text.trim());
        return <View testID="selection-remember-bar" style={{...row,gap:8,paddingHorizontal:8,paddingVertical:4,alignItems:"center"}}>
          <Text style={{...muted(11.5),flex:1,numberOfLines:1}}>
            {tr("已选中回复片段，可直接引用或记住","Reply excerpt selected — quote or remember")}
          </Text>
          <ActionButton variant="outline" size="xs" testID="remember-selection" onPress={()=>{
            const picked=sel();
            if(!picked)return;
            c.openMemoryCapture({
              text:picked.text.trim(),
              defaultScope:c.cwd()?"workspace":"personal",
              defaultKind:inferMemoryKind(picked.text),
              source:"selection"
            });
          }}>
            {tr("记住这个","Remember this")}
          </ActionButton>
        </View>;
      }}
    </If>
    <If when={item()}>{m=>
      <View style={{padding:10,gap:7,borderRadius:radii.sheet,borderWidth:1,borderColor:t().line,backgroundColor:t().fill}}>
        <View style={{...row,gap:6,flexWrap:"wrap"}}>
          <Text style={{...muted(),flex:1,numberOfLines:1}}>{m().image?m().name:m().rev||m().name}{view()?.changed?" · 来源有更新":""}{m().live?" · 发送时取最新":" · 固定原文"}</Text>
          <If when={m().selection&&m().text.trim()}><Button id="remember-selection-preview" label={tr("记住这个","Remember this")} action={()=>c.openMemoryCapture({text:m().text.trim(),defaultScope:c.cwd()?"workspace":"personal",defaultKind:inferMemoryKind(m().text),source:"selection"})}/></If>
          <If when={view()?.patch}><Button label={changes()?"查看正文":"查看变化"} action={()=>changes.update(v=>!v)}/></If>
          <If when={m().id&&m().source?.kind!=="answer"}><Button id="cite-toggle" label={m().live?"改为快照":"动态引用"} action={()=>toggle(m())}/></If>
          <IconButton icon="rotate_ccw" label="核对最新版本" action={()=>void preview(m())}/>
        </View>
        <If when={failure()}><View style={{...row,gap:6}}>
          <Text style={{...text(12,480,t().warning),flex:1,numberOfLines:3}}>{failure()}</Text>
          <Button id="retry-preview" label="重新读取" action={()=>void preview(m())}/>
        </View></If>
        <If when={view()?.url}>{src=><Image src={src()} accessibilityLabel={m().name} style={{height:128,width:"100%",objectFit:"contain"}}/>}</If>
        <If when={!view()?.image&&(!failure()||!!view())}><If when={changes()&&view()?.patch} else={<Scroll style={{maxHeight:120}}><View selectable><Text style={{...text(12),lineHeight:18}}>{view()?view()?.text||"文件为空":"正在核对…"}</Text></View></Scroll>}>
          <DiffView {...codeMetrics} styles={diffStyles()} patch={view()?.patch||""} layout="unified" style={{height:112}}/>
        </If></If>
      </View>
    }</If>
    <If when={viewerIndex()!==null&&viewerImages().length>0}>
      <ImageViewer images={viewerImages()} index={viewerIndex()!} onChange={i=>viewerIndex.set(i)} close={()=>{viewerIndex.set(null);p.focus()}}/>
    </If>
  </View>;
}

export function SentImages(p:{c:Client;ids:string[]}){
 const current=signal(""),url=signal(""),error=signal("");
 async function show(id:string){
   url.set("");error.set("");
   if(current()===id){current.set("");return}
   current.set(id);
   try{
     const data=await request<string>("media",{preview:id,_space:p.c.desk().id});
     if(current()===id)url.set(data);
   }catch(e){if(current()===id)error.set((e as Error).message)}
 }
 const close=()=>{current.set("");url.set("")};
 return <View style={{gap:6,marginBottom:5}}>
   <View style={{...row,gap:7,flexWrap:"wrap"}}>
     <Each of={p.ids}>{(id,i)=><ActionButton variant="ghost" size="sm" onPress={()=>void show(id())}
      style={[actionLayout.row, {...row,gap:4}]}>
       <Icon name="paperclip" size={12}/><Text style={text(12,500,current()===id()?t().primary:t().muted)}>图片 {i()+1}</Text>
     </ActionButton>}</Each>
   </View>
   <If when={url()}><ImageViewer images={[{src:url(),name:"图片 "+(p.ids.indexOf(current())+1)}]} index={0} close={close}/></If>
   <If when={error()}><Text style={muted(12)}>{error()}</Text></If>
 </View>
}
