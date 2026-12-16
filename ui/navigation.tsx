import { Text, View, Scroll, effect, signal, computed, setColorScheme, platform } from "nsh";
import {dragReference} from "./references";
import { Input } from "nsh/base";
import { Menu, type MenuItem } from "nsh/desktop";
import { type Client, type Session, nameOf, folderName, states } from "./client";
import { theme as t, Icon, IconButton, text, muted, row, dark } from "./common";
import type { IconName } from "./icons";

export function navigation(c:Client) {
  function search() { if(!c.visibleSide())c.panel.set(false);c.side.set(true);c.searching.set(true); }
  function newChat(cwd:string|null=null) {c.switchTo(0,cwd);}
  function toggle() {if(c.flowVisible()&&!c.visibleSide()){c.wf.open.set(false);c.side.set(true);return;}if(c.side()&&!c.visibleSide()){c.panel.set(false);}else c.side.update(s=>!s);}
  function toggleTheme() {setColorScheme(dark()?"light":"dark");}
  function project() {if(c.sid())newChat();c.pick();}
  function device() {
    const s=c.data();
    void Menu.popup([
      {label:s.worker?(s.draining?"正在停止服务":"Runtime 正在运行"):"首次发送时自动启动服务",disabled:true},
      {type:"separator"},
      ...c.agents().map(h=>({label:nameOf(h)+" · "+(c.unavailable(h)||"已安装"),disabled:true})),
      {label:"管理执行者…",onSelect:()=>c.go("hub")},
      {label:"重新检测",onSelect:()=>void c.refresh(true)},
      {type:"separator"},
      {label:s.worker?"完成当前任务后停止服务":"启动本地服务",disabled:s.draining,onSelect:()=>void c.act(s.worker?"stop":"start")}
    ]);
  }
  if(platform.os==="macos") {
    const sep={type:"separator"} as const;
    const menus:MenuItem[]=[
      {label:"Legato",submenu:[{role:"about"},sep,{label:"设置…",shortcut:"mod+,",onSelect:()=>c.go("personal")},sep,{role:"hide"},{role:"hideOthers"},{role:"showAll"},sep,{role:"quit"}]},
      {label:"文件",submenu:[{label:"新会话",shortcut:"mod+n",onSelect:()=>newChat()},
        {label:"选择项目…",shortcut:"mod+o",onSelect:project},sep,{role:"close"}]},
      {label:"编辑",submenu:[{role:"undo"},{role:"redo"},sep,{role:"cut"},{role:"copy"},{role:"paste"},{role:"selectAll"},sep,
        {label:"搜索会话",shortcut:"mod+shift+f",onSelect:search},
        {label:"命令面板",shortcut:"mod+k",onSelect:()=>c.launcher.set("all")},
        {label:"快速打开文件",shortcut:"mod+p",onSelect:()=>c.launcher.set("files")}]},
      {label:"会话",submenu:[{label:"收件箱",shortcut:"mod+i",onSelect:()=>c.go("inbox")},
        {label:"运行中",onSelect:()=>c.go("running")},{label:"自动化",shortcut:"mod+shift+a",onSelect:()=>c.go("automation")},{label:"通知",onSelect:()=>c.go("notifications")},sep,
        {label:"本轮上下文",shortcut:"mod+shift+i",onSelect:c.inspector},
        {label:"工作流画布",shortcut:"mod+shift+w",onSelect:c.toggleFlow},
        {label:"新建工作流",onSelect:()=>c.planWith(0)},
        {label:"切换到 Codex",shortcut:"mod+1",onSelect:()=>c.select("codex")},
        {label:"切换到 Claude Code",shortcut:"mod+2",onSelect:()=>c.select("claude")},
        {label:"Codex 计划模式",onSelect:()=>c.select("codex",true)}]},
      {label:"视图",submenu:[
        {label:"Git 工作台",shortcut:"mod+shift+g",onSelect:()=>{if(c.cwd()){c.go("chat");c.show("git")}else c.pick()}},
        {label:"终端",shortcut:"ctrl+`",onSelect:()=>{if(c.cwd()){c.go("chat");c.consoleOpen.update(v=>!v)}else c.pick()}},
        {label:"切换侧栏",shortcut:"mod+b",onSelect:toggle},sep,
        {label:"跟随系统",onSelect:()=>setColorScheme("system")},
        {label:"浅色",onSelect:()=>setColorScheme("light")},{label:"深色",onSelect:()=>setColorScheme("dark")},sep,{role:"toggleFullScreen"}]},
      {label:"窗口",submenu:[{role:"minimize"},{role:"zoom"}]},
    ];
    Menu.setApplicationMenu(menus);
  }
  return {newChat,search,toggle,toggleTheme,device,project};
}
type Props={c:Client;nav:ReturnType<typeof navigation>};

