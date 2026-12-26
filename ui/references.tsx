import { radii, actionLayout, codeMetrics, diffStyles, markdownOptions, markdownStyles } from "./design";
import { Button as ActionButton, Input } from "nsh-longbridge";
import { searchText } from "./formControls";
import {menuTrigger,NavigationMenu} from "./navigationMenu";
import {Sheet,reveal} from "./surfaces";
import {ImageViewer, type ViewerImage} from "./imageViewer";
import {chooseFiles} from "./attachments";
import { Image, View, Text, Scroll, computed, signal, PanResponder, effect, untracked, linkedSignal, windowSize, type ViewRef } from "nsh";
import { DiffView, TextView } from "nsh/base";
import {type Citation,type Client,type Turn,type Material,request} from "./client";
import {inferMemoryKind} from "./memoryCapture";
import {tr} from "./i18n/index.ts";
import type {TriggerSigil} from "./composerInput";
import { fadeOut, reflow, theme as t, Hint, Icon, IconButton, Button, motion, ring, text, muted, row, center, singleLine } from "./common";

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
  return <View focusVisibleStyle={ring(true)} {...drag} role="button" testID={p.id} tooltip={<Hint label={p.label||tr("引用到输入框，也可拖放","Cite in composer or drag & drop")}/>} accessibilityLabel={p.label||tr("引用到输入框","Cite in composer")}
    onPress={()=>c.pin(p.source)} style={{...row,gap:5,padding:7,borderRadius:radii.inner}} hoverStyle={{backgroundColor:t().hover}}>
    <Icon name="paperclip" size={14}/><If when={p.label}><Text style={muted(12,500)}>{p.label}</Text></If>
  </View>;
}
function references(c:Client,query:string){
  const items:{label:string;title:string;badge:string;source:Citation}[]=[];
  const session=c.sid();
  for(const m of (c.current()?.messages||[]).filter(m=>m.role==="assistant").reverse()){
    const body=singleLine(m.body)||tr("空回答","Empty reply");
    items.push({label:tr("回答 #","Reply #")+m.seq+" · "+body,title:body,badge:tr("回答 #","Reply #")+m.seq,source:{kind:"answer",session,id:m.turn}});
  }
  for(const e of c.changes().slice().reverse()){
    const path=singleLine(e.data.path);
    items.push({label:"Diff #"+e.id+" · "+path,title:path,badge:"Diff #"+e.id,source:{kind:"diff",session,id:e.id}});
  }
  for(const f of c.wf.items())for(const r of f.runs.slice().reverse())for(const [node,a] of Object.entries(r.steps))
    if(a.output){
      const title=singleLine(a.title+" · "+f.title);
      items.push({label:tr("节点 · ","Node · ")+title+" #"+r.id,title,badge:tr("节点 #","Node #")+r.id,source:{kind:"node",session,id:f.id,node,run:r.id}});
    }
  for(const s of c.data().sessions)if(!s.archived){
    const title=singleLine(s.title)||tr("未命名会话","Untitled Chat");
    items.push({label:tr("会话 #","Chat #")+s.session+" · "+title,title,badge:tr("会话","Chat"),source:{kind:"session",session:s.session}});
  }
  const needle=query.trim().toLowerCase();
  return (needle?items.filter(m=>m.label.toLowerCase().includes(needle)):items).slice(0,60);
}

