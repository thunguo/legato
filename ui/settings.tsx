import {Kbd} from "nsh-longbridge";
import { actionLayout, design } from "./design";
import { Button as ActionButton, Input, Switch, type InputRef } from "nsh-longbridge";

import { searchText } from "./formControls";

import {PageHeading} from "./surfaces";
import { View, Text, Scroll, signal, computed, effect, linkedSignal, keymap, windowSize, setColorScheme, appInfo, type JSX } from "nsh";

import {type Client, nameOf,request} from "./client";
import {locale, setLocale, tr} from "./i18n/index.ts";
import {v2DaemonStatus,v2DefaultIsolation,v2SetDefaultIsolation,v2SuggestedMemoryCount} from "./v2Bridge";
import {setSystemNotificationsEnabled,systemNotificationsEnabled} from "./systemNotify";
import type {IsolationMode} from "./generated/protocol.ts";
import { Button, Icon, IconButton, text, muted, row, theme as t, dark } from "./common";
import {NavigationMenu, menuTrigger} from "./navigationMenu";
import {HubSection} from "./hub";
import {CapabilitiesPanel} from "./capabilities";
import {ProvidersPanel} from "./providers";
import {AutoRoutingPanel} from "./autoRouting";
import {Spaces} from "./desk";

const sections=[
 {name:"通用",en:"General",icon:"sliders_horizontal",id:"settings-general",keywords:"外观 主题 浅色 深色 语言 English 中文 跟随系统 对话 输入框 模型 推理强度 effort 通知 登录启动 后台服务 appearance theme language focus isolation"},
 {name:"执行者",en:"Agents",icon:"layers",id:"open-hub",keywords:"本机连接 检测 工具 Harness ACP 登录 agents probe install login"},
 {name:"供应商与网关",en:"Providers & Gateway",icon:"shield_check",id:"settings-providers",keywords:"第三方 API Key 中转站 网关 Coding Plan 套餐 Ollama LM Studio 本地模型 OpenRouter DeepSeek Anthropic OpenAI Gemini Kimi 智谱 火山 MiniMax 容灾 隔离 provider gateway relay vault"},
 {name:"Skills 与 MCP",en:"Skills & MCP",icon:"terminal",id:"hub-Skills 与 MCP",keywords:"技能 扩展 插件 服务 导入 严格模式 OAuth 审批 审计 skills mcp tools capabilities hub"},
 {name:"自动路由",en:"Auto-Routing",icon:"git_branch",id:"hub-自动路由",keywords:"默认执行者 首选 备用 接力链 跨订阅 限额 冷却 容灾 分类 规则 关键词 routing failover handoff"},
 {name:"记忆",en:"Rules & Memory",icon:"archive",id:"settings-memory",keywords:"规则 记忆 个人 工作区 AGENTS.md 团队共享 仅自己 rules memory"},
 {name:"工作空间",en:"Workspaces",icon:"folder",id:"open-spaces",keywords:"创建 切换 重命名 workspace workspaces"},
 {name:"本机存储",en:"Local Storage",icon:"archive",id:"settings-storage",keywords:"附件 图片 空间 缓存 检查点 占用 清理 storage"},
 {name:"快捷键",en:"Shortcuts",icon:"square_pen",id:"settings-shortcuts",keywords:"键盘 命令 快捷方式 shortcuts keymap"},
 {name:"关于 Legato",en:"About Legato",icon:"circle_help",id:"settings-about",keywords:"版本 构建号 客户端 build about daemon"}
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
  <Text style={{...text(14,500),flex:1}}>{tr("外观","Appearance")}</Text>
  <ActionButton variant="ghost" size="sm" ref={menu.ref} testID="settings-theme" accessibilityLabel={tr("选择外观","Select Appearance")} onPress={menu.toggle} expanded={menu.open()}
      style={[actionLayout.row, {...row,gap:8,paddingHorizontal:10,height:design.control,backgroundColor:t().fill,borderRadius:design.radius.button}]}>
   <Icon name={dark()?"moon":"sun"} size={14}/>
   <Text style={text(13,500)}>{dark()?tr("深色","Dark"):tr("浅色","Light")}</Text>
   <Icon name="chevron_down" size={12}/>
  </ActionButton>
  <If when={menu.open()}>
   <NavigationMenu trigger={menu} align="end" width={158} items={[
    {id:"appearance-light",label:tr("浅色","Light"),icon:"sun",selected:!dark(),action:()=>setColorScheme("light")},
    {id:"appearance-dark",label:tr("深色","Dark"),icon:"moon",selected:dark(),action:()=>setColorScheme("dark")},
    {id:"appearance-system",label:tr("跟随系统","System"),icon:"laptop",action:()=>setColorScheme("system")}
   ]}/>
  </If>
 </View>;
}

