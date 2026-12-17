import {menuTrigger,NavigationMenu} from "./navigationMenu";
import {Sheet,reveal} from "./surfaces";
import {chooseFiles} from "./attachments";
import {Image,View,Text,Scroll,computed,signal,PanResponder,effect,windowSize,type ViewRef} from "nsh";
import {DiffView} from "nsh/base";
import {type Citation,type Client,type Material,request} from "./client";
import {fadeOut,reflow,theme as t,Icon,IconButton,Button,motion,ring,text,muted,row} from "./common";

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
  return <View focusVisibleStyle={ring(true)} {...drag} role="button" testID={p.id} tooltip="引用到输入框 · 也可拖放" accessibilityLabel={p.label||"引用到输入框"}
    onPress={()=>c.pin(p.source)} style={{...row,gap:5,padding:7,borderRadius:7}} hoverStyle={{backgroundColor:t().hover}}>
    <Icon name="paperclip" size={14}/><If when={p.label}><Text style={muted(12,500)}>{p.label}</Text></If>
  </View>;
}
function references(c:Client,query:string){
  const items:{label:string;source:Citation}[]=[];
  const session=c.sid();
  for(const m of (c.current()?.messages||[]).filter(m=>m.role==="assistant").reverse())
    items.push({label:"回答 #"+m.seq+" · "+m.body.slice(0,38),source:{kind:"answer",session,id:m.turn}});
  for(const e of c.changes().slice().reverse())items.push({label:"Diff #"+e.id+" · "+e.data.path,source:{kind:"diff",session,id:e.id}});
  for(const f of c.wf.items())for(const r of f.runs.slice().reverse())for(const [node,a] of Object.entries(r.steps))
    if(a.output)items.push({label:"节点 · "+a.title+" · "+f.title+" #"+r.id,source:{kind:"node",session,id:f.id,node,run:r.id}});
  for(const s of c.data().sessions)if(!s.archived)items.push({label:"会话 #"+s.session+" · "+s.title,source:{kind:"session",session:s.session}});
  return items.filter(m=>m.label.toLowerCase().includes(query.toLowerCase())).slice(0,60);
}