export function References(p:{c:Client;query?:string;clear?:()=>void;focus?:()=>void;onTrigger?:(sigil:TriggerSigil)=>void;strategies?:boolean}){
  const {c}=p,open=signal(false),filter=signal("");
  let anchor!:ViewRef;
  const allItems=computed(()=>open()?references(c,p.query||""):[]);
  const items=computed(()=>filter().trim()?references(c,p.query||filter()):allItems());
  const close=()=>{fadeOut();open.set(false);filter.set("");p.focus?.()};
  const pickTrigger=(sigil:TriggerSigil)=>{
    fadeOut();open.set(false);filter.set("");
    requestAnimationFrame(()=>p.onTrigger?.(sigil));
  };
  const toggle=()=>open()?close():open.set(true);
  const itemStyle=()=>({...row,height:28,paddingHorizontal:8,borderRadius:radii.inner,gap:8,...motion(85)});
  const keycapStyle=()=>({...center,minWidth:20,height:18,paddingHorizontal:4.5,borderRadius:4.5,backgroundColor:t().fill,borderWidth:1,borderColor:t().line,flexShrink:0});
  const keycapText=()=>({fontFamily:"Menlo",fontSize:10.5,fontWeight:500,color:t().muted,lineHeight:13});
  const sectionLabel=()=>({...muted(10.5,500),paddingHorizontal:8,paddingTop:4,paddingBottom:3});
  const triggerItems:{id:string;sigil:TriggerSigil;icon:string;label:string}[]=[
    {id:"trigger-at",sigil:"@",icon:"sparkles",label:tr("调用执行者或 MCP","Agents & MCP")},
    {id:"trigger-hash",sigil:"#",icon:"files",label:tr("引用文件与上下文","Files & Context")},
    {id:"trigger-skill",sigil:"$",icon:"layers",label:tr("调用技能","Skills")},
    {id:"trigger-slash",sigil:"/",icon:"terminal",label:tr("快捷命令","Slash Commands")},
    {id:"trigger-amp",sigil:"&",icon:"book_open",label:tr("随手记住规则","Quick Remember")}
  ];
  return <View ref={v=>anchor=v}>
    <If when={p.clear} else={
      <ActionButton variant="ghost" size="sm" iconOnly testID="references" accessibilityLabel={tr("插入附件与引用","Attach & Reference")}
        tooltip={<Hint label={tr("插入图片、文件、技能或引用","Attach images, files, skills, or references")}/>} expanded={open()} onPress={toggle}
        style={[actionLayout.square, {...center,width:28,height:28,borderRadius:radii.round,backgroundColor:open()?t().hover:"transparent"}]}>
        <Icon name="plus" size={16} color={open()?t().ink:t().muted}/>
      </ActionButton>
    }>
      <Button id="cite-picker" label={tr("引用会话或结果…","Cite chat or result…")} action={toggle}/>
    </If>
    <If when={open()}>
      <Sheet anchor={anchor} width={276} top={!!c.sid()} close={close}>
        <View style={{padding:2,gap:1}}>
          <Text style={sectionLabel()}>{tr("插入","Insert")}</Text>
          <ActionButton variant="ghost" size="sm" testID="attach-files" onPress={()=>{close();p.clear?.();chooseFiles(c)}}
            style={[actionLayout.row, itemStyle()]} hoverStyle={{backgroundColor:t().hover}}>
            <Icon name="paperclip" size={14} color={t().muted}/>
            <Text style={text(12.5,450)}>{tr("图片或文件…","Image or File…")}</Text>
          </ActionButton>
          <If when={c.cwd()}>
            <ActionButton variant="ghost" size="sm" testID="browse-references" onPress={()=>{open.set(false);filter.set("");p.clear?.();c.show("files")}}
              style={[actionLayout.row, itemStyle()]} hoverStyle={{backgroundColor:t().hover}}>
              <Icon name="folder" size={14} color={t().muted}/>
              <Text style={text(12.5,450)}>{tr("浏览项目文件…","Browse Project Files…")}</Text>
            </ActionButton>
          </If>
          <If when={!p.clear&&!!p.onTrigger}>
            <Each of={triggerItems}>{item=>
              <ActionButton variant="ghost" size="sm" testID={item().id} onPress={()=>pickTrigger(item().sigil)}
                style={[actionLayout.row, itemStyle()]} hoverStyle={{backgroundColor:t().hover}}>
                <Icon name={item().icon} size={14} color={t().muted}/>
                <Text style={{...text(12.5,450),flex:1}}>{item().label}</Text>
                <View style={keycapStyle()}>
                  <Text style={keycapText()}>{item().sigil}</Text>
                </View>
              </ActionButton>
            }</Each>
          </If>
          <If when={p.strategies&&!p.clear}>
            <View style={{height:1,backgroundColor:t().line,marginVertical:4,marginHorizontal:6}}/>
            <Text style={sectionLabel()}>{tr("执行模式","Modes")}</Text>
            <ActionButton variant="ghost" size="sm" testID="plan" selected={c.choice().plan}
              onPress={()=>{close();c.togglePlan()}}
              style={[actionLayout.row, {...itemStyle(),backgroundColor:c.choice().plan?t().hover:"transparent"}]}
              hoverStyle={{backgroundColor:t().hover}}>
              <View style={{width:6,height:6,borderRadius:radii.round,backgroundColor:t().primary}}/>
              <Text style={{...text(12.5,c.choice().plan?540:450),flex:1}}>{c.choice().plan?tr("退出计划模式","Exit Plan Mode"):tr("计划模式","Plan Mode")}</Text>
              <If when={!c.choice().plan} else={<Icon name="check" size={13} color={t().primary}/>}>
                <Text style={muted(11)}>{tr("只读","Read-only")}</Text>
              </If>
            </ActionButton>
            <ActionButton variant="ghost" size="sm" testID="strategy-workflow" selected={c.planning()}
              onPress={()=>{close();c.toggleWorkflowPlan()}}
              style={[actionLayout.row, {...itemStyle(),backgroundColor:c.planning()?t().hover:"transparent"}]}
              hoverStyle={{backgroundColor:t().hover}}>
              <View style={{width:6,height:6,borderRadius:radii.round,backgroundColor:t().success}}/>
              <Text style={{...text(12.5,c.planning()?540:450),flex:1}}>{c.planning()?tr("退出工作流拟图","Exit Workflow Plan"):tr("工作流拟图","Draft Workflow")}</Text>
              <If when={c.planning()}><Icon name="check" size={13} color={t().success}/></If>
            </ActionButton>
            <ActionButton variant="ghost" size="sm" testID="strategy-discuss" selected={c.multi()&&c.mode()==="talk"}
              onPress={()=>{close();c.enterCollab("talk")}}
              style={[actionLayout.row, {...itemStyle(),backgroundColor:c.multi()&&c.mode()==="talk"?t().hover:"transparent"}]}
              hoverStyle={{backgroundColor:t().hover}}>
              <Icon name="corner_down_right" size={13.5} color={c.multi()&&c.mode()==="talk"?t().primary:t().muted}/>
              <Text style={{...text(12.5,c.multi()&&c.mode()==="talk"?540:450),flex:1}}>{tr("多模型讨论","Multi-Agent Discuss")}</Text>
              <If when={c.multi()&&c.mode()==="talk"}><Icon name="check" size={13} color={t().primary}/></If>
            </ActionButton>
            <ActionButton variant="ghost" size="sm" testID="strategy-compare" selected={c.multi()&&c.mode()==="compare"}
              onPress={()=>{close();c.enterCollab("compare")}}
              style={[actionLayout.row, {...itemStyle(),backgroundColor:c.multi()&&c.mode()==="compare"?t().hover:"transparent"}]}
              hoverStyle={{backgroundColor:t().hover}}>
              <Icon name="file_diff" size={13.5} color={c.multi()&&c.mode()==="compare"?t().primary:t().muted}/>
              <Text style={{...text(12.5,c.multi()&&c.mode()==="compare"?540:450),flex:1}}>{tr("并行方案对比","Parallel Compare")}</Text>
              <If when={c.multi()&&c.mode()==="compare"}><Icon name="check" size={13} color={t().primary}/></If>
            </ActionButton>
          </If>
          <View style={{height:1,backgroundColor:t().line,marginVertical:4,marginHorizontal:6}}/>
          <View style={{...row,paddingHorizontal:8,paddingTop:2,paddingBottom:3,gap:6}}>
            <Text style={{...muted(10.5,500),flex:1}}>{tr("引用会话或结果","Cite Chat or Result")}</Text>
            <If when={items().length}><Text style={muted(10.5)}>{items().length}</Text></If>
          </View>
          <If when={!p.query&&(allItems().length>6||!!filter())}>
            <View style={{...row,gap:6,height:26,marginHorizontal:6,marginBottom:4,paddingLeft:8,paddingRight:4,borderRadius:radii.inner,backgroundColor:t().fill}}>
              <Icon name="search" size={12}/>
              <Input cleanable={false} variant="unstyled" testID="reference-filter" accessibilityLabel={tr("筛选引用","Filter citations")} value={filter()} placeholder={tr("筛选引用…","Filter citations…")} autoCorrect={false}
                onChange={e=>filter.set(e.value)} style={searchText(24,12)}/>
              <If when={filter()}><IconButton label={tr("清除筛选","Clear filter")} icon="x" size={12} action={()=>filter.set("")}/></If>
            </View>
          </If>
          <If when={items().length} else={<Text style={{...muted(12),paddingHorizontal:8,paddingVertical:6}}>{filter().trim()?tr("没有匹配的引用","No matching citations"):tr("暂无可引用的会话或结果","No chats or results to cite yet")}</Text>}>
            <Scroll style={{height:Math.min(items().length*28,196,windowSize().height/2-120)}}>
              <Each of={items()}>{(m,i)=>
                <ActionButton variant="ghost" size="sm" testID={"reference-"+i()} tooltip={m().label} accessibilityLabel={m().label} onPress={()=>{const source=m().source;close();c.pin(source,p.clear)}}
                  style={[actionLayout.row, {...itemStyle(),height:28}, {overflow:"hidden"}]} hoverStyle={{backgroundColor:t().hover}}>
                  <Icon name={m().source.kind==="node"?"workflow":m().source.kind==="diff"?"file_diff":m().source.kind==="session"?"clock_3":"corner_down_right"} size={13.5} color={t().muted}/>
                  <Text style={{...text(12.5,450),flex:1,minWidth:0,numberOfLines:1}}>{m().title}</Text>
                  <Text style={{...muted(10.5),flexShrink:0}}>{m().badge}</Text>
                </ActionButton>
              }</Each>
            </Scroll>
          </If>
        </View>
      </Sheet>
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
  effect(()=>{const next=c.importScope();if(scope!==next){scope=next;++token;queueMicrotask(()=>picker.close())}});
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
      <ActionButton variant="ghost" size="sm" ref={picker.ref} testID="all-materials" accessibilityLabel={tr("查看全部材料","View all attachments")} onPress={picker.toggle} expanded={picker.open()}
      style={[actionLayout.row, {...row,height:30,gap:4,paddingHorizontal:7,backgroundColor:t().fill}]}>
        <Icon name="layers" size={13}/><Text style={muted(12,550)}>{c.materials().length}</Text><Icon name="chevron_down" size={10}/>
        <If when={picker.open()}>
          <NavigationMenu trigger={picker} width={320} placement={c.sid()?"top":"bottom"} title={tr("本轮材料","Turn Attachments")}
            items={c.materials().map((m,i)=>({id:"material-row-"+i,label:caption(m),selected:active()===key(m),
              icon:m.live?"rotate_ccw":"paperclip",hint:m.image?tr("图片","Image"):m.live?tr("动态","Live"):tr("快照","Snapshot"),action:()=>void preview(m)}))}/>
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
          accessibilityLabel={tr("移除 ","Remove ")+f().name} onPress={()=>remove(f())}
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
                <If when={f().live||f().parent}><Text style={{...text(10.5,480,f().live?t().primary:t().muted),numberOfLines:1}}>{f().live?tr("动态引用","Live ref"):f().parent}</Text></If>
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
          <Text style={{...muted(),flex:1,numberOfLines:1}}>{m().image?m().name:m().rev||m().name}{view()?.changed?tr(" · 来源有更新"," · Source updated"):""}{m().live?tr(" · 发送时取最新"," · Live on send"):tr(" · 固定原文"," · Snapshot")}</Text>
          <If when={m().selection&&m().text.trim()}><Button id="remember-selection-preview" label={tr("记住这个","Remember this")} action={()=>c.openMemoryCapture({text:m().text.trim(),defaultScope:c.cwd()?"workspace":"personal",defaultKind:inferMemoryKind(m().text),source:"selection"})}/></If>
          <If when={view()?.patch}><Button label={changes()?tr("查看正文","Show Text"):tr("查看变化","Show Diff")} action={()=>changes.update(v=>!v)}/></If>
          <If when={m().id&&m().source?.kind!=="answer"}><Button id="cite-toggle" label={m().live?tr("改为快照","Switch to Snapshot"):tr("动态引用","Use Live Ref")} action={()=>toggle(m())}/></If>
          <IconButton icon="rotate_ccw" label={tr("核对最新版本","Refresh latest")} action={()=>void preview(m())}/>
        </View>
        <If when={failure()}><View style={{...row,gap:6}}>
          <Text style={{...text(12,480,t().warning),flex:1,numberOfLines:3}}>{failure()}</Text>
          <Button id="retry-preview" label={tr("重新读取","Retry")} action={()=>void preview(m())}/>
        </View></If>
        <If when={view()?.url}>{src=><Image src={src()} accessibilityLabel={m().name} style={{height:128,width:"100%",objectFit:"contain"}}/>}</If>
        <If when={!view()?.image&&(!failure()||!!view())}><If when={changes()&&view()?.patch} else={<Scroll style={{maxHeight:120}}><View selectable><Text style={{...text(12),lineHeight:18}}>{view()?view()?.text||tr("文件为空","Empty file"):tr("正在核对…","Checking…")}</Text></View></Scroll>}>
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
       <Icon name="paperclip" size={12}/><Text style={text(12,500,current()===id()?t().primary:t().muted)}>{tr("图片 ","Image ")}{i()+1}</Text>
     </ActionButton>}</Each>
   </View>
   <If when={url()}><ImageViewer images={[{src:url(),name:tr("图片 ","Image ")+(p.ids.indexOf(current())+1)}]} index={0} close={close}/></If>
   <If when={error()}><Text style={muted(12)}>{error()}</Text></If>
 </View>
}