export function Sidebar(p:Props) {
  const {c,nav}=p;
  const closed=signal<string[]>([]);
  const collapsed=(path:string)=>closed().includes(path)===c.data().sessions.some(s=>s.cwd===path);
  const recent=computed(()=>c.sessions().filter(s=>!s.cwd));
  const status=()=>c.data().draining?"停止中":c.data().worker?"运行中":"待机";
  const group={...row,height:30,marginTop:22,paddingLeft:12,paddingRight:4,justifyContent:"space-between"} as const;
  const selected=(active:boolean)=>({
    backgroundColor:active?t().selected:"transparent",
    borderColor:active?t().line:"transparent",borderWidth:1,
    boxShadow:active?"0 1px 2px #00000008":"none",
  });
  function NavItem(q:{label:string;icon:IconName;action:()=>void;active:boolean;count?:number;keyHint?:string}) {
    return <View role="button" onPress={()=>q.action()} accessibilityLabel={q.label} accessibilityState={{selected:q.active}}
      style={{...row,...selected(q.active),borderRadius:10,height:37,paddingHorizontal:11,gap:11}}
      hoverStyle={{backgroundColor:q.active?t().selected:t().hover}}>
      <Icon name={q.icon} size={17} color={q.active?t().blue:t().copy}/>
      <Text style={{...text(14,q.active?600:500),flex:1}}>{q.label}</Text>
      <If when={q.keyHint}><Text style={muted(11)}>{q.keyHint}</Text></If>
      <If when={q.count}><View style={{paddingHorizontal:5,borderRadius:10,backgroundColor:q.icon==="inbox"?"#345ddd":"transparent",minWidth:18,height:18,justifyContent:"center"}}>
        <Text style={{...text(11,600,q.icon==="inbox"?"#ffffff":t().muted),textAlign:"center"}}>{q.count}</Text>
      </View></If>
    </View>;
  }
  function projectLabel(path:string) {
    const branch=c.desk().branches.find(b=>b.kind!=="dialog"&&(c.data().sessions.some(s=>s.session===b.session&&s.cwd===path)||c.desk().links.some(l=>l.session===b.session&&l.path===path)));
    if(!branch)return folderName(path);
    return folderName(path)+(branch.kind==="history"?" · 历史副本":" · 工作副本");
  }
  function History(q:{items:Session[];inset?:boolean;link?:string}) {
    return <Each of={q.items} key={s=>s.session}>{s=>{
      const active=()=>c.sid()===s().session&&c.page()==="chat"&&(!q.link||q.link===s().cwd);
      const job=()=>c.data().active.find(a=>a.session===s().session);
      const source=()=>({kind:"session" as const,session:s().session});
      const drag=dragReference(c,source);
      return <View {...drag} onContextMenu={()=>void Menu.popup([{label:"引用到当前会话",onSelect:()=>c.pin(source())}])} testID={q.link&&q.link!==s().cwd?"linked-"+q.link+"-"+s().session:"session-"+s().session} role="button" onPress={()=>c.switchTo(s().session)} tooltip={s().title}
        accessibilityLabel={s().title} style={{...row,...selected(active()),borderRadius:9,paddingLeft:q.inset?38:11,
          paddingRight:10,height:34,gap:6}} hoverStyle={{backgroundColor:active()?t().selected:t().hover}}>
        <Text style={{...text(13,active()?550:400,t().copy),numberOfLines:1,flex:1}}>{s().title}</Text>
        <If when={c.desk().branches.some(b=>b.session===s().session)}><Icon name="git_branch" size={13}/></If>
        <If when={job()}>{a=><View tooltip={states[a().state]}><Icon name={a().state==="waiting"?"inbox":"activity"}
          size={14} color={a().state==="waiting"?t().orange:t().blue}/></View>}</If>
      </View>;
    }}</Each>;
  }
  return <View macos={{backdrop:{material:"sidebar",blending:"behindWindow"}}}
    style={{width:244,backgroundColor:t().side,borderRightWidth:1,borderColor:t().line,paddingHorizontal:11}}>
    <View desktop={{windowDrag:true}} style={{...row,height:58,justifyContent:"flex-end",gap:5,paddingRight:2}}>
      <IconButton id="search" icon="search" label="搜索会话  ⇧⌘F" action={nav.search}/>
      <IconButton icon="panel_left" label="收起侧栏  ⌘B" action={nav.toggle}/>
    </View>
    <If when={c.desk().places.length>1}>
      <View testID="switch-space" role="button" onPress={()=>void Menu.popup([...c.desk().places.map(p=>({label:p.name+(p.waiting?" · "+p.waiting:""),checked:p.id===c.desk().id,onSelect:()=>{if(p.id!==c.desk().id)void c.switchSpace(p.id);}})),{type:"separator"},{label:"管理工作空间…",onSelect:()=>c.manage("空间")}])} style={{...row,height:34,paddingHorizontal:12,borderRadius:9,gap:9}} hoverStyle={{backgroundColor:t().hover}}>
        <Icon name="layers"/><Text style={{...text(14,580),flex:1,numberOfLines:1}}>{c.here()}</Text><Icon name="chevron_down" size={12}/>
      </View>
    </If>
    <If when={c.searching()}>
      <View style={{...row,marginBottom:8,backgroundColor:t().raised,borderRadius:9,paddingLeft:9,borderColor:t().border,borderWidth:1}}>
        <Icon name="search" size={14}/>
        <Input testID="query" autoFocus value={c.query()} placeholder="搜索会话或项目" onChange={e=>c.query.set(e.value)}
          style={{...text(),flex:1,backgroundColor:"transparent",height:32,paddingHorizontal:6,placeholderColor:t().muted}}/>
        <IconButton icon="x" label="结束搜索" action={()=>{c.query.set("");c.searching.set(false);}}/>
      </View>
    </If>
    <View style={{marginTop:4}}>
      <NavItem label="新会话" icon="square_pen" active={c.page()==="chat"&&!c.sid()} keyHint="⌘ N" action={()=>nav.newChat()}/>
      <NavItem label="收件箱" icon="inbox" active={c.page()==="inbox"} count={c.badge()} action={()=>c.go("inbox")}/>
      <NavItem label="运行中" icon="activity" active={c.page()==="running"} count={c.runningCount()} action={()=>c.go("running")}/>
      <NavItem label="自动化" icon="timer" active={c.page()==="automation"} action={()=>c.go("automation")}/>
      <NavItem label="通知" icon="bell" active={c.page()==="notifications"} count={c.data().automation.notes.filter(n=>!n.seen).length} action={()=>c.go("notifications")}/>
    </View>
    <Scroll style={{flex:1}} contentStyle={{paddingBottom:18}}>
      <View style={group}><Text style={muted(12,550)}>项目</Text>
        <IconButton icon="plus" label="选择项目  ⌘O" action={nav.project} size={15}/>
      </View>
      <Each of={c.projects()}>{folder=>
        <View>
          <View style={{...row,height:34,paddingLeft:12,paddingRight:4,gap:4,borderRadius:9,backgroundColor:c.page()==="project"&&c.projectRoot()===folder()?t().selected:"transparent"}} hoverStyle={{backgroundColor:t().hover}}>
            <View role="button" testID={"home-"+folderName(folder())} tooltip={folder()} style={{...row,gap:10,flex:1,height:34}} onPress={()=>c.openProject(folder())}>
              <Icon name={collapsed(folder())?"folder":"folder_open"}/>
              <Text style={{...text(13,550),numberOfLines:1,flex:1}}>{projectLabel(folder())}</Text>
            </View>
            <IconButton icon={collapsed(folder())?"chevron_right":"chevron_down"} size={13} label="展开或折叠项目" action={()=>closed.update(a=>a.includes(folder())?a.filter(v=>v!==folder()):[...a,folder()])}/>
          </View>
          <If when={!collapsed(folder())||c.query()}>
            <History link={folder()} items={c.sessions().filter(s=>s.cwd===folder()||c.desk().links.some(l=>l.session===s.session&&l.path===folder()))} inset/>
          </If>
        </View>
      }</Each>
      <If when={!c.projects().length&&!c.query()}>
        <View style={{...row,gap:10,paddingLeft:12,height:34,borderRadius:9}} role="button" onPress={nav.project} hoverStyle={{backgroundColor:t().hover}}>
          <Icon name="folder"/><Text style={muted(13)}>打开文件夹</Text>
        </View>
      </If>
      <View style={group}><Text style={muted(12,550)}>{c.archives()?"已归档":"最近会话"}</Text>
        <IconButton label={c.archives()?"返回最近会话":"显示已归档会话"} icon={c.archives()?"chevron_left":"archive"} size={14} action={()=>c.archives.update(v=>!v)}/>
      </View>
      <History items={recent()}/>
      <If when={!recent().length&&(!c.query()||!c.sessions().length)}>
        <Text style={{...muted(12),marginLeft:12,marginTop:7}}>{c.query()?"没有匹配的会话":"暂无会话"}</Text>
      </If>
    </Scroll>
    <View style={{...row,marginBottom:12,height:36,gap:6}}>
      <View role="button" testID="device" onPress={nav.device} hoverStyle={{backgroundColor:t().hover}} style={{...row,flex:1,gap:9,paddingHorizontal:11,height:34,borderRadius:9}}>
        <View><Icon name="laptop" size={17} color={t().ink}/><View style={{position:"absolute",bottom:-1,right:-2,width:8,height:8,borderRadius:5,
          backgroundColor:c.data().worker?t().green:t().muted,borderColor:t().paper,borderWidth:1}}/></View>
        <Text style={text(13,500)}>本机</Text><Text style={muted(12)}>{status()}</Text><Icon name="chevron_down" size={12}/>
      </View>
      <IconButton id="settings" icon="settings_2" action={()=>c.go("personal")} label="设置与个人记忆  ⌘,"/>
    </View>
  </View>;
}