function General(p:Props){
 const {c}=p;
 const automation=()=>c.data().automation;
 const change=(action:"notify"|"login",on:boolean)=>void c.act("auto",{action,on});
 const langMenu=menuTrigger();
 const isoMenu=menuTrigger();
 const iso=signal<IsolationMode>(v2DefaultIsolation());
 const isoLabel=(m:IsolationMode)=>m==="worktree_cow"?tr("Worktree 隔离","Worktree Isolation"):m==="read_only"?tr("只读分析","Read-Only"):tr("直写快照","Direct Snapshot");
 const pickIso=(m:IsolationMode)=>{iso.set(m);v2SetDefaultIsolation(m)};
 return <View>
  <View style={{marginBottom:10}}><PageHeading title={tr("通用","General")}/></View>
  <Appearance/>
  <View style={{...row,paddingVertical:14,gap:8,borderTopWidth:1,borderColor:t().line}}>
   <View style={{flex:1,gap:4}}>
    <Text style={text(14,500)}>{tr("界面语言","Language")}</Text>
    <Text style={muted(12)}>{tr("即时切换简体中文与英文界面及错误提示。","Switch immediately between Simplified Chinese and English.")}</Text>
   </View>
   <ActionButton variant="ghost" size="sm" ref={langMenu.ref} testID="settings-language" accessibilityLabel={tr("选择界面语言","Select Language")} onPress={langMenu.toggle} expanded={langMenu.open()}
       style={[actionLayout.row, {...row,gap:8,paddingHorizontal:10,height:design.control,backgroundColor:t().fill,borderRadius:design.radius.button}]}>
    <Text style={text(13,500)}>{locale()==="zh-CN"?"简体中文":"English"}</Text>
    <Icon name="chevron_down" size={12}/>
   </ActionButton>
   <If when={langMenu.open()}>
    <NavigationMenu trigger={langMenu} align="end" width={168} items={[
     {id:"lang-zh",label:"简体中文",hint:"zh-CN",selected:locale()==="zh-CN",action:()=>setLocale("zh-CN")},
     {id:"lang-en",label:"English",hint:"en-US",selected:locale()==="en-US",action:()=>setLocale("en-US")}
    ]}/>
   </If>
  </View>
  <Option id="toggle-focus-mode" label={tr("专注模式","Focus Mode")} hint={tr("隐藏工作流画布、右侧工作面板与底部终端，只保留纯粹的对话与创作界面。随时可在顶栏菜单切回工程模式。","Hide Workflow canvas, right workspace panel, and terminal dock for a calm writing and chat view. Switch back anytime from the header menu.")}
   on={c.focusMode()} change={on=>c.setFocusMode(on)}/>
  <View style={{...row,paddingVertical:14,gap:8,borderTopWidth:1,borderColor:t().line}}>
   <View style={{flex:1,gap:4}}>
    <Text style={text(14,500)}>{tr("默认代码执行隔离","Default Execution Isolation")}</Text>
    <Text style={muted(12)}>{tr("决定执行者修改项目文件时的保护策略，多模型对比默认自动隔离。","Protection strategy when agents edit workspace files. Multi-agent Compare auto-isolates.")}</Text>
   </View>
   <ActionButton variant="ghost" size="sm" ref={isoMenu.ref} testID="settings-isolation" accessibilityLabel={tr("默认代码执行隔离","Default Execution Isolation")} onPress={isoMenu.toggle} expanded={isoMenu.open()}
       style={[actionLayout.row, {...row,gap:8,paddingHorizontal:10,height:design.control,backgroundColor:t().fill,borderRadius:design.radius.button}]}>
    <Icon name="shield_check" size={14}/>
    <Text style={text(13,500)}>{isoLabel(iso())}</Text>
    <Icon name="chevron_down" size={12}/>
   </ActionButton>
   <If when={isoMenu.open()}>
    <NavigationMenu trigger={isoMenu} align="end" width={224} items={[
     {id:"iso-direct",label:tr("直写快照（推荐）","Direct Snapshot (Recommended)"),hint:tr("自动快照","Snapshot"),selected:iso()==="direct_snapshot",action:()=>pickIso("direct_snapshot")},
     {id:"iso-worktree",label:tr("Worktree 隔离","Worktree Isolation"),hint:tr("独立副本","CoW"),selected:iso()==="worktree_cow",action:()=>pickIso("worktree_cow")},
     {id:"iso-readonly",label:tr("只读分析","Read-Only Analysis"),hint:tr("不写磁盘","Read-only"),selected:iso()==="read_only",action:()=>pickIso("read_only")}
    ]}/>
   </If>
  </View>
  <Option id="toggle-model-label" label={tr("显示模型名称与推理强度","Show Model & Reasoning Effort")} hint={tr("关闭后仍可从「模型」调整。","You can still adjust them anytime from the model picker.")}
   on={c.showModel()} change={on=>c.showModel.set(on)}/>
  <Text style={{...muted(12,550),marginTop:24,marginBottom:9}}>{tr("通知与后台运行","Notifications & Background")}</Text>
  <Option id="settings-notify" label={tr("系统通知","System Notifications")} hint={tr("应用在后台时，有待办审批或任务完成摘要通过 macOS 系统通知提醒。","Deliver macOS notifications for pending decisions and completed summaries while Legato is in the background.")}
   on={systemNotificationsEnabled()} change={on=>{setSystemNotificationsEnabled(on);if(c.ready()&&!c.pending())change("notify",on)}}/>
  <Option id="settings-login" label={tr("登录时启动本地服务","Start Local Daemon at Login")} hint={tr("下次登录 Mac 时自动启动。关闭窗口后，任务仍可继续。","Keep legatod running in the background after closing the window.")}
   on={automation().login} disabled={!c.ready()||c.pending()} change={on=>change("login",on)}/>
 </View>;
}

