import {Kbd} from "nsh-longbridge";
import { actionLayout, design } from "./design";
import { Button as ActionButton, Input, Switch, type InputRef } from "nsh-longbridge";

import { searchText } from "./formControls";

import {PageHeading} from "./surfaces";
import { View, Text, Scroll, signal, computed, effect, keymap, windowSize, setColorScheme, appInfo, type JSX } from "nsh";

import {type Client, nameOf,request} from "./client";
import { Button, Icon, IconButton, text, muted, row, theme as t, dark } from "./common";
import {NavigationMenu, menuTrigger} from "./navigationMenu";
import {HubSection} from "./hub";
import {Spaces} from "./desk";

const sections=[
 {name:"通用",icon:"sliders_horizontal",id:"settings-general",keywords:"外观 主题 浅色 深色 跟随系统 对话 输入框 模型 推理强度 effort 通知 登录启动 后台服务"},
 {name:"执行者",icon:"layers",id:"open-hub",keywords:"本机连接 检测 工具 Harness ACP 登录"},
 {name:"执行者配置",icon:"settings_2",id:"hub-执行者配置",keywords:"模型 权限 项目 配置 指令"},
 {name:"Skills 与 MCP",icon:"terminal",id:"hub-Skills 与 MCP",keywords:"技能 扩展 插件 服务"},
 {name:"自动路由",icon:"git_branch",id:"hub-自动路由",keywords:"默认执行者 首选 备用 分类 规则 关键词"},
 {name:"记忆",icon:"archive",id:"settings-memory",keywords:"上下文 个人偏好 工作空间记忆 共享"},
 {name:"工作空间",icon:"folder",id:"open-spaces",keywords:"创建 切换 重命名 workspace"},
 {name:"本机存储",icon:"archive",id:"settings-storage",keywords:"附件 图片 空间 缓存 检查点 占用 清理"},
 {name:"快捷键",icon:"square_pen",id:"settings-shortcuts",keywords:"键盘 命令 快捷方式"},
 {name:"关于 Legato",icon:"circle_help",id:"settings-about",keywords:"版本 构建号 客户端 build"}
] as const;
type Category=typeof sections[number]["name"];
type Props={c:Client};

function Option(p:{id:string;label:string;hint:string;on:boolean;disabled?:boolean;change:(on:boolean)=>void}){
 return <View style={{...row,gap:18,paddingVertical:15,borderTopWidth:1,borderColor:t().line}}>
  <View style={{flex:1,gap:5}}>
   <Text style={{...text(14,500),lineHeight:20}}>{p.label}</Text>
   <Text style={{...muted(12),lineHeight:18}}>{p.hint}</Text>
  </View>
  <Switch testID={p.id} checked={p.on} disabled={p.disabled} accessibilityLabel={p.label} accessibilityHint={p.hint}
   onChange={e=>p.change(e.checked)}/>
 </View>;
}

function Appearance(){
 const menu=menuTrigger();
 // The host reports the effective theme, including changes made from the View menu.
 return <View style={{...row,paddingVertical:14,gap:8}}>
  <Text style={{...text(14,500),flex:1}}>外观</Text>
  <ActionButton variant="ghost" size="sm" ref={menu.ref} testID="settings-theme" accessibilityLabel="选择外观" onPress={menu.toggle} expanded={menu.open()}
      style={[actionLayout.row, {...row,gap:8,paddingHorizontal:10,height:design.control,backgroundColor:t().fill,borderRadius:design.radius.button}]}>
   <Icon name={dark()?"moon":"sun"} size={14}/>
   <Text style={text(13,500)}>{dark()?"深色":"浅色"}</Text>
   <Icon name="chevron_down" size={12}/>
  </ActionButton>
  <If when={menu.open()}>
   <NavigationMenu trigger={menu} align="end" width={158} items={[
    {id:"appearance-light",label:"浅色",icon:"sun",selected:!dark(),action:()=>setColorScheme("light")},
    {id:"appearance-dark",label:"深色",icon:"moon",selected:dark(),action:()=>setColorScheme("dark")},
    {id:"appearance-system",label:"跟随系统",icon:"laptop",action:()=>setColorScheme("system")}
   ]}/>
  </If>
 </View>;
}

function General(p:Props){
 const {c}=p;
 const automation=()=>c.data().automation;
 const change=(action:"notify"|"login",on:boolean)=>void c.act("auto",{action,on});
 return <View>
  <View style={{marginBottom:10}}><PageHeading title="通用"/></View>
  <Appearance/>
  <Option id="toggle-model-label" label="显示模型名称与推理强度" hint="关闭后仍可从「模型」调整。"
   on={c.showModel()} change={on=>c.showModel.set(on)}/>
  <Text style={{...muted(12,550),marginTop:24,marginBottom:9}}>通知与后台运行</Text>
  <Option id="settings-notify" label="系统通知" hint="有任务结果或需要你处理时提醒。"
   on={!!automation().notify} disabled={!c.ready()||c.pending()} change={on=>change("notify",on)}/>
  <Option id="settings-login" label="登录时启动本地服务" hint="下次登录 Mac 时自动启动。关闭窗口后，任务仍可继续。"
   on={automation().login} disabled={!c.ready()||c.pending()} change={on=>change("login",on)}/>
 </View>;
}