export function Header(p:Props) {
  const {c,nav}=p;
  const naming=signal(false),title=signal("");
  effect(()=>{c.sid();naming.set(false)});
  function rename(){
    if(!title().trim())return;
    void c.act("rename",{session:c.sid(),title:title()},()=>naming.set(false));
  }
  function more(){
    void Menu.popup([
      {label:"新会话",shortcut:"mod+n",onSelect:()=>nav.newChat()},
      ...(c.sid()&&c.page()==="chat"?[
        {label:"重命名…",onSelect:()=>{title.set(c.selected()?.title??"");naming.set(true);}},
        {label:c.selected()?.archived?"取消归档":"归档会话",disabled:c.busy(),onSelect:()=>void c.act("archive",{session:c.sid(),archive:!c.selected()?.archived})},
      ]:[]),
      {label:"关联项目…",onSelect:()=>c.manage()},
      {label:"分支与检查点…",onSelect:()=>c.manage("检查点")},
      {label:"搜索消息…",onSelect:()=>c.manage("搜索")},
      {label:"根据当前输入创建自动化…",onSelect:()=>c.createRule()},
      {label:"跟随系统外观",onSelect:()=>setColorScheme("system")},
      {label:"刷新本机工具",onSelect:()=>void c.refresh(true)},
      ...(c.sid() && c.selected()?.cwd?[{label:"在同一项目中新建会话",onSelect:()=>nav.newChat(c.selected()?.cwd)}]:[]),
    ]);
  }
  function chooseProject() {
    if (!c.projects().length && !c.project()) return c.pick();
    void Menu.popup([{label:"独立会话",checked:!c.project(),onSelect:()=>c.chooseProject(null)},
      ...c.projects().map(path=>({label:path,checked:path===c.project(),onSelect:()=>c.chooseProject(path)})),
      {type:"separator"},{label:"打开文件夹…",onSelect:c.pick}]);
  }
  return <View desktop={{windowDrag:true}} style={{...row,height:58,paddingLeft:c.visibleSide()?22:90,paddingRight:20,gap:9}}>
    <If when={!c.visibleSide()}><IconButton icon="panel_left" action={nav.toggle} label="展开侧栏  ⌘B"/></If>
    <If when={c.page()!=="chat"}>
      <IconButton icon="chevron_left" label="返回会话" action={()=>c.go("chat")}/>
      <Text style={text(15,600)}>{c.page()==="desk"?"工作空间":c.page()==="automation"?"自动化":c.page()==="notifications"?"通知":c.page()==="personal"||c.page()==="hub"?"设置":c.page()==="project"?"项目主页":c.page()==="inbox"?"收件箱":"运行中"}</Text>
    </If>
    <If when={c.page()==="chat" && !c.sid()}>
      <View role="button" onPress={chooseProject} tooltip={c.project()||"可选择本地目录，也可以直接开始"}
        style={{...row,borderRadius:8,paddingHorizontal:8,height:30,gap:7,flexShrink:1}} hoverStyle={{backgroundColor:t().hover}}>
        <Icon name="folder"/><Text style={{...muted(13,500),numberOfLines:1,flexShrink:1}}>{c.project()?folderName(c.project()!):"选择项目"}</Text>
        <Icon name="chevron_down" size={12}/>
      </View>
    </If>
    <If when={c.page()==="chat"&&c.sid()}>
      <View style={{...row,gap:9,flexShrink:1}}>
        <If when={c.selected()?.cwd}>{cwd=><View role="button" onPress={()=>c.openProject(cwd())} style={{...row,gap:5}} tooltip={cwd()}><Icon name="folder" size={14}/><Text style={{...muted(),maxWidth:130,numberOfLines:1}}>{folderName(cwd())}</Text>
          <Icon name="chevron_right" size={12}/></View>}</If>
        <If when={c.desk().projects.length>1}><View role="button" onPress={()=>c.manage()}><Text style={text(12,550,t().blue)}>+{c.desk().projects.length-1}</Text></View></If>
        <If when={naming()} else={<Text style={{...text(14,550),numberOfLines:1,flexShrink:1}}>{c.selected()?.title||"会话"}</Text>}>
          <Input autoFocus value={title()} onChange={e=>title.set(e.value)} onSubmit={rename} style={{...text(14),width:150,height:30,backgroundColor:t().fill}}/>
          <IconButton icon="check" label="确认名称" action={rename}/><IconButton icon="x" label="取消重命名" action={()=>naming.set(false)}/>
        </If>
      </View>
    </If>
    <View style={{flex:1}}/>
    <IconButton id="commands" icon="search" label="命令面板  ⌘K" action={()=>c.launcher.set("all")}/>
    <If when={c.page()==="chat"&&!!c.sid()}><IconButton id="desk" icon="git_branch" label="关联项目、分支与检查点" action={()=>c.manage()}/></If>
    <If when={!c.visibleSide()}><IconButton icon="square_pen" label="新会话" action={()=>nav.newChat()}/></If>
    <If when={!c.visibleSide()&&c.badge()}><IconButton id="top-inbox" icon="inbox" label="收件箱" color={t().blue} action={()=>c.go("inbox")}/></If>
    <View style={{...row,borderRadius:18,borderColor:t().line,borderWidth:1,backgroundColor:t().raised,padding:1,boxShadow:"0 1px 4px #00000008"}}>
      <If when={c.page()==="chat"}>
        <IconButton id="flow-panel" icon="git_branch" label="工作流画布" color={c.flowVisible()?t().blue:t().muted} action={c.toggleFlow}/>
      </If>
      <If when={c.cwd()&&c.page()==="chat"}>
        <IconButton id="dock" icon="terminal" label="终端  ⌃`" color={c.consoleOpen()?t().blue:t().muted} action={()=>c.consoleOpen.update(x=>!x)}/>
        <IconButton id="work" icon="panel_right" label="工作面板" color={c.panel()?t().blue:t().muted} action={()=>{if(c.floating())c.floating.set(false);else if(c.panel())c.panel.set(false);else c.show(c.tab());}}/>
      </If>
      <IconButton id="theme" icon={dark()?"sun":"moon"} label={dark()?"切换到浅色":"切换到深色"} action={nav.toggleTheme}/>
      <IconButton icon="ellipsis" label="更多选项" action={more}/>
    </View>
  </View>;
}

