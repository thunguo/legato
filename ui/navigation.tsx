import { radii, actionLayout } from "./design";
import { Button as ActionButton, Badge, Kbd, ContextMenu, DropdownMenuItem, Input } from "nsh-longbridge";

import {Segments} from "./controls";
import { linkedSignal, Text, View, Scroll, signal, computed, effect, setColorScheme, platform } from "nsh";
import {Outline} from "./outline";
import {barHeight,controlsInset} from "./windowBar";
import {menuTrigger, NavigationMenu, type MenuRow} from "./navigationMenu";
import {dragReference} from "./references";

import { Menu, type MenuItem } from "nsh/desktop";
import { type Client, type Session, nameOf, folderName, states } from "./client";
import { locale, setLocale, toggleLocale, tr } from "./i18n/index.ts";
import {
  v2AttentionMarkRead,
  v2DaemonStatus,
  v2DiscussionsForThread,
  v2ProbeAgents,
  v2ThreadUuidForSession,
  v2Workspaces,
  v2WorktreeLeasesForThread,
} from "./v2Bridge";
import { theme as t, Icon, IconButton, text, muted, row, dark, ring } from "./common";
import type { IconName } from "./icons";

export function navigation(c:Client) {
  function search() {c.launcher.set("search")}
  function newChat(cwd:string|null=null) {c.switchTo(0,cwd);}
  function toggle() {
    const on=!c.visibleSide();c.side.set(on);c.forceSide.set(on);if(on)c.maximized.set(false);
  }
  function toggleTheme() {setColorScheme(dark()?"light":"dark");}
  const project=c.pick;
  if(platform.os==="macos") {
    effect(()=>{
      locale();
      const sep={type:"separator"} as const;
      const menus:MenuItem[]=[
        {label:"Legato",submenu:[{role:"about"},sep,{label:tr("设置…","Settings…"),shortcut:"mod+,",onSelect:()=>c.openSettings()},sep,{role:"hide"},{role:"hideOthers"},{role:"showAll"},sep,{role:"quit"}]},
        {label:tr("文件","File"),submenu:[{label:tr("新会话","New Chat"),shortcut:"mod+n",onSelect:()=>newChat()},
          {label:tr("选择项目…","Open Project…"),shortcut:"mod+o",onSelect:project},sep,{role:"close"}]},
        {label:tr("编辑","Edit"),submenu:[{role:"undo"},{role:"redo"},sep,{role:"cut"},{role:"copy"},{role:"paste"},{role:"selectAll"},sep,
          {label:tr("搜索会话","Search Chats"),shortcut:"mod+shift+f",onSelect:search},
          {label:tr("命令面板","Command Palette"),shortcut:"mod+k",onSelect:()=>c.launcher.set("all")},
          {label:tr("快速打开文件","Quick Open File"),shortcut:"mod+p",onSelect:()=>c.launcher.set("files")}]},
        {label:tr("会话","Session"),submenu:[{label:tr("收件箱","Inbox"),shortcut:"mod+i",onSelect:()=>c.go("inbox")},
          {label:tr("规则与记忆","Rules & Memory"),shortcut:"mod+shift+m",onSelect:()=>c.openSettings("记忆")},
          {label:tr("运行中","Running"),onSelect:()=>c.go("running")},sep,
          {label:tr("会话脉络","Session Overview"),shortcut:"mod+shift+o",onSelect:c.openOverviewPanel},
          {label:tr("本轮上下文","Turn Context"),shortcut:"mod+shift+i",onSelect:c.inspector},
          {label:tr("工作流画布","Workflow Canvas"),shortcut:"mod+shift+w",onSelect:c.toggleFlow},
          {label:tr("新建工作流","New Workflow"),onSelect:()=>c.planWith(0)},
          {label:tr("模型与推理强度","Models & Effort"),shortcut:"alt+m",onSelect:()=>c.openModels()},
          {label:tr("切换到 Codex","Switch to Codex"),shortcut:"mod+1",onSelect:()=>c.select("codex")},
          {label:tr("切换到 Claude Code","Switch to Claude Code"),shortcut:"mod+2",onSelect:()=>c.select("claude")},
          {label:tr("Codex 计划模式","Codex Plan Mode"),onSelect:()=>c.select("codex",true)}]},
        {label:tr("视图","View"),submenu:[
          {label:tr("Git 工作台","Git Workbench"),shortcut:"mod+shift+g",onSelect:()=>{if(c.cwd()){c.go("chat");c.show("git")}else c.pick()}},
          {label:tr("终端","Terminal"),shortcut:"ctrl+`",onSelect:()=>{if(c.cwd()){c.go("chat");c.consoleOpen.update(v=>!v)}else c.pick()}},
          {label:tr("切换专注/工程模式","Toggle Focus / Engineering Mode"),onSelect:()=>c.setFocusMode(!c.focusMode())},
          {label:tr("切换语言 (简体中文 / English)","Switch Language (中文 / English)"),onSelect:toggleLocale},
          {label:tr("切换侧栏","Toggle Sidebar"),shortcut:"mod+b",onSelect:toggle},sep,
          {label:tr("跟随系统","System Theme"),onSelect:()=>setColorScheme("system")},
          {label:tr("浅色","Light"),onSelect:()=>setColorScheme("light")},{label:tr("深色","Dark"),onSelect:()=>setColorScheme("dark")},sep,{role:"toggleFullScreen"}]},
        {label:tr("窗口","Window"),submenu:[{role:"minimize"},{role:"zoom"}]},
      ];
      Menu.setApplicationMenu(menus);
    });
  }
  return {newChat,search,toggle,toggleTheme,project};
}
type Props={c:Client;nav:ReturnType<typeof navigation>};