const shortcuts=[
 ["新会话","⌘ N"],["搜索会话","⇧ ⌘ F"],["命令面板","⌘ K"],["模型与推理强度","⌥ M"],
 ["切换到 Codex","⌘ 1"],["切换到 Claude Code","⌘ 2"],["收件箱","⌘ I"],["自动化","⇧ ⌘ A"],
 ["本轮上下文","⇧ ⌘ I"],["工作流画布","⇧ ⌘ W"],["快速打开文件","⌘ P"],["Git 工作台","⇧ ⌘ G"],
 ["历史输入","⌃ P / ⌃ N"],["联想选择","↑ ↓ / ↵"],["收起联想","Esc"],
 ["终端","⌃ `"],["切换侧栏","⌘ B"],["设置","⌘ ,"]
];
function Shortcuts(){
 return <View>
  <View style={{marginBottom:13}}><PageHeading title="快捷键"/></View>
  <Each of={shortcuts}>{item=>
   <View style={{...row,paddingVertical:10,gap:12,borderBottomWidth:1,borderColor:t().line}}>
    <Text style={{...text(13),flex:1}}>{item()[0]}</Text>
    <Kbd>{item()[1]}</Kbd>
   </View>
  }</Each>
 </View>;
}

type Disk={physical:number;images:number;versions:number;messages:number;points:number;candidates:number;cleaned:number};
function StoragePanel(p:Props){
 const {c}=p,usage=signal<Disk|null>(null),confirm=signal(false),note=signal(""),working=signal(false);
 const bytes=(n:number)=>n>1048576?(n/1048576).toFixed(1)+" MB":n>1024?(n/1024).toFixed(1)+" KB":n+" B";
 async function load(clean=false){
   working.set(true);
   try{
     const res=await request<Disk>("storage",{_space:c.desk().id,clean});
     usage.set(res);confirm.set(false);
     note.set(clean?"已回收 "+bytes(res.cleaned)+"，释放的数据库空间可供后续写入。":"");
   }catch(e){note.set((e as Error).message)}finally{working.set(false)}
 }
 void load();
 return <View style={{gap:14}}>
  <Text style={muted(13)}>当前工作空间 · {c.here()}</Text>
  <If when={usage()}>{d=><View style={{gap:12}}>
   <Text style={text(17,550)}>数据库与日志　{bytes(d().physical)}</Text>
   <Each of={[["消息正文",d().messages],["图片附件",d().images],["检查点版本 · "+d().points+" 个检查点",d().versions],["项目候选副本 · 数据库外",d().candidates]] as [string,number][]}>{item=>
     <View style={{...row,paddingVertical:7,borderBottomWidth:1,borderColor:t().line}}><Text style={{...text(13),flex:1}}>{item()[0]}</Text><Text style={muted(13)}>{bytes(item()[1])}</Text></View>
   }</Each>
   <Text style={{...muted(12),lineHeight:18}}>分项按内容大小估算。保留所有对话、检查点和副本。清理仅回收超过一小时且没有草稿、任务或历史记录引用的图片，不影响原文件。</Text>
   <View style={{...row,gap:8}}>
    <Button id="refresh-disk" disabled={working()} label={confirm()?"取消":"刷新"} action={()=>confirm()?confirm.set(false):void load()}/>
    <Button id="clean-disk" disabled={working()} label={confirm()?"确认回收":"清理未引用的附件…"} action={()=>confirm()?void load(true):confirm.set(true)}/>
   </View>
  </View>}</If>
  <Text style={muted(12)}>{working()?"正在核对本机存储…":note()}</Text>
 </View>
}

function About(){
 const app=appInfo();
 return <View style={{gap:14}}>
  <PageHeading title="关于 Legato"/>
  <View selectable style={{gap:6}}>
   <Text style={text(14,500)}>Legato {app.version||""}{app.build!=null?" ("+app.build+")":""}</Text>
   <Text style={muted(13)}>{app.id}</Text>
  </View>
 </View>;
}