const shortcuts=[
 ["新会话","⌘ N"],["搜索会话","⇧ ⌘ F"],["命令面板","⌘ K"],["模型与推理强度","⌥ M"],
 ["切换到 Codex","⌘ 1"],["切换到 Claude Code","⌘ 2"],["收件箱","⌘ I"],["规则与记忆","⇧ ⌘ M"],
 ["收件箱快速审批","J / K · ⌘ ↵ · ⇧ ⌘ ↵ · R"],
 ["本轮上下文","⇧ ⌘ I"],["工作流画布","⇧ ⌘ W"],["快速打开文件","⌘ P"],["Git 工作台","⇧ ⌘ G"],
 ["历史输入","⌃ P / ⌃ N"],["联想选择","↑ ↓ / ↵"],["收起联想","Esc"],
 ["终端","⌃ `"],["切换侧栏","⌘ B"],["设置","⌘ ,"]
];
function Shortcuts(){
 return <View>
  <View style={{marginBottom:13}}><PageHeading title={tr("快捷键","Shortcuts")}/></View>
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
 const st=v2DaemonStatus();
 return <View style={{gap:14}}>
  <PageHeading title={tr("关于 Legato","About Legato")}/>
  <View selectable style={{gap:6}}>
   <Text style={text(14,500)}>Legato {app.version||""}{app.build!=null?" ("+app.build+")":""}</Text>
   <Text style={muted(13)}>{app.id}</Text>
   <If when={st}>{s=>
    <View style={{gap:4,marginTop:8,paddingTop:12,borderTopWidth:1,borderColor:t().line}}>
     <Text style={text(13,550)}>{tr("本地核心服务","Local Daemon")} · legatod {s().daemon_version}</Text>
     <Text style={muted(12)}>{tr("协议","Protocol")} v{s().protocol_version} · PID {s().pid} · {tr("已就绪执行者","Ready Agents")} {s().ready_agents}</Text>
     <Text style={muted(12)}>Socket: {s().socket_path}</Text>
     <Text style={muted(12)}>{tr("数据库","Database")}: {s().db_path}</Text>
    </View>
   }</If>
  </View>
 </View>;
}