export function Sidebar(p:Props) {
  const {c,nav}=p;
  const spaces=menuTrigger(),device=menuTrigger();
  const closed=signal<string[]>([]);
  const collapsed=(path:string)=>closed().includes(path)===c.data().sessions.some(s=>s.cwd===path);
  const recent=computed(()=>c.sessions().filter(s=>!s.cwd));
  const status=()=>c.data().draining?tr("停止中","Stopping"):c.data().worker?tr("运行中","Running"):tr("待机","Idle");
  const group={...row,height:30,marginTop:22,paddingLeft:12,paddingRight:4,justifyContent:"space-between"} as const;
  const selected=(active:boolean)=>({
    backgroundColor:active?t().selected:undefined,
  });
  function NavItem(q:{id?:string;label:string;icon:IconName;action:()=>void;active:boolean;count?:number;dot?:boolean;keyHint?:string}) {
    return <ActionButton variant="ghost" size="sm" testID={q.id} onPress={()=>q.action()} accessibilityLabel={q.label} selected={q.active}
      style={[actionLayout.row, {...row,...selected(q.active),height:37,paddingHorizontal:11,gap:11}]}>
      <Icon name={q.icon} size={17} color={q.active?t().primary:t().copy}/>
      <Text style={{...text(14,q.active?600:500),flex:1}}>{q.label}</Text>
      <If when={q.dot}><View accessibilityLabel={tr("有未读动态","Unread activity")} style={{width:6,height:6,borderRadius:radii.round,backgroundColor:t().primary}}/></If>
      <If when={q.keyHint}><Kbd>{q.keyHint!}</Kbd></If>
      <If when={q.count}><Badge variant={q.icon==="inbox"?"default":"secondary"}>{String(q.count)}</Badge></If>
    </ActionButton>;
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
      const liveHint=computed(()=>{
        c.flowRevision();
        const tid=v2ThreadUuidForSession(s().session);
        if(!tid)return null;
        const needsRoom=v2DiscussionsForThread(tid).some(r=>r.status==="awaiting_decision");
        if(needsRoom)return {kind:"warning" as const,tip:tr("讨论室待拍板","Discussion awaiting decision")};
        const pendingCmp=v2WorktreeLeasesForThread(tid).filter(l=>l.status==="awaiting_decision").length;
        if(pendingCmp>0)return {kind:"primary" as const,count:pendingCmp,tip:tr(`${pendingCmp} 份对比方案待决策`,`${pendingCmp} compare candidate(s) pending`)};
        return null;
      });
      const source=()=>({kind:"session" as const,session:s().session});
      const drag=dragReference(c,source);
      return <ContextMenu trigger={<View {...drag} testID={q.link&&q.link!==s().cwd?"linked-"+q.link+"-"+s().session:"session-"+s().session} role="button" onPress={()=>c.switchTo(s().session)} tooltip={s().title}
        accessibilityLabel={s().title} focusVisibleStyle={ring(true)} accessibilityState={{selected:active()}} style={{...row,...selected(active()),borderRadius:radii.field,paddingLeft:q.inset?38:11,
          paddingRight:10,height:34,gap:6}} hoverStyle={{backgroundColor:active()?t().selected:t().hover}}>
        <Text style={{...text(13,active()?550:400,t().copy),numberOfLines:1,flex:1}}>{s().title}</Text>
        <If when={c.desk().branches.some(b=>b.session===s().session)}><Icon name="git_branch" size={13}/></If>
        <If when={job()} else={
          <If when={liveHint()}>{h=>
            <View testID={"session-liveness-"+s().session} tooltip={h().tip} style={{...row,gap:3,alignItems:"center"}}>
              <View style={{width:6,height:6,borderRadius:radii.round,backgroundColor:h().kind==="warning"?t().warning:t().primary}}/>
            </View>
          }</If>
        }>{a=><View tooltip={states[a().state]}><Icon name={a().state==="waiting"?"inbox":a().state==="blocked"||a().state==="queued"?"clock_3":"activity"}
          size={14} color={a().state==="waiting"?t().warning:t().primary}/></View>}</If>
      </View>}>
        <DropdownMenuItem onSelect={()=>c.pin(source())}><Text>引用到当前会话</Text></DropdownMenuItem>
      </ContextMenu>;
    }}</Each>;
  }
  return <View macos={{backdrop:{material:"sidebar",blending:"behindWindow"}}}
    style={{width:244,backgroundColor:t().side,borderRightWidth:1,borderColor:t().line,paddingHorizontal:11}}>
    <View desktop={{windowDrag:true}} style={{...row,height:barHeight,justifyContent:"flex-end",gap:5,paddingRight:2}}>
      <IconButton id="hide-sidebar" icon="panel_left" label="收起侧栏  ⌘B" action={nav.toggle}/>
    </View>
    <If when={c.desk().places.length>1}>
      <ActionButton variant="ghost" size="sm" testID="switch-space" accessibilityLabel={"切换工作空间 · "+c.here()} ref={spaces.ref} onPress={spaces.toggle} expanded={spaces.open()}
      style={[actionLayout.row, {...row,height:35,paddingHorizontal:12,gap:10,backgroundColor:spaces.open()?t().hover:"transparent"}]}>
        <Icon name="layers" size={16}/><Text style={{...text(14,560),flex:1,numberOfLines:1}}>{c.here()}</Text>
        <Icon name="chevron_down" size={12}/>
      </ActionButton>
      <If when={spaces.open()}>
        <NavigationMenu trigger={spaces} width={221} title="工作空间"
          items={c.desk().places.map(space=>({
            id:"space-option-"+space.id,label:space.name,icon:"layers",tooltip:space.name,
            selected:space.id===c.desk().id,hint:space.waiting?space.waiting+" 项待处理":undefined,
            action:()=>{if(space.id!==c.desk().id)void c.switchSpace(space.id)}
          }))}
          footer={{id:"manage-spaces",label:"管理工作空间",icon:"settings_2",action:()=>c.manage("空间")}}/>
      </If>
    </If>
    <View style={{marginTop:4}}>
      <NavItem label={tr("新会话","New Chat")} icon="square_pen" active={c.page()==="chat"&&!c.sid()} keyHint="⌘ N" action={()=>nav.newChat()}/>
      <NavItem id="search" label={tr("搜索","Search")} icon="search" active={false} keyHint="⇧⌘ F" action={nav.search}/>
      <NavItem id="nav-inbox" label={tr("收件箱","Inbox")} icon="inbox" active={c.page()==="inbox"} count={c.badge()} dot={!c.badge()&&c.unreadActivity()>0} keyHint={c.badge()?undefined:"⌘ I"} action={()=>c.go("inbox")}/>
      <NavItem id="rules-memory" label={tr("规则与记忆","Rules & Memory")} icon="layers" active={c.page()==="personal"&&c.settingsSection()==="记忆"} action={()=>c.openSettings("记忆")}/>
    </View>
    <Scroll style={{flex:1}} contentStyle={{paddingBottom:18}}>
      <View style={group}><Text style={muted(12,550)}>{tr("项目","Projects")}</Text>
        <IconButton icon="plus" label={tr("选择项目  ⌘O","Select Project  ⌘O")} action={nav.project} size={15}/>
      </View>
      <Each of={c.projects()}>{folder=>
        <View>
          <View style={{...row,height:34,paddingLeft:12,paddingRight:4,gap:4,borderRadius:radii.field,backgroundColor:c.page()==="project"&&c.projectRoot()===folder()?t().selected:"transparent"}} hoverStyle={{backgroundColor:t().hover}}>
            <ActionButton variant="ghost" size="sm" testID={"home-"+folderName(folder())} tooltip={folder()} onPress={()=>c.openProject(folder())}
      style={[actionLayout.row, {...row,gap:10,flex:1,height:34}]}>
              <Icon name={collapsed(folder())?"folder":"folder_open"}/>
              <Text style={{...text(13,550),numberOfLines:1,flex:1}}>{projectLabel(folder())}</Text>
            </ActionButton>
            <IconButton icon={collapsed(folder())?"chevron_right":"chevron_down"} size={13} label="展开或折叠项目" action={()=>closed.update(a=>a.includes(folder())?a.filter(v=>v!==folder()):[...a,folder()])}/>
          </View>
          <If when={!collapsed(folder())}>
            <History link={folder()} items={c.sessions().filter(s=>s.cwd===folder()||c.desk().links.some(l=>l.session===s.session&&l.path===folder()))} inset/>
          </If>
        </View>
      }</Each>
      <If when={!c.projects().length}>
        <ActionButton variant="ghost" size="sm" onPress={nav.project}
      style={[actionLayout.row, {...row,gap:10,paddingLeft:12,height:34}]}>
          <Icon name="folder"/><Text style={muted(13)}>{tr("打开文件夹","Open Folder")}</Text>
        </ActionButton>
      </If>
      <View style={group}><Text style={muted(12,550)}>{c.archives()?tr("已归档","Archived"):tr("最近会话","Recent")}</Text>
        <IconButton label={c.archives()?tr("返回最近会话","Back to Recent"):tr("显示已归档会话","Show Archived")} icon={c.archives()?"chevron_left":"archive"} size={14} action={()=>c.archives.update(v=>!v)}/>
      </View>
      <History items={recent()}/>
      <If when={!recent().length}>
        <Text style={{...muted(12),marginLeft:12,marginTop:7}}>{tr("暂无会话","No chats yet")}</Text>
      </If>
    </Scroll>
    <View style={{height:1,marginVertical:6,backgroundColor:t().line}}/>
    <View style={{...row,marginBottom:12,height:36,gap:6}}>
      <ActionButton variant="ghost" size="sm" testID="device" ref={device.ref} onPress={device.toggle} expanded={device.open()}
      style={[actionLayout.row, {...row,flex:1,gap:9,paddingHorizontal:11,height:34}]}>
        <View><Icon name="laptop" size={17} color={t().ink}/><View style={{position:"absolute",bottom:-1,right:-2,width:8,height:8,borderRadius:radii.round,
          backgroundColor:c.data().worker?t().success:t().muted,borderColor:t().paper,borderWidth:1}}/></View>
        <Text style={text(13,500)}>{tr("本机","Local")}</Text><Text style={muted(12)}>{status()}</Text><Icon name="chevron_down" size={12}/>
      </ActionButton>
      <If when={device.open()}>
        <NavigationMenu trigger={device} width={254} placement="top"
          title={(()=>{const st=v2DaemonStatus();return c.data().worker?(c.data().draining?tr("正在停止服务","Stopping service"):st?`legatod ${st.daemon_version} · PID ${st.pid}`:tr("本地服务正在运行","Local daemon running")):tr("首次发送时自动启动服务","Starts automatically on send")})()}
          items={[
            ...c.agents().map(h=>({id:"local-agent-"+h,icon:h,label:nameOf(h),hint:c.unavailable(h)||tr("已就绪","Ready"),tooltip:c.unavailable(h)||nameOf(h)})),
            {id:"toggle-focus-mode",label:c.focusMode()?tr("切换到工程模式","Switch to Engineering Mode"):tr("切换到专注模式","Switch to Focus Mode"),divider:true,icon:"sliders_horizontal",hint:c.focusMode()?tr("专注","Focus"):tr("工程","Eng"),action:()=>c.setFocusMode(!c.focusMode())},
            {id:"manage-agents",label:tr("管理执行者","Manage Agents"),icon:"settings_2",action:()=>c.openSettings("执行者")},
            {id:"detect-agents",label:tr("重新检测执行者","Re-probe Agents"),icon:"rotate_ccw",action:()=>void v2ProbeAgents().then(()=>c.refresh(true))}
          ]}
          footer={{id:"local-service",icon:"laptop",label:c.data().worker?tr("优雅停机以升级或重启","Graceful Stop for Upgrade"):tr("启动本地服务","Start Local Daemon"),
            disabled:c.data().draining,action:()=>void c.act(c.data().worker?"stop":"start")}}/>
      </If>
      <IconButton id="settings" icon="settings" action={()=>c.openSettings()} label={tr("设置与偏好  ⌘,","Settings  ⌘,")}/>
    </View>
  </View>;
}