function promptBody(turn:Turn){
  const raw=turn.options.terminal?turn.prompt.replace(/^请分析以下用户选中的终端材料。[^\n]*\n要求：/,""):(turn.options.submitted||turn.prompt);
  return raw.split("\n\n[Legato 附件 · ")[0];
}
function richPrompt(value:string){
  return /(^|\n)\s{0,3}(#{1,6}\s|[-*+]\s|\d+\.\s|>\s|```)|\*\*[^*\n]+\*\*|~~[^~\n]+~~|`[^`\n]+`|(?<!\*)\*(?!\*)[^*\n]+\*(?!\*)/.test(value);
}
export function UserBody(p:{c:Client;turn:Turn}){
  const value=promptBody(p.turn);
  return <View style={{gap:5}}>
    <If when={p.turn.options.images?.length}><SentImages c={p.c} ids={p.turn.options.images!}/></If>
    <If when={!p.turn.options.terminal&&richPrompt(value)} else={
      <Text style={{...text(14.5,420,t().ink),lineHeight:22.5}}>{value}</Text>
    }>
      <TextView markdown={value} selectable options={markdownOptions()} styles={markdownStyles()}/>
    </If>
    <Each of={p.turn.prompt.split("\n\n[Legato 附件 · ").slice(1)}>{part=>
      <Text style={{...muted(11),marginTop:4,numberOfLines:1}}>↳ {part().split("]")[0]}</Text>
    }</Each>
  </View>;
}