export function Settings(p:Props&{children:JSX.Element}){
 const {c}=p;
 const pending=()=>{c.data();return v2SuggestedMemoryCount();};
 const from=c.pages().at(-1);
 const fallback:Category=from==="desk"||pending()?"记忆":"通用";
 const isCategory=(name:string):name is Category=>sections.some(s=>s.name===name);
 const selected=linkedSignal<Category>(()=>{
  const {section}=c.settingsTarget();
  return isCategory(section)?section:fallback;
 });
 // Preserve unfinished memory and workspace edits while browsing preferences.
 const kept=signal<Category[]>([]);
 const panes=computed(()=>[...new Set([...kept(),selected()])]);
 let search:InputRef|undefined;
 const query=signal(""),focus=signal(false),composing=signal(false);
 const narrow=computed(()=>windowSize().width-(c.visibleSide()?244:0)<720);
 const matches=computed(()=>{
  const words=query().toLowerCase().trim().split(/\s+/);
  return sections.filter(s=>{
   const extra=s.name==="执行者"?c.data().hub.map(a=>nameOf(a.id)).join(" "):s.name==="快捷键"?shortcuts.flat().join(" "):"";
   const index=[s.name,s.keywords,extra].join(" ").toLowerCase();
   return words.every(word=>index.includes(word));
  });
 });
 const active=(name:Category)=>selected()===name;
 function choose(name:Category){
  const old=selected();
  if((old==="记忆"||old==="工作空间")&&!kept().includes(old))kept.set([...kept(),old]);
  if(focus())search?.blur();
  c.settingsSection.set(name);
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
    <Input cleanable={false} variant="unstyled" testID="settings-search" ref={v=>search=v} accessibilityLabel={tr("搜索设置","Search settings")} value={query()} placeholder={tr("搜索设置","Search settings")} autoCorrect={false}
     onChange={e=>query.set(e.value)} onCompositionChange={e=>composing.set(e.composing)}
     onFocus={()=>focus.set(true)} onBlur={()=>focus.set(false)}
     onSubmit={()=>{if(!composing()&&matches()[0])choose(matches()[0].name)}}
     style={searchText(30)}/>
    <If when={query()}><IconButton id="settings-clear" label={tr("清除搜索","Clear search")} icon="x" size={13} action={()=>{query.set("");search?.focus()}}/></If>
   </View>
   <Scroll keyboardShouldPersistTaps="handled" style={{flex:1}} contentStyle={{gap:2,paddingBottom:24}}>
    <If when={!matches().length}><Text style={{...muted(13),padding:9}}>{tr("没有匹配的设置","No matching settings")}</Text></If>
    <Each of={matches()} key={x=>x.id}>{s=>
     <ActionButton variant="ghost" size="sm" testID={s().id} accessibilityLabel={s().name==="记忆"?tr("规则与记忆","Rules & Memory"):tr(s().name,s().en)} onPress={()=>choose(s().name)} selected={active(s().name)}
      style={[actionLayout.row, {...row,height:narrow()?34:37,gap:9,paddingHorizontal:10,borderRadius:design.radius.button,
       marginTop:!query()&&s().name==="快捷键"?15:0,backgroundColor:active(s().name)?t().faint:"transparent"}]}>
      <Icon name={s().icon} size={15} color={active(s().name)?t().primary:t().muted}/>
      <Text style={{...text(13,active(s().name)?580:460,active(s().name)?t().primary:t().copy),numberOfLines:1,flex:1}}>{s().name==="记忆"?tr("规则与记忆","Rules & Memory"):tr(s().name,s().en)}</Text>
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
     <If when={name()==="执行者"}><HubSection c={c}/></If>
     <If when={name()==="供应商与网关"}><ProvidersPanel c={c}/></If>
     <If when={name()==="Skills 与 MCP"}><CapabilitiesPanel c={c}/></If>
     <If when={name()==="自动路由"}><AutoRoutingPanel c={c}/></If>
     <If when={name()==="记忆"}>{p.children}</If>
     <If when={name()==="工作空间"}><Spaces c={c} embedded/></If>
     <If when={name()==="本机存储"}><StoragePanel c={c}/></If>
     <If when={name()==="快捷键"}><Shortcuts/></If>
     <If when={name()==="关于 Legato"}><About/></If>
    </Scroll>
    </View>
   }</Each>
  </View>
 </View>;
}