export function Settings(p:Props&{children:JSX.Element}){
 const {c}=p;
 const pending=()=>c.data().pendingMemory.filter(m=>m.scope==="user").length;
 const from=c.pages().at(-1);
 const selected=signal<Category>(from==="hub"||from==="desk"||pending()?"记忆":"通用");
 // Preserve unfinished memory and workspace edits while browsing preferences.
 const kept=signal<Category[]>([]);
 const panes=computed(()=>[...new Set([...kept(),selected()])]);
 let search:InputRef|undefined;
 const query=signal(""),focus=signal(false),composing=signal(false);
 const narrow=computed(()=>windowSize().width-(c.visibleSide()?244:0)<720);
 const matches=computed(()=>{
  const words=query().toLowerCase().trim().split(/\s+/);
  return sections.filter(s=>{
   if(!query().trim()&&s.name==="执行者配置")return false;
   const extra=s.name==="执行者"?c.data().hub.map(a=>nameOf(a.id)).join(" "):s.name==="快捷键"?shortcuts.flat().join(" "):"";
   const index=[s.name,s.keywords,extra].join(" ").toLowerCase();
   return words.every(word=>index.includes(word));
  });
 });
 const active=(name:Category)=>selected()===name||(!query().trim()&&selected()==="执行者配置"&&name==="执行者");
 function choose(name:Category){
  const old=selected();
  if((old==="记忆"||old==="工作空间")&&!kept().includes(old))kept.set([...kept(),old]);
  if(focus())search?.blur();
  selected.set(name);query.set("");
 }
 effect(()=>{
  if(focus()&&query()&&!composing()&&!c.launcher())return keymap.bind({escape:()=>query.set("")},{when:"always",forFocus:true});
 });

 return <View style={{flex:1,width:"100%",maxWidth:958,alignSelf:"center",flexDirection:"row",
    paddingTop:narrow()?14:25,paddingHorizontal:narrow()?16:36,gap:narrow()?18:42}}>
  <View style={{width:narrow()?145:181,gap:14}}>
   <View style={{...row,gap:7,height:33,paddingLeft:10,paddingRight:4,borderRadius:design.radius.field,borderWidth:1,
     backgroundColor:t().fill,borderColor:focus()?t().primary:"transparent"}}>
    <Icon name="search" size={15}/>
    <Input cleanable={false} variant="unstyled" testID="settings-search" ref={v=>search=v} accessibilityLabel="搜索设置" value={query()} placeholder="搜索设置" autoCorrect={false}
     onChange={e=>query.set(e.value)} onCompositionChange={e=>composing.set(e.composing)}
     onFocus={()=>focus.set(true)} onBlur={()=>focus.set(false)}
     onSubmit={()=>{if(!composing()&&matches()[0])choose(matches()[0].name)}}
     style={searchText(30)}/>
    <If when={query()}><IconButton id="settings-clear" label="清除搜索" icon="x" size={13} action={()=>{query.set("");search?.focus()}}/></If>
   </View>
   <Scroll keyboardShouldPersistTaps="handled" style={{flex:1}} contentStyle={{gap:2,paddingBottom:24}}>
    <If when={!matches().length}><Text style={{...muted(13),padding:9}}>没有匹配的设置</Text></If>
    <Each of={matches()} key={x=>x.id}>{s=>
     <ActionButton variant="ghost" size="sm" testID={s().id} accessibilityLabel={s().name} onPress={()=>choose(s().name)} selected={active(s().name)}
      style={[actionLayout.row, {...row,height:narrow()?34:37,gap:9,paddingHorizontal:10,
       marginTop:!query()&&s().name==="快捷键"?15:0,backgroundColor:active(s().name)?t().faint:"transparent"}]}>
      <Icon name={s().icon} size={15} color={active(s().name)?t().primary:t().muted}/>
      <Text style={{...text(13,active(s().name)?580:460,active(s().name)?t().primary:t().copy),numberOfLines:1,flex:1}}>{s().name}</Text>
      <If when={s().name==="记忆"&&pending()}><Text style={text(12,550,t().primary)}>{pending()}</Text></If>
     </ActionButton>
    }</Each>
   </Scroll>
  </View>
  <View style={{flex:1,minWidth:0}}>
   <Each of={panes()} key={name=>name}>{name=>
    <View style={{position:"absolute",left:0,right:0,top:0,bottom:0,display:selected()===name()?"flex":"none"}}>
    <Scroll keyboardShouldPersistTaps="handled" style={{flex:1}} contentStyle={{paddingTop:3,paddingBottom:40,paddingRight:6}}>
     <If when={name()==="通用"}><General c={c}/></If>
     <If when={name()==="记忆"}>{p.children}</If>
     <If when={name()==="工作空间"}><Spaces c={c} embedded/></If>
     <If when={name()==="本机存储"}><StoragePanel c={c}/></If>
     <If when={name()==="快捷键"}><Shortcuts/></If>
     <If when={name()==="关于 Legato"}><About/></If>
     <If when={["执行者","执行者配置","Skills 与 MCP","自动路由"].includes(name())}>
      <If when={name()==="执行者"||name()==="执行者配置"}>
       <View style={{...row,gap:5,marginBottom:12}}>
        <Button label="本机连接" primary={name()==="执行者"} action={()=>choose("执行者")}/>
        <Button id={query().trim()?"settings-config-tab":"hub-执行者配置"} label="模型与权限" primary={name()==="执行者配置"} action={()=>choose("执行者配置")}/>
       </View>
      </If>
      <HubSection c={c} tab={name()}/>
     </If>
    </Scroll>
    </View>
   }</Each>
  </View>
 </View>;
}