export function References(p:{c:Client;query?:string;clear?:()=>void;focus?:()=>void}){
  const {c}=p,open=signal(false);
  let anchor!:ViewRef;
  const items=computed(()=>open()?references(c,p.query||""):[]);
  const close=()=>{fadeOut();open.set(false);p.focus?.()};
  const toggle=()=>open()?close():open.set(true);
  const itemStyle=()=>({...row,height:36,paddingHorizontal:10,borderRadius:9,gap:8,...motion(90)});
  return <View ref={v=>anchor=v}>
    <If when={p.clear} else={<IconButton id="references" icon="plus" size={19} label="添加材料与更多操作" action={toggle}/>}>
      <Button id="cite-picker" label="引用会话或结果…" action={toggle}/>
    </If>
    <If when={open()}>
      <Sheet anchor={anchor} width={318} top={!!c.sid()} close={close}>
        <View focusVisibleStyle={ring(true)} role="button" testID="attach-files" onPress={()=>{close();p.clear?.();chooseFiles(c)}} style={itemStyle()} hoverStyle={{backgroundColor:t().hover}}>
          <Icon name="paperclip" size={16}/><Text style={text(13,500)}>添加图片或文件…</Text>
        </View>
        <If when={!p.clear&&!c.lineDraft()}>
          {/* Replace the sheet in one commit. A global exit animation can intercept the first press on its replacement. */}
          <View focusVisibleStyle={ring(true)} testID="mission-settings" role="button" onPress={()=>{open.set(false);c.missionOpen.set(true)}} style={itemStyle()} hoverStyle={{backgroundColor:t().hover}}>
            <Icon name="layers" size={16}/><Text style={text(13,500)}>调度与自主执行…</Text>
          </View>
        </If>
        <If when={!p.clear&&!c.planning()&&!c.lineDraft()}>
          <View testID="plan" focusVisibleStyle={ring(true)} role="button" accessibilityState={{selected:c.choice().plan}} onPress={()=>{c.togglePlan();close()}}
            style={itemStyle()} hoverStyle={{backgroundColor:t().hover}}>
            <Icon name={c.choice().plan?"check":"layers"}/>
            <Text style={{...text(13,500),flex:1}}>{c.choice().plan?"退出计划模式":"计划模式"}</Text>
            <Text style={muted(12)}>{c.multi()||c.target()!=="codex"?"切换到 Codex":"/plan"}</Text>
          </View>
        </If>
        <If when={!p.clear&&!c.planning()&&!c.multi()&&!c.lineDraft()}>
         <View focusVisibleStyle={ring(true)} testID="stage-message" role="button" onPress={()=>{close();c.staging.set(true);c.queue.set(false)}} style={itemStyle()} hoverStyle={{backgroundColor:t().hover}}>
          <Icon name="clock_3"/><Text style={text(13,500)}>安排消息…</Text>
         </View>
        </If>
        <If when={!p.clear&&c.sid()>0}>
         <View focusVisibleStyle={ring(true)} testID="session-goals" role="button" onPress={()=>{close();c.goalOpen.set(true)}} style={itemStyle()} hoverStyle={{backgroundColor:t().hover}}>
          <Icon name="layers"/><Text style={text(13,500)}>会话任务…</Text>
         </View>
         <View focusVisibleStyle={ring(true)} testID="session-tasks" role="button" onPress={()=>{close();c.organizer.set("tasks")}} style={itemStyle()} hoverStyle={{backgroundColor:t().hover}}>
          <Icon name="check"/><Text style={text(13,500)}>任务清单与接管策略…</Text>
         </View>
        </If>
        <If when={c.cwd()}>
          <View focusVisibleStyle={ring(true)} role="button" testID="browse-references" onPress={()=>{open.set(false);p.clear?.();c.show("files")}}
            style={itemStyle()} hoverStyle={{backgroundColor:t().hover}}>
            <Icon name="folder" size={16}/><Text style={text(13,500)}>浏览项目文件…</Text>
          </View>
          <View style={{height:1,backgroundColor:t().line,margin:5}}/>
        </If>
        <Text style={{...muted(11,530),margin:9}}>引用会话或结果</Text>
        <If when={items().length} else={<Text style={{...muted(13),margin:10}}>暂无匹配的会话或结果</Text>}>
          <Scroll style={{height:Math.min(items().length*36,280,windowSize().height/2-80)}}>
            <Each of={items()}>{(m,i)=>
              <View focusVisibleStyle={ring(true)} role="button" testID={"reference-"+i()} tooltip={m().label} accessibilityLabel={m().label}
                onPress={()=>{const source=m().source;close();c.pin(source,p.clear)}} style={itemStyle()} hoverStyle={{backgroundColor:t().hover}}>
                <Icon name={m().source.kind==="node"?"workflow":m().source.kind==="diff"?"file_diff":m().source.kind==="session"?"clock_3":"corner_down_right"} size={15}/>
                <Text style={{...text(13),flex:1,numberOfLines:1}}>{m().label}</Text>
              </View>
            }</Each>
          </Scroll>
        </If>
      </Sheet>
    </If>
  </View>
}
const key=(m:Material)=>m.selection||m.image|| (m.id?"pin-"+m.id:m.name);
export function Attachments(p:{c:Client;focus:()=>void}){
  const {c}=p,active=signal(""),view=signal<Material|null>(null),changes=signal(true);
  const item=computed(()=>c.materials().find(m=>key(m)===active()));
  let token=0,scope=c.importScope();
  const failure=signal(""),appear=reveal(120,3),picker=menuTrigger();
  const caption=(m:Material)=>[m.parent,m.name].filter(Boolean).join(" / ");
  effect(()=>{const next=c.importScope();if(scope!==next){picker.close();scope=next;++token;active.set("");view.set(null);failure.set("")}});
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
      <View ref={picker.ref} role="button" testID="all-materials" accessibilityLabel="查看全部材料" accessibilityState={{expanded:picker.open()}}
        onPress={picker.toggle} focusVisibleStyle={ring()} style={{...row,height:30,borderRadius:9,gap:4,paddingHorizontal:7,backgroundColor:t().fill}}>
        <Icon name="layers" size={13}/><Text style={muted(12,550)}>{c.materials().length}</Text><Icon name="chevron_down" size={10}/>
        <If when={picker.open()}>
          <NavigationMenu trigger={picker} width={320} placement={c.sid()?"top":"bottom"} title="本轮材料"
            items={c.materials().map((m,i)=>({id:"material-row-"+i,label:caption(m),selected:active()===key(m),
              icon:m.live?"rotate_ccw":"paperclip",hint:m.image?"图片":m.live?"动态":"快照",action:()=>void preview(m)}))}/>
        </If>
      </View>
    </If>
    <Scroll horizontal style={{height:31,flex:1}} contentStyle={{gap:6,paddingHorizontal:8,flexDirection:"row"}}>
      <Each of={c.materials()} key={key}>{f=>
        <View style={{...row,borderRadius:9,backgroundColor:active()===key(f())?t().faint:t().fill,paddingLeft:9,gap:3,...motion(90)}}>
          <View role="button" testID={"cite-"+key(f())} focusVisibleStyle={ring(true)} accessibilityState={{expanded:active()===key(f())}}
            captureKeys={["backspace","delete"]} onKeyDown={e=>{if(e.defaultPrevented&&!e.repeat&&(e.key==="Backspace"||e.key==="Delete"))remove(f())}}
            accessibilityLabel={caption(f())} tooltip={caption(f())} onPress={()=>active()===key(f())?active.set(""):void preview(f())} style={{...row,height:30,gap:5}}>
            <Icon name={f().live?"rotate_ccw":"paperclip"} size={12} color={f().live?t().blue:t().muted}/>
            <Text style={{...muted(12),maxWidth:180,numberOfLines:1,textOverflow:"ellipsis-middle"}}>{caption(f())}</Text>
            <Text style={text(11,500,f().live?t().blue:t().muted)}>{f().image?"图片":f().live?"动态":"快照"}</Text>
          </View>
          <IconButton id={f().image?"remove-image-"+c.images().indexOf(f().image!):"remove-"+key(f())} label={"移除 "+f().name} icon="x" size={12} action={()=>remove(f())}/>
        </View>
      }</Each>
    </Scroll>
    </View>
    <If when={item()}>{m=>
      <View style={{padding:10,gap:7,borderRadius:12,borderWidth:1,borderColor:t().line}}>
        <View style={{...row,gap:6,flexWrap:"wrap"}}>
          <Text style={{...muted(),flex:1,numberOfLines:1}}>{m().image?m().name:m().rev||m().name}{view()?.changed?" · 来源有更新":""}{m().live?" · 发送时取最新":" · 固定原文"}</Text>
          <If when={view()?.patch}><Button label={changes()?"查看正文":"查看变化"} action={()=>changes.update(v=>!v)}/></If>
          <If when={m().id&&m().source?.kind!=="answer"}><Button id="cite-toggle" label={m().live?"改为快照":"动态引用"} action={()=>toggle(m())}/></If>
          <IconButton icon="rotate_ccw" label="核对最新版本" action={()=>void preview(m())}/>
        </View>
        <If when={failure()}><View style={{...row,gap:6}}>
          <Text style={{...text(12,480,t().orange),flex:1,numberOfLines:3}}>{failure()}</Text>
          <Button id="retry-preview" label="重新读取" action={()=>void preview(m())}/>
        </View></If>
        <If when={view()?.url}>{src=><Image src={src()} accessibilityLabel={m().name} style={{height:128,width:"100%",objectFit:"contain"}}/>}</If>
        <If when={!view()?.image&&(!failure()||!!view())}><If when={changes()&&view()?.patch} else={<Scroll style={{maxHeight:120}}><View selectable><Text style={{...text(12),lineHeight:18}}>{view()?view()?.text||"文件为空":"正在核对…"}</Text></View></Scroll>}>
          <DiffView patch={view()?.patch||""} layout="unified" fontFamily="Menlo" fontSize={11} lineHeight={18} style={{height:112}}/>
        </If></If>
      </View>
    }</If>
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
 return <View style={{gap:6,marginBottom:5}}>
   <View style={{...row,gap:7,flexWrap:"wrap"}}>
     <Each of={p.ids}>{(id,i)=><View focusVisibleStyle={ring(true)} role="button" onPress={()=>void show(id())} style={{...row,gap:4}}>
       <Icon name="paperclip" size={12}/><Text style={text(12,500,current()===id()?t().blue:t().muted)}>图片 {i()+1}</Text>
     </View>}</Each>
   </View>
   <If when={url()}><Image src={url()} accessibilityLabel="原始图片" style={{height:170,width:214,objectFit:"contain"}}/></If>
   <If when={error()}><Text style={muted(12)}>{error()}</Text></If>
 </View>
}