export function Header(p:Props) {
  const {c,nav}=p;
  const naming=linkedSignal(()=>{c.sid();return false}),title=signal("");
  function rename(){
    if(!title().trim())return;
    void c.act("rename",{session:c.sid(),title:title()},()=>naming.set(false));
  }
  const more=menuTrigger(),inboxSpaces=menuTrigger();
  const inboxWorkspaceItems=computed(()=>{
    const items=c.attentionItems();
    const lane=c.inboxLane();
    const inLane=(i:(typeof items)[number])=>
      lane==="actionable"
        ? i.blocking&&(c.inboxShowHistory()?true:(i.status==="pending"||i.status==="needs_redo"))
        : !i.blocking;
    const seen=new Map<string,string>();
    for(const w of v2Workspaces())seen.set(w.id,w.name);
    for(const it of items){if(it.workspace_id&&!seen.has(it.workspace_id))seen.set(it.workspace_id,it.workspace_name||it.workspace_id);}
    const total=items.filter(inLane).length;
    return [
      {id:"inbox-ws-all",label:tr("全部工作空间","All Workspaces"),icon:"layers" as IconName,selected:c.inboxWorkspace()==="__all__",hint:total?String(total):undefined,action:()=>c.inboxWorkspace.set("__all__")},
      ...[...seen.entries()].map(([id,name])=>{
        const count=items.filter(i=>i.workspace_id===id&&inLane(i)).length;
        return {id:"inbox-ws-"+id,label:name,icon:"folder" as IconName,selected:c.inboxWorkspace()===id,hint:count?String(count):undefined,action:()=>c.inboxWorkspace.set(id)};
      })
    ];
  });
  const inboxWorkspaceLabel=()=>{
    const cur=c.inboxWorkspace();
    if(cur==="__all__")return tr("全部工作空间","All Workspaces");
    return inboxWorkspaceItems().find(i=>i.id==="inbox-ws-"+cur)?.label||cur;
  };
  const inboxUnreadInScope=computed(()=>{
    const ws=c.inboxWorkspace();
    return c.attentionItems().filter(i=>!i.blocking&&i.read_at==null&&(ws==="__all__"||i.workspace_id===ws));
  });
  const pendingCompareLeases=computed(()=>{
    c.flowRevision();
    if(c.page()!=="chat"||!c.sid())return [];
    const tid=v2ThreadUuidForSession(c.sid());
    if(!tid)return [];
    return v2WorktreeLeasesForThread(tid).filter(l=>l.status==="awaiting_decision");
  });
  function commands():MenuRow[]{
    const chat=c.page()==="chat"&&!!c.sid(),root=c.selected()?.cwd;
    const list:MenuRow[]=[
      {id:"more-commands",label:tr("命令面板","Command Palette"),icon:"search",hint:"⌘K",action:()=>c.launcher.set("all")},
      {id:"more-mode",label:c.focusMode()?tr("切换到工程模式","Switch to Engineering Mode"):tr("切换到专注模式","Switch to Focus Mode"),icon:"sliders_horizontal",hint:c.focusMode()?tr("当前专注","Focus"):tr("当前工程","Eng"),action:()=>c.setFocusMode(!c.focusMode())},
      {id:"more-theme",label:dark()?tr("切换到浅色外观","Switch to Light Mode"):tr("切换到深色外观","Switch to Dark Mode"),icon:dark()?"sun":"moon",action:nav.toggleTheme},
      {id:"more-locale",label:tr("切换为 English","Switch to 简体中文"),icon:"layers",hint:locale()==="zh-CN"?"EN":"中文",action:()=>setLocale(locale()==="zh-CN"?"en-US":"zh-CN")},
    ];
    if(chat)list.push(
      {id:"session-goals",label:tr("任务与进度…","Goals & Progress…"),icon:"layers",action:()=>c.organizer.set("goals")},
      {id:"more-rename",label:tr("重命名…","Rename…"),icon:"square_pen",divider:true,action:()=>{title.set(c.selected()?.title??"");naming.set(true)}},
      {id:"more-archive",label:c.selected()?.archived?tr("取消归档","Unarchive"):tr("归档会话","Archive Chat"),icon:"archive",disabled:c.busy(),
        action:()=>void c.act("archive",{session:c.sid(),archive:!c.selected()?.archived})});
    if(c.sid()&&root)list.push({id:"more-in-project",label:tr("在当前项目新建会话","New Chat in Project"),icon:"folder",action:()=>nav.newChat(root)});
    if(chat)list.push(
      {id:"more-link",label:tr("关联项目…","Link Projects…"),icon:"folder_open",divider:true,action:()=>c.manage()},
      {id:"more-checkpoint",label:tr("分支与检查点…","Branches & Checkpoints…"),icon:"git_branch",action:()=>c.manage("检查点")}
    );
    return list;
  }
  return <View desktop={{windowDrag:true}} style={{...row,height:barHeight,paddingLeft:c.visibleSide()||(c.visiblePanel()&&c.dockLeft())?22:controlsInset(90),paddingRight:20,gap:9}}>
    <If when={!c.visibleSide()}><IconButton id="show-sidebar" icon="panel_left" action={nav.toggle} label="展开侧栏  ⌘B"/></If>
    <If when={c.page()!=="chat"}>
      <IconButton icon="chevron_left" id="back" label={c.pages().at(-1)&&c.pages().at(-1)!=="chat"?tr("返回上一页","Back"):tr("返回会话","Back to Chat")} action={c.back}/>
      <Text style={text(15,600)}>{c.page()==="desk"?(c.deskTab()==="空间"?tr("工作空间","Workspaces"):c.deskTab()==="项目"?tr("关联项目","Linked Projects"):c.deskTab()==="搜索"?tr("搜索消息","Search"):c.deskTab()+" · "+(c.current()?.title||tr("当前会话","Current Chat"))):c.page()==="automation"?tr("自动化","Automation"):c.page()==="notifications"?tr("活动","Activity"):c.page()==="personal"?tr("设置","Settings"):c.page()==="project"?tr("项目主页","Project"):c.page()==="inbox"?tr("收件箱","Inbox"):tr("运行中","Running")}</Text>
      <If when={c.page()==="inbox"}>
        <View style={{width:1,height:14,backgroundColor:t().line,marginHorizontal:2}}/>
        <ActionButton variant="ghost" size="sm" testID="inbox-workspace-filter" ref={inboxSpaces.ref} onPress={inboxSpaces.toggle} expanded={inboxSpaces.open()}
          accessibilityLabel={tr("按工作空间筛选","Filter by workspace")}
          style={[actionLayout.row,{...row,height:28,paddingHorizontal:8,gap:6,borderRadius:radii.field,backgroundColor:c.inboxWorkspace()!=="__all__"?t().faint:inboxSpaces.open()?t().hover:"transparent"}]}>
          <Icon name="layers" size={13} color={c.inboxWorkspace()!=="__all__"?t().primary:t().muted}/>
          <Text style={{...text(12.5,500,c.inboxWorkspace()!=="__all__"?t().primary:t().copy),maxWidth:160,numberOfLines:1}}>{inboxWorkspaceLabel()}</Text>
          <Icon name="chevron_down" size={11} color={c.inboxWorkspace()!=="__all__"?t().primary:t().muted}/>
        </ActionButton>
        <If when={inboxSpaces.open()}>
          <NavigationMenu trigger={inboxSpaces} width={224} title={tr("工作空间范围","Workspace Scope")} items={inboxWorkspaceItems()}/>
        </If>
      </If>
      <If when={c.page()==="running"||c.page()==="notifications"}>
        <View style={{width:196,flexShrink:1}}>
          <Segments id="activity-type" label="活动分类" tabs compact selected={c.page()==="running"?0:1}
            testId={i=>i?"activity-notifications":"activity-running"}
            options={["运行中"+(c.runningCount()?" · "+c.runningCount():""),"通知"+(c.data().automation.notes.some(n=>!n.seen)?" · "+c.data().automation.notes.filter(n=>!n.seen).length:"")]}
            change={i=>{const key=i?"notifications":"running";c.page.set(key);c.activity.set(key)}}/>
        </View>
      </If>
    </If>
    <If when={c.page()==="chat"&&c.sid()}>
      <View style={{...row,gap:9,flexShrink:1}}>
        <If when={c.chatWidth()>670?c.selected()?.cwd:null}>{cwd=><ActionButton variant="ghost" size="sm" onPress={()=>c.openProject(cwd())} tooltip={cwd()}
      style={[actionLayout.row, {...row,gap:5}]}><Icon name="folder" size={14}/><Text style={{...muted(),maxWidth:130,numberOfLines:1}}>{folderName(cwd())}</Text>
          <Icon name="chevron_right" size={12}/></ActionButton>}</If>
        <If when={c.desk().projects.length>1}><ActionButton variant="ghost" size="sm" onPress={()=>c.manage()}
      style={actionLayout.stack}><Text style={text(12,550,t().primary)}>+{c.desk().projects.length-1}</Text></ActionButton></If>
        <If when={naming()} else={<Text style={{...text(14,550),numberOfLines:1,flexShrink:1}}>{c.selected()?.title||"会话"}</Text>}>
          <Input accessibilityLabel="会话名称" cleanable={false} autoFocus value={title()} onChange={e=>title.set(e.value)} onSubmit={rename} style={{...text(14),width:150,height:30,backgroundColor:t().fill}}/>
          <IconButton icon="check" label="确认名称" action={rename}/><IconButton icon="x" label="取消重命名" action={()=>naming.set(false)}/>
        </If>
        <If when={!naming()&&c.stream().length>=6}><Outline c={c}/></If>
      </View>
    </If>
    <View style={{flex:1}}/>
    <If when={c.page()==="inbox"&&c.inboxLane()==="actionable"}>
      <ActionButton variant="ghost" size="sm" testID="inbox-toggle-history" onPress={()=>c.inboxShowHistory.update(v=>!v)}
        accessibilityLabel={c.inboxShowHistory()?tr("仅显示待处理","Show open items only"):tr("显示已处理历史","Include resolved history")}
        style={[actionLayout.row,{...row,height:28,paddingHorizontal:8,gap:5,borderRadius:radii.field,backgroundColor:c.inboxShowHistory()?t().faint:"transparent"}]}>
        <Icon name="clock_3" size={13} color={c.inboxShowHistory()?t().primary:t().muted}/>
        <Text style={text(12.5,500,c.inboxShowHistory()?t().primary:t().muted)}>
          {c.inboxShowHistory()?tr("含已处理","History On"):tr("含已处理","History")}
        </Text>
      </ActionButton>
    </If>
    <If when={c.page()==="inbox"&&c.inboxLane()==="activity"&&inboxUnreadInScope().length>0}>
      <ActionButton variant="ghost" size="sm" testID="inbox-mark-all-read"
        onPress={()=>void v2AttentionMarkRead(inboxUnreadInScope().map(i=>i.id)).catch(()=>{})}
        accessibilityLabel={tr("全部标为已读","Mark all as read")}
        style={[actionLayout.row,{...row,height:28,paddingHorizontal:8,gap:5,borderRadius:radii.field}]}>
        <Icon name="check" size={13} color={t().muted}/>
        <Text style={muted(12.5,500)}>{tr("全部已读","Mark all read")}</Text>
      </ActionButton>
    </If>
    <If when={c.page()!=="chat"&&c.pages().length&&c.pages().at(-1)!=="chat"}>
      <ActionButton variant="ghost" size="sm" accessibilityLabel={tr("返回会话","Back to Chat")} onPress={()=>c.go("chat")}
      style={[actionLayout.stack, {padding:6}]}><Text style={muted(12,500)}>{tr("返回会话","Back to Chat")}</Text></ActionButton>
    </If>
    <If when={c.page()==="chat"&&c.pages().length>0}><IconButton id="previous-page" icon="chevron_left" label="返回上一页" action={c.back}/></If>
    <If when={!c.visibleSide()&&c.badge()}><IconButton id="top-inbox" icon="inbox" label="收件箱" color={t().primary} action={()=>c.go("inbox")}/></If>
    <If when={pendingCompareLeases().length>0}>
      <ActionButton
        variant="ghost"
        size="xs"
        testID="compare-limbo-bar"
        accessibilityLabel={tr("查看待决策的对比方案","Inspect pending compare candidates")}
        tooltip={tr("隔离工作树已保留，可随时继续发消息或回来拍板","Isolated worktrees preserved · chat freely or review anytime")}
        onPress={()=>{
          const rid=pendingCompareLeases()[0]?.run_id;
          if(rid)c.openComparePanel(rid);
        }}
        style={[
          actionLayout.row,
          {
            ...row,
            height:28,
            paddingHorizontal:10,
            gap:6,
            borderRadius:radii.round,
            borderWidth:1,
            borderColor:t().primary+"38",
            backgroundColor:t().faint,
          },
        ]}
      >
        <View style={{width:6,height:6,borderRadius:radii.round,backgroundColor:t().primary}}/>
        <Text style={text(12,540,t().primary)}>
          {tr(`${pendingCompareLeases().length} 份待决策`,`${pendingCompareLeases().length} pending`)}
        </Text>
        <Icon name="external_link" size={11} color={t().primary}/>
      </ActionButton>
    </If>
    <View style={{...row,borderRadius:radii.round,borderColor:t().line,borderWidth:1,backgroundColor:t().raised,padding:1,boxShadow:t().shadow}}>
      <If when={!c.focusMode()&&c.page()==="chat"&&c.sid()}>
        <ActionButton variant="ghost" size="sm" testID="overview-panel" accessibilityLabel={tr("会话脉络","Session Overview")} tooltip={tr("会话脉络与产物索引  ⌘⇧O","Session Overview & Artifacts  ⌘⇧O")}
          onPress={()=>c.visiblePanel()&&c.tab()==="overview"?c.closePanel():c.openOverviewPanel()}
      style={[actionLayout.row, {...row,gap:5,height:30,paddingHorizontal:8}]}>
          <Icon name="layers" size={15} color={c.visiblePanel()&&c.tab()==="overview"?t().primary:t().muted}/>
          <If when={c.chatWidth()>640}><Text style={c.visiblePanel()&&c.tab()==="overview"?text(12.5,560,t().primary):muted(12.5,500)}>{tr("脉络","Overview")}</Text></If>
        </ActionButton>
      </If>
      <If when={!c.focusMode()&&c.page()==="chat"&&!c.flowVisible()}>
        <ActionButton variant="ghost" size="sm" testID="flow-panel" accessibilityLabel={tr("工作流","Workflow")} tooltip={tr("打开工作流  ⌘⇧W","Open Workflow  ⌘⇧W")}
          onPress={()=>!c.sid()&&c.wf.intent()<0&&!c.wf.items().length?c.planWith(0):c.toggleFlow()}
      style={[actionLayout.row, {...row,gap:6,height:30,paddingHorizontal:8}]}>
          <Icon name="workflow"/><If when={c.chatWidth()>554}><Text style={muted(13,500)}>{tr("工作流","Workflow")}</Text></If>
        </ActionButton>
      </If>
      <If when={!c.focusMode()&&c.page()==="chat"&&(c.sid()||c.panel()||c.cwd())}>
        <If when={c.cwd()}><IconButton id="dock" icon="terminal" label={tr("终端  ⌃`","Terminal  ⌃`")} color={c.consoleOpen()?t().primary:t().muted} action={()=>c.consoleOpen.update(x=>!x)}/></If>
        <IconButton id="work" icon="panel_right" label={c.panel()?tr("收起工作面板","Close Workspace Panel"):tr("打开工作面板","Open Workspace Panel")} color={c.panel()?t().primary:t().muted} action={c.togglePanel}/>
      </If>
      <View ref={more.ref}><IconButton id="more-options" icon="ellipsis" label={tr("更多选项","More Options")} action={more.toggle}/></View>
      <If when={more.open()}><NavigationMenu trigger={more} width={258} align="end" items={commands()}/></If>
    </View>
  </View>;
}

