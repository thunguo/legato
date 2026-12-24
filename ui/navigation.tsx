import { radii, actionLayout, applyThemePreference, design, toggleThemePreference } from "./design";
import { Button as ActionButton, Badge, Kbd, ContextMenu, DropdownMenuItem, Input, type InputRef } from "nsh-longbridge";

import {ParallelSidebar} from "./parallelSidebar";
import {Segments} from "./controls";
import { linkedSignal, Text, View, Scroll, signal, computed, effect, platform, keymap } from "nsh";
import {Outline} from "./outline";
import {barHeight,controlsInset} from "./windowBar";
import {menuTrigger, NavigationMenu, type MenuRow} from "./navigationMenu";
import {dragReference} from "./references";
import {searchText} from "./formControls";
import {settingsSections, type SettingsCategory} from "./settings";
import {codeSurfaceFocused, recordingShortcut, shortcutBinding, shortcutKbd, shortcutTipSuffix} from "./shortcuts";

import { Menu, type MenuItem } from "nsh/desktop";
import { type Client, type Session, nameOf, folderName, states } from "./client";
import { locale, setLocale, toggleLocale, tr } from "./i18n/index.ts";
import {
  v2ActiveSpotlights,
  v2DaemonStatus,
  v2DiscussionsForThread,
  v2PatchesForThread,
  v2ProbeAgents,
  v2RunNodesForRun,
  v2RunsForThread,
  v2SuggestedMemoryCount,
  v2ThreadUuidForSession,
  v2WorktreeLeasesForThread,
  v2WorktreeSpotlightDisable,
} from "./v2Bridge";
import { theme as t, Icon, IconButton, text, muted, row, dark, ring, tabular } from "./common";
import { AgentMark } from "./agentMark";
import { MiniLevels } from "./agentScore";
import type { IconName } from "./icons";

export function navigation(c:Client) {
  function search() {c.launcher.set("search")}
  function newChat(cwd:string|null=null) {c.switchTo(0,cwd);}
  function toggle() {
    const on=!c.visibleSide();c.side.set(on);c.forceSide.set(on);if(on)c.maximized.set(false);
  }
  function toggleTheme() {toggleThemePreference();}
  const project=c.pick;
  const shortcutOf=(id:string)=>shortcutBinding(id)||undefined;
  const actions:Record<string,()=>void>={
    new_chat:()=>newChat(),
    open_project:project,
    command_palette:()=>c.launcher.set("all"),
    search_chats:search,
    quick_file:()=>c.launcher.set("files"),
    inbox:()=>c.go("inbox"),
    jump_oldest_blocking:()=>c.jumpToOldestBlocking(),
    memory:()=>c.go("memory"),
    settings:()=>c.openSettings(),
    overview:c.openOverviewPanel,
    models:()=>{
      if(c.page()!=="chat"){
        c.go("chat");
        requestAnimationFrame(()=>c.openModels());
      }else c.openModels();
    },
    agent_codex:()=>{c.go("chat");c.select("codex")},
    agent_claude:()=>{c.go("chat");c.select("claude")},
    git:()=>{if(c.cwd()){c.go("chat");c.show("git")}else c.pick()},
    terminal:()=>{if(c.cwd()){c.go("chat");c.consoleOpen.update(v=>!v)}else c.pick()},
    sidebar:toggle,
  };
  const lastFired=new Map<string,number>();
  function invokeAction(id:string){
    const fn=actions[id];
    if(!fn)return;
    const now=Date.now();
    if(now-(lastFired.get(id)??0)<120)return;
    lastFired.set(id,now);
    fn();
  }
  // Bind live global shortcuts on ALL platforms (including macOS!) with `overFocused: true`
  // so shortcuts like ⌘K / ⌘I / ⌘B / ⌘, work reliably even while the RichEditor composer has focus.
  // When an embedded `<Terminal>` or `<Editor>` owns focus, only non-colliding workspace
  // navigation shortcuts keep `overFocused: true` so terminal/editor keys are never stolen.
  // Suspend all bindings while the user is recording a new shortcut in Settings.
  const ALWAYS_OVER_CODE = new Set([
    "command_palette",
    "sidebar",
    "terminal",
    "settings",
    "search_chats",
    "inbox",
    "jump_oldest_blocking",
  ]);
  effect(()=>{
    if(recordingShortcut())return;
    const inCodeSurface=codeSurfaceFocused();
    const disposers:(() => void)[]=[];
    for(const id of Object.keys(actions)){
      const key=shortcutOf(id);
      if(!key)continue;
      try{
        const overFocused=!inCodeSurface||ALWAYS_OVER_CODE.has(id);
        disposers.push(keymap.bind(key,()=>invokeAction(id),{when:"always",overFocused}));
      }catch(e){
        console.warn("无法绑定快捷键",id,key,e);
      }
    }
    return ()=>{for(const dispose of disposers)dispose()};
  });
  if(platform.os==="macos") {
    effect(()=>{
      locale();
      const recording=!!recordingShortcut();
      const menuShortcut=(id:string)=>recording?undefined:shortcutOf(id);
      const sep={type:"separator"} as const;
      const menus:MenuItem[]=[
        {label:"Legato",submenu:[{role:"about"},sep,{label:tr("设置…","Settings…"),shortcut:menuShortcut("settings"),onSelect:()=>invokeAction("settings")},sep,{role:"hide"},{role:"hideOthers"},{role:"showAll"},sep,{role:"quit"}]},
        {label:tr("文件","File"),submenu:[{label:tr("新会话","New Chat"),shortcut:menuShortcut("new_chat"),onSelect:()=>invokeAction("new_chat")},
          {label:tr("选择项目…","Open Project…"),shortcut:menuShortcut("open_project"),onSelect:()=>invokeAction("open_project")},sep,{role:"close"}]},
        {label:tr("编辑","Edit"),submenu:[{role:"undo"},{role:"redo"},sep,{role:"cut"},{role:"copy"},{role:"paste"},{role:"selectAll"},sep,
          {label:tr("搜索会话","Search Chats"),shortcut:menuShortcut("search_chats"),onSelect:()=>invokeAction("search_chats")},
          {label:tr("命令面板","Command Palette"),shortcut:menuShortcut("command_palette"),onSelect:()=>invokeAction("command_palette")},
          {label:tr("快速打开文件","Quick Open File"),shortcut:menuShortcut("quick_file"),onSelect:()=>invokeAction("quick_file")}]},
        {label:tr("会话","Session"),submenu:[{label:tr("收件箱","Inbox"),shortcut:menuShortcut("inbox"),onSelect:()=>invokeAction("inbox")},
          {label:tr("跳到最久等待阻塞项","Jump to Oldest Blocking"),shortcut:menuShortcut("jump_oldest_blocking"),onSelect:()=>invokeAction("jump_oldest_blocking")},
          {label:tr("规则与记忆","Rules & Memory"),shortcut:menuShortcut("memory"),onSelect:()=>invokeAction("memory")},sep,
          {label:tr("会话脉络","Session Overview"),shortcut:menuShortcut("overview"),onSelect:()=>invokeAction("overview")},
          {label:tr("模型与推理强度","Models & Effort"),shortcut:menuShortcut("models"),onSelect:()=>invokeAction("models")},
          {label:tr("切换到 Codex","Switch to Codex"),shortcut:menuShortcut("agent_codex"),onSelect:()=>invokeAction("agent_codex")},
          {label:tr("切换到 Claude Code","Switch to Claude Code"),shortcut:menuShortcut("agent_claude"),onSelect:()=>invokeAction("agent_claude")}]},
        {label:tr("视图","View"),submenu:[
          {label:tr("Git 工作台","Git Workbench"),shortcut:menuShortcut("git"),onSelect:()=>invokeAction("git")},
          {label:tr("终端","Terminal"),shortcut:menuShortcut("terminal"),onSelect:()=>invokeAction("terminal")},
          {label:tr("切换专注/工程模式","Toggle Focus / Engineering Mode"),onSelect:()=>c.setFocusMode(!c.focusMode())},
          {label:tr("切换语言 (简体中文 / English)","Switch Language (中文 / English)"),onSelect:toggleLocale},
          {label:tr("切换侧栏","Toggle Sidebar"),shortcut:menuShortcut("sidebar"),onSelect:()=>invokeAction("sidebar")},sep,
          {label:tr("跟随系统","System Theme"),onSelect:()=>applyThemePreference("system")},
          {label:tr("浅色","Light"),onSelect:()=>applyThemePreference("light")},{label:tr("深色","Dark"),onSelect:()=>applyThemePreference("dark")},sep,{role:"toggleFullScreen"}]},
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
  const pendingMem=computed(()=>{c.data();return v2SuggestedMemoryCount();});
  let settingsSearchRef:InputRef|undefined;
  const settingsQuery=signal(""),settingsFocus=signal(false),settingsComposing=signal(false);
  const settingsMatches=computed(()=>{
    const words=settingsQuery().toLowerCase().trim().split(/\s+/).filter(Boolean);
    if(!words.length)return [...settingsSections];
    return settingsSections.filter(s=>{
      const extra=s.name==="执行者"?c.data().hub.map(a=>nameOf(a.id)).join(" "):"";
      const hay=[s.name,s.en,s.keywords,extra].join(" ").toLowerCase();
      return words.every(w=>hay.includes(w));
    });
  });
  function pickSettings(name:SettingsCategory){
    if(settingsFocus())settingsSearchRef?.blur();
    c.settingsSection.set(name);
    c.settingsTarget.update(v=>({section:name,seq:v.seq+1}));
    settingsQuery.set("");
  }
  effect(()=>{
    if(settingsFocus()&&settingsQuery()&&!settingsComposing()&&!c.launcher())return keymap.bind({escape:()=>settingsQuery.set("")},{when:"always",forFocus:true});
  });
  const readyAgentsCount = computed(() => c.agents().filter(h => !c.unavailable(h)).length);
  const status = () => {
    if (c.data().draining) return tr("停止中", "Stopping");
    if (c.data().worker && c.data().active.length > 0) {
      const active = c.data().active;
      const queued = active.filter(job => job.state === "queued").length;
      const running = active.length - queued;
      if (!running) return tr(`${queued} 排队中`, `${queued} queued`);
      if (queued) return tr(`${running} 运行中 · ${queued} 排队中`, `${running} running · ${queued} queued`);
      return tr(`${running} 运行中`, `${running} running`);
    }
    const ready = readyAgentsCount();
    const total = c.agents().length;
    if (total > 0) return tr(`${ready}/${total} 就绪`, `${ready}/${total} ready`);
    return c.data().worker ? tr("运行中", "Running") : tr("待机", "Idle");
  };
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
    return folderName(path)+(branch.kind==="history"?tr(" · 历史副本"," · History copy"):tr(" · 工作副本"," · Worktree"));
  }
  function History(q:{items:Session[];inset?:boolean;link?:string}) {
    return <Each of={q.items} key={s=>s.session}>{s=>{
      const active=()=>c.sid()===s().session&&c.page()==="chat"&&(!q.link||q.link===s().cwd);
      const job=()=>c.data().active.find(a=>a.session===s().session);
      const hasBranch=()=>c.desk().branches.some(b=>b.session===s().session);
      const fleet=computed(()=>{
        c.flowRevision();
        const tid=v2ThreadUuidForSession(s().session);
        const curJob=job();
        const agents:string[]=[];
        const addAgent=(id?:string|null)=>{
          if(!id)return;
          const uiId=id==="agy"?"antigravity":id;
          if(!agents.includes(uiId))agents.push(uiId);
        };
        if(curJob)addAgent(curJob.harness);
        let statusTone:"primary"|"warning"|"success"|null=null;
        let statusLabel="";
        let addCount=0;
        let delCount=0;
        if(tid){
          const rooms=v2DiscussionsForThread(tid);
          const pendingRoom=rooms.find(r=>r.status==="awaiting_decision");
          if(pendingRoom){
            statusTone="warning";
            statusLabel=tr("讨论待拍板","Discuss ready");
            for(const p of pendingRoom.participants)addAgent(p);
          }
          const pendingCmp=v2WorktreeLeasesForThread(tid).filter(l=>l.status==="awaiting_decision").length;
          if(!statusLabel&&pendingCmp>0){
            statusTone="primary";
            statusLabel=tr(`对比 ${pendingCmp} 份`,`Compare ${pendingCmp}`);
          }
          const runs=v2RunsForThread(tid);
          const latestRun=runs[runs.length-1];
          if(latestRun){
            addAgent(latestRun.primary_agent_id);
            const nodes=v2RunNodesForRun(latestRun.id);
            for(const n of nodes)addAgent(n.agent_id);
            if(!statusLabel&&latestRun.shape==="dag"&&nodes.length>0){
              const done=nodes.filter(n=>n.status==="succeeded").length;
              const runningDag=nodes.some(n=>n.status==="running"||n.status==="waiting_approval");
              if(runningDag||done<nodes.length){
                statusTone="primary";
                statusLabel=tr(`工作流 ${done}/${nodes.length}`,`Flow ${done}/${nodes.length}`);
              }
            }
          }
          for(const p of v2PatchesForThread(tid)){
            for(const f of p.files_changed){
              addCount+=f.additions||0;
              delCount+=f.deletions||0;
            }
          }
        }
        if(curJob&&!statusLabel){
          statusTone=curJob.state==="waiting"?"warning":"primary";
          statusLabel=states[curJob.state]||tr("运行中","Running");
        }
        const hasDiff=addCount>0||delCount>0;
        const hasLiveMeta=!!curJob||!!statusLabel||hasBranch();
        const leadAgent=agents[0]?nameOf(agents[0]).replace(" Code","").replace(" CLI",""):"";
        const subText=statusLabel
          ?(leadAgent&&!statusLabel.includes(leadAgent)?`${leadAgent} · ${statusLabel}`:statusLabel)
          :hasBranch()?(leadAgent?`${leadAgent} · ${tr("工作副本","Worktree")}`:tr("工作副本","Worktree")):"";
        const tip=[
          s().title,
          leadAgent||undefined,
          statusLabel||undefined,
          hasDiff?`+${addCount}${delCount>0?` −${delCount}`:""}`:undefined,
        ].filter(Boolean).join(" · ");
        return {
          hasLiveMeta,
          agents:agents.slice(0,2),
          statusTone,
          statusLabel,
          subText,
          tip,
          addCount,
          delCount,
          hasDiff,
          isRunning:curJob?.state==="running",
          isWaiting:curJob?.state==="waiting",
        };
      });
      const source=()=>({kind:"session" as const,session:s().session});
      const drag=dragReference(c,source);
      return <ContextMenu trigger={<View {...drag} testID={q.link&&q.link!==s().cwd?"linked-"+q.link+"-"+s().session:"session-"+s().session} role="button" onPress={()=>c.switchTo(s().session)} tooltip={fleet().tip}
        accessibilityLabel={s().title} focusVisibleStyle={ring(true)} accessibilityState={{selected:active()}}
        style={{
          ...selected(active()),
          borderRadius:radii.field,
          paddingLeft:q.inset?12:10,
          paddingRight:9,
          paddingVertical:fleet().hasLiveMeta?6:0,
          minHeight:fleet().hasLiveMeta?46:32,
          justifyContent:"center",
          gap:fleet().hasLiveMeta?3:0,
        }}
        hoverStyle={{backgroundColor:active()?t().selected:t().hover}}>
        <If when={active()}>
          <View style={{position:"absolute",left:0,top:6,bottom:6,width:2.5,borderRadius:2,backgroundColor:t().primary}}/>
        </If>
        <View style={{...row,gap:6,alignItems:"center"}}>
          <View style={{width:14,height:14,alignItems:"center",justifyContent:"center",flexShrink:0}}>
            <If when={fleet().isRunning} else={
              <If when={fleet().isWaiting||fleet().statusTone==="warning"} else={
                <If when={fleet().statusTone==="primary"}>
                  <View testID={"session-liveness-"+s().session} tooltip={fleet().statusLabel} style={{width:6,height:6,borderRadius:radii.round,backgroundColor:t().primary}}/>
                </If>
              }>
                <View testID={"session-liveness-"+s().session} tooltip={fleet().statusLabel} style={{width:6,height:6,borderRadius:radii.round,backgroundColor:t().warning}}/>
              </If>
            }>
              <View testID={"session-liveness-"+s().session} tooltip={fleet().statusLabel}>
                <MiniLevels active color={t().primary}/>
              </View>
            </If>
          </View>
          <Text style={{...text(13,active()?560:440,active()?t().ink:t().copy),numberOfLines:1,flex:1}}>{s().title}</Text>
          <If when={fleet().hasDiff}>
            <View testID={"session-diff-"+s().session} style={{...row,gap:3,alignItems:"center",flexShrink:0}}>
              <If when={fleet().addCount>0}><Text style={{...text(11,540,t().success),...tabular}}>+{fleet().addCount}</Text></If>
              <If when={fleet().delCount>0}><Text style={{...text(11,540,t().danger),...tabular}}>−{fleet().delCount}</Text></If>
            </View>
          </If>
        </View>
        <If when={fleet().hasLiveMeta}>
          <View testID={"session-telemetry-"+s().session} style={{...row,gap:5,alignItems:"center",paddingLeft:20}}>
            <If when={fleet().agents.length>0}>
              <View style={{...row,gap:3,alignItems:"center",flexShrink:0}}>
                <Each of={fleet().agents} key={a=>a}>{a=><AgentMark id={a()} size={11}/>}</Each>
              </View>
            </If>
            <If when={hasBranch()}><Icon name="git_branch" size={10.5} color={t().muted}/></If>
            <Text style={{...text(11,500,fleet().statusTone==="warning"?t().warning:fleet().statusTone==="primary"?t().primary:t().muted),...tabular,numberOfLines:1,flex:1}}>
              {fleet().subText}
            </Text>
          </View>
        </If>
      </View>}>
        <DropdownMenuItem onSelect={()=>c.pin(source())}><Text>{tr("引用到当前会话","Reference in Current Chat")}</Text></DropdownMenuItem>
      </ContextMenu>;
    }}</Each>;
  }
  return <View macos={{backdrop:{material:"sidebar",blending:"behindWindow"}}}
    style={{width:244,backgroundColor:t().side,borderRightWidth:1,borderColor:t().line,paddingHorizontal:11}}>
    <View desktop={{windowDrag:true}} style={{...row,height:barHeight,justifyContent:"flex-end",gap:5,paddingRight:2}}>
      <IconButton id="hide-sidebar" icon="panel_left" label={tr("收起侧栏","Hide Sidebar")+shortcutTipSuffix("sidebar")} action={nav.toggle}/>
    </View>
    <If when={c.page()==="personal"} else={
    <View style={{flex:1,minHeight:0}}>
    <Segments tabs id="sidebar-mode" label={tr("侧栏模式","Sidebar Mode")} options={[tr("普通","Normal"),tr("并行","Parallel")]}
      hint={i=>i===1?tr("阶段摘要可能使用其他 Gateway 供应商","Stage summaries may use another Gateway provider"):tr("按项目查看会话","Browse by project")}
      selected={c.parallel()?1:0} change={i=>c.setParallel(i===1)}/>
    <View style={{marginTop:4}}>
      <NavItem label={tr("新会话","New Chat")} icon="square_pen" active={c.page()==="chat"&&!c.sid()} keyHint={shortcutKbd("new_chat")||undefined} action={()=>nav.newChat()}/>
      <If when={!c.parallel()}>
      <NavItem id="search" label={tr("搜索","Search")} icon="search" active={false} keyHint={shortcutKbd("search_chats")||undefined} action={nav.search}/>
      <NavItem id="nav-inbox" label={tr("收件箱","Inbox")} icon="inbox" active={c.page()==="inbox"} count={c.badge()} dot={!c.badge()&&c.unreadActivity()>0} keyHint={c.badge()?undefined:shortcutKbd("inbox")||undefined} action={()=>c.go("inbox")}/>
      <NavItem id="rules-memory" label={tr("规则与记忆","Rules & Memory")} icon="book_open" active={c.page()==="memory"} count={pendingMem()||undefined} keyHint={pendingMem()?undefined:shortcutKbd("memory")||undefined} action={()=>c.go("memory")}/>
      </If>
    </View>
    <If when={c.parallel()} else={
    <Scroll style={{flex:1}} contentStyle={{paddingBottom:18}}>
      <View style={group}><Text style={muted(12,500)}>{tr("项目","Projects")}</Text>
        <IconButton icon="plus" label={tr("选择项目","Select Project")+shortcutTipSuffix("open_project")} action={nav.project} size={14}/>
      </View>
      <Each of={c.projects()}>{folder=>{
        const folderSessions=computed(()=>c.sessions().filter(s=>s.cwd===folder()||c.desk().links.some(l=>l.session===s.session&&l.path===folder())));
        const activeFolder=()=> (c.page()==="project"&&c.projectRoot()===folder()) || (c.page()==="chat"&&!c.sid()&&c.cwd()===folder());
        const toggleFolder=()=>closed.update(a=>a.includes(folder())?a.filter(v=>v!==folder()):[...a,folder()]);
        return <View>
          <View style={{...row,height:32,paddingLeft:10,paddingRight:4,gap:4,borderRadius:radii.field,backgroundColor:activeFolder()?t().selected:"transparent"}} hoverStyle={{backgroundColor:activeFolder()?t().selected:t().hover}}>
            <ActionButton variant="ghost" size="sm" testID={"home-"+folderName(folder())} tooltip={folder()}
              onPress={()=>folderSessions().length>0?toggleFolder():nav.newChat(folder())}
              style={[actionLayout.row, {...row,gap:8,flex:1,height:32}]}>
              <Icon name={collapsed(folder())?"folder":"folder_open"} size={14} color={activeFolder()?t().primary:t().copy}/>
              <Text style={{...text(13,activeFolder()?560:500,activeFolder()?t().ink:t().copy),numberOfLines:1,flex:1}}>{projectLabel(folder())}</Text>
            </ActionButton>
            <IconButton icon="plus" size={12} label={tr("在此项目新建会话","New Chat in Project")} action={()=>nav.newChat(folder())}/>
            <If when={folderSessions().length>0}>
              <IconButton icon={collapsed(folder())?"chevron_right":"chevron_down"} size={12} label={tr("展开或折叠项目","Toggle Project")} action={toggleFolder}/>
            </If>
          </View>
          <If when={!collapsed(folder())&&folderSessions().length>0}>
            <History link={folder()} items={folderSessions()} inset/>
          </If>
        </View>;
      }}</Each>
      <If when={!c.projects().length}>
        <ActionButton variant="ghost" size="sm" onPress={nav.project}
      style={[actionLayout.row, {...row,gap:8,paddingLeft:10,height:32}]}>
          <Icon name="folder" size={14}/><Text style={muted(13)}>{tr("打开文件夹","Open Folder")}</Text>
        </ActionButton>
      </If>
      <If when={recent().length>0||c.archives()}>
        <View style={group}><Text style={muted(12,500)}>{c.archives()?tr("已归档","Archived"):tr("最近会话","Recent")}</Text>
          <IconButton label={c.archives()?tr("返回最近会话","Back to Recent"):tr("显示已归档会话","Show Archived")} icon={c.archives()?"chevron_left":"archive"} size={14} action={()=>c.archives.update(v=>!v)}/>
        </View>
        <History items={recent()}/>
      </If>
    </Scroll>}>
      <ParallelSidebar c={c}/>
    </If>
    <View style={{height:1,marginVertical:6,backgroundColor:t().line}}/>
    <If when={c.desk().places.length>1}>
      <ActionButton variant="ghost" size="sm" testID="switch-space" accessibilityLabel={tr("切换工作空间 · ","Switch Workspace · ")+c.here()} ref={spaces.ref} onPress={spaces.toggle} expanded={spaces.open()}
        style={[actionLayout.row, {...row,height:34,paddingHorizontal:11,gap:9,backgroundColor:spaces.open()?t().hover:"transparent"}]}>
        <Icon name="layers" size={15} color={t().copy}/>
        <Text style={{...text(13.5,560),flex:1,numberOfLines:1}}>{c.here()}</Text>
        <Icon name="chevron_up" size={12} color={t().muted}/>
      </ActionButton>
      <If when={spaces.open()}>
        <NavigationMenu trigger={spaces} placement="top" width={221} title={tr("工作空间","Workspaces")}
          items={c.desk().places.map(space=>({
            id:"space-option-"+space.id,label:space.name,icon:"layers",tooltip:space.name,
            selected:space.id===c.desk().id,hint:space.waiting?tr(`${space.waiting} 项待处理`,`${space.waiting} pending`):undefined,
            action:()=>{if(space.id!==c.desk().id)void c.switchSpace(space.id)}
          }))}
          footer={{id:"manage-spaces",label:tr("管理工作空间","Manage Workspaces"),icon:"settings_2",action:()=>c.manage("空间")}}/>
      </If>
    </If>
    <View style={{...row,marginBottom:12,height:36,gap:6}}>
      <ActionButton variant="ghost" size="sm" testID="device" ref={device.ref} onPress={device.toggle} expanded={device.open()}
      style={[actionLayout.row, {...row,flex:1,gap:8,paddingHorizontal:10,height:32}]}>
        <View><Icon name="laptop" size={16} color={t().ink}/><View style={{position:"absolute",bottom:-1,right:-2,width:8,height:8,borderRadius:radii.round,
          backgroundColor:c.data().worker?t().success:t().muted,borderColor:t().paper,borderWidth:1}}/></View>
        <Text style={text(13,500)}>{tr("本机","Local")}</Text><Text style={{...muted(11.5),...tabular}}>{status()}</Text><Icon name="chevron_down" size={12}/>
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
      <IconButton id="settings" icon="settings" action={()=>c.openSettings()} label={tr("设置与偏好","Settings")+shortcutTipSuffix("settings")}/>
    </View>
    </View>}>
      {/* Single-Sidebar Settings Mode (Decision 1A — Zero 425px Double Sidebar!) */}
      <View style={{flex:1,minHeight:0,gap:12,paddingTop:4}}>
        <ActionButton variant="ghost" size="sm" testID="settings-back" accessibilityLabel={tr("返回工作区","Back to Workspace")}
          onPress={()=>c.go("chat")}
          style={[actionLayout.row,{...row,height:32,paddingHorizontal:10,gap:8,borderRadius:radii.field}]}>
          <Icon name="chevron_left" size={14} color={t().copy}/>
          <Text style={text(13,600)}>{tr("返回工作区","Back to Workspace")}</Text>
        </ActionButton>
        <View style={{...row,gap:6,height:32,paddingLeft:10,paddingRight:4,borderRadius:design.radius.field,borderWidth:1,
          backgroundColor:t().fill,borderColor:settingsFocus()?t().primary:"transparent"}}>
          <Icon name="search" size={14}/>
          <Input cleanable={false} variant="unstyled" testID="settings-search" ref={v=>settingsSearchRef=v}
            accessibilityLabel={tr("搜索设置","Search settings")} value={settingsQuery()} placeholder={tr("搜索设置","Search settings")} autoCorrect={false}
            onChange={e=>settingsQuery.set(e.value)} onCompositionChange={e=>settingsComposing.set(e.composing)}
            onFocus={()=>settingsFocus.set(true)} onBlur={()=>settingsFocus.set(false)}
            onSubmit={()=>{if(!settingsComposing()&&settingsMatches()[0])pickSettings(settingsMatches()[0].name)}}
            style={searchText(28)}/>
          <If when={settingsQuery()}><IconButton id="settings-clear" label={tr("清除搜索","Clear search")} icon="x" size={12} action={()=>{settingsQuery.set("");settingsSearchRef?.focus()}}/></If>
        </View>
        <Scroll keyboardShouldPersistTaps="handled" style={{flex:1}} contentStyle={{gap:2,paddingBottom:20}}>
          <If when={!settingsMatches().length}><Text style={{...muted(13),padding:8}}>{tr("没有匹配的设置","No matching settings")}</Text></If>
          <Each of={settingsMatches()} key={x=>x.id}>{s=>{
            const isActive=()=>(c.settingsSection()||"通用")===s().name;
            return <ActionButton variant="ghost" size="sm" testID={s().id} accessibilityLabel={tr(s().name,s().en)}
              onPress={()=>pickSettings(s().name)} selected={isActive()}
              style={[actionLayout.row,{...row,height:34,gap:10,paddingHorizontal:10,borderRadius:radii.field,
                marginTop:!settingsQuery()&&s().name==="快捷键"?12:0,
                backgroundColor:isActive()?t().selected:"transparent"}]}>
              <Icon name={s().icon} size={14} color={isActive()?t().primary:t().muted}/>
              <Text style={{...text(13,isActive()?600:400,isActive()?t().ink:t().copy),numberOfLines:1,flex:1}}>{tr(s().name,s().en)}</Text>
            </ActionButton>;
          }}</Each>
        </Scroll>
      </View>
    </If>
  </View>;
}

export function Header(p:Props) {
  const {c,nav}=p;
  const naming=linkedSignal(()=>{c.sid();return false}),title=signal("");
  function rename(){
    if(!title().trim())return;
    void c.act("rename",{session:c.sid(),title:title()},()=>naming.set(false));
  }
  const more=menuTrigger();
  const pendingCompareLeases=computed(()=>{
    c.flowRevision();
    if(c.page()!=="chat"||!c.sid())return [];
    const tid=v2ThreadUuidForSession(c.sid());
    if(!tid)return [];
    return v2WorktreeLeasesForThread(tid).filter(l=>l.status==="awaiting_decision");
  });
  const activeSpotlight=computed(()=>{
    c.flowRevision();
    const list=v2ActiveSpotlights();
    return list[0]??null;
  });
  const restoringSpotlight=signal(false);
  async function restoreSpotlightMain(){
    const sp=activeSpotlight();
    if(!sp||restoringSpotlight())return;
    restoringSpotlight.set(true);
    try{
      await v2WorktreeSpotlightDisable(sp.workspace_id);
      c.flowRevision.update(n=>n+1);
      void c.loadRepoBrief();
    }catch(e){
      c.error.set((e as Error).message);
    }finally{
      restoringSpotlight.set(false);
    }
  }
  const gitDiffSummary=computed(()=>{
    c.flowRevision();
    const brief=c.repoBrief();
    if(!brief?.isRepo)return null;
    const tid=v2ThreadUuidForSession(c.sid());
    let add=0,del=0;
    if(tid){
      for(const pt of v2PatchesForThread(tid)){
        for(const f of pt.files_changed){add+=f.additions||0;del+=f.deletions||0;}
      }
    }
    const dirtyCount = typeof brief.dirty === "number" ? brief.dirty : brief.dirty ? 1 : 0;
    return {branch:brief.branch||"HEAD",dirty:dirtyCount,add,del};
  });
  function commands():MenuRow[]{
    const chat=c.page()==="chat"&&!!c.sid(),root=c.selected()?.cwd;
    const list:MenuRow[]=[
      {id:"more-commands",label:tr("命令面板","Command Palette"),icon:"search",hint:shortcutKbd("command_palette",true)||undefined,action:()=>c.launcher.set("all")},
      {id:"more-mode",label:c.focusMode()?tr("切换到工程模式","Switch to Engineering Mode"):tr("切换到专注模式","Switch to Focus Mode"),icon:"sliders_horizontal",hint:c.focusMode()?tr("当前专注","Focus"):tr("当前工程","Eng"),action:()=>c.setFocusMode(!c.focusMode())},
      {id:"more-theme",label:dark()?tr("切换到浅色外观","Switch to Light Mode"):tr("切换到深色外观","Switch to Dark Mode"),icon:dark()?"sun":"moon",action:nav.toggleTheme},
      {id:"more-locale",label:tr("切换为 English","Switch to 简体中文"),icon:"globe",hint:locale()==="zh-CN"?"EN":"中文",action:()=>setLocale(locale()==="zh-CN"?"en-US":"zh-CN")},
    ];
    if(chat)list.push(
      {id:"more-rename",label:tr("重命名…","Rename…"),icon:"square_pen",divider:true,action:()=>{title.set(c.selected()?.title??"");naming.set(true)}},
      {id:"more-archive",label:c.selected()?.archived?tr("取消归档","Unarchive"):tr("归档会话","Archive Chat"),icon:"archive",disabled:c.busy(),
        action:()=>void c.act("archive",{session:c.sid(),archive:!c.selected()?.archived})});
    if(c.sid()&&root)list.push({id:"more-in-project",label:tr("在当前项目新建会话","New Chat in Project"),icon:"folder",action:()=>nav.newChat(root)});
    return list;
  }
  return <View desktop={{windowDrag:true}} style={{...row,height:barHeight,paddingLeft:c.visibleSide()||(c.visiblePanel()&&c.dockLeft())?22:controlsInset(90),paddingRight:20,gap:9}}>
    <If when={!c.visibleSide()}><IconButton id="show-sidebar" icon="panel_left" action={nav.toggle} label={tr("展开侧栏","Show Sidebar")+shortcutTipSuffix("sidebar")}/></If>
    <If when={c.page()!=="chat"}>
      <If when={c.page()!=="personal"||!c.visibleSide()}>
        <IconButton icon="chevron_left" id="back" label={c.pages().at(-1)&&c.pages().at(-1)!=="chat"?tr("返回上一页","Back"):tr("返回会话","Back to Chat")} action={c.back}/>
      </If>
      <Text style={text(14,600)}>{c.page()==="memory"?tr("规则与记忆","Rules & Memory"):c.page()==="personal"?tr("设置","Settings"):c.page()==="inbox"?tr("收件箱","Inbox"):c.page()==="desk"?tr("工作空间","Workspaces"):tr("会话","Chat")}</Text>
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
        <If when={naming()} else={<Text style={{...text(14,550),numberOfLines:1,flexShrink:1}}>{c.selected()?.title||tr("会话","Chat")}</Text>}>
          <Input accessibilityLabel={tr("会话名称","Chat title")} cleanable={false} autoFocus value={title()} onChange={e=>title.set(e.value)} onSubmit={rename} style={{...text(14),width:150,height:30,backgroundColor:t().fill}}/>
          <IconButton icon="check" label={tr("确认名称","Confirm title")} action={rename}/><IconButton icon="x" label={tr("取消重命名","Cancel rename")} action={()=>naming.set(false)}/>
        </If>
        <If when={!naming()&&c.stream().length>=6}><Outline c={c}/></If>
      </View>
    </If>
    <View style={{flex:1}}/>
    <If when={c.page()!=="chat"&&c.page()!=="personal"&&c.page()!=="memory"&&c.page()!=="inbox"&&c.pages().length&&c.pages().at(-1)!=="chat"}>
      <ActionButton variant="ghost" size="sm" accessibilityLabel={tr("返回会话","Back to Chat")} onPress={()=>c.go("chat")}
      style={[actionLayout.stack, {padding:6}]}><Text style={muted(12,500)}>{tr("返回会话","Back to Chat")}</Text></ActionButton>
    </If>
    <If when={!c.visibleSide()&&c.badge()}><IconButton id="top-inbox" icon="inbox" label={tr("收件箱","Inbox")} color={t().primary} action={()=>c.go("inbox")}/></If>
    <If when={activeSpotlight()}>
      {(sp)=>(
        <View testID="spotlight-active-banner" style={{...row,height:28,paddingHorizontal:10,gap:6,borderRadius:radii.round,borderWidth:1,borderColor:t().warning+"55",backgroundColor:t().warning+"18"}}>
          <View style={{width:6,height:6,borderRadius:radii.round,backgroundColor:t().warning}}/>
          <Text style={text(11.5,560,t().warning)}>
            {tr(`镜像试跑中 (${sp().mirrored_files} 文件)`,`Spotlight (${sp().mirrored_files} files)`)}
          </Text>
          <ActionButton variant="ghost" size="xs" testID="spotlight-restore-main" disabled={restoringSpotlight()} onPress={()=>void restoreSpotlightMain()}
            style={[actionLayout.row,{height:22,paddingHorizontal:6}]}>
            <Text style={text(11.5,600,t().ink)}>{tr("恢复主仓","Restore Main")}</Text>
          </ActionButton>
        </View>
      )}
    </If>
    <If when={c.page()==="chat"&&c.chatWidth()>380?gitDiffSummary():null}>
      {(gs)=>(
        <ActionButton variant="ghost" size="xs" testID="header-git-diff-pill"
          accessibilityLabel={tr("打开 Git 变更审查","Open Git Changes Review")}
          tooltip={`${gs().branch}${gs().dirty?` · ${gs().dirty} modified`:""}`}
          onPress={()=>c.show("git")}
          style={[actionLayout.row,{...row,height:28,paddingHorizontal:9,gap:6,borderRadius:radii.round,borderWidth:1,borderColor:t().line,backgroundColor:c.visiblePanel()&&c.tab()==="git"?t().faint:t().fill}]}
          hoverStyle={{backgroundColor:t().hover}}>
          <Icon name="git_branch" size={12} color={t().primary}/>
          <Text style={{...text(11.5,540,t().ink),maxWidth:96,numberOfLines:1}}>{gs().branch}</Text>
          <If when={gs().dirty>0}>
            <Text style={{...muted(11,500),...tabular}}>{tr(`${gs().dirty} 改`,`${gs().dirty}f`)}</Text>
          </If>
          <If when={gs().add>0}><Text style={{...text(11,560,t().success),fontFamily:"Menlo",...tabular}}>+{gs().add}</Text></If>
          <If when={gs().del>0}><Text style={{...text(11,560,t().danger),fontFamily:"Menlo",...tabular}}>−{gs().del}</Text></If>
        </ActionButton>
      )}
    </If>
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
    <View style={{...row,gap:2,alignItems:"center"}}>
      <If when={!c.focusMode()&&c.page()==="chat"&&c.sid()&&!(c.visiblePanel()&&c.tab()==="overview")}>
        <ActionButton variant="ghost" size="sm" testID="overview-panel" accessibilityLabel={tr("会话脉络","Session Overview")} tooltip={tr("会话脉络与产物索引","Session Overview & Artifacts")+shortcutTipSuffix("overview")}
          onPress={c.openOverviewPanel}
          style={[actionLayout.row, {...row,gap:5,height:28,paddingHorizontal:8,borderRadius:radii.field}]}
          hoverStyle={{backgroundColor:t().hover}}>
          <Icon name="compass" size={14} color={t().muted}/>
          <If when={c.chatWidth()>640}><Text style={muted(12,500)}>{tr("脉络","Overview")}</Text></If>
        </ActionButton>
      </If>
      <If when={!c.focusMode()&&c.page()==="chat"&&(c.sid()||c.panel()||c.cwd())}>
        <If when={c.cwd()}><IconButton id="dock" icon="terminal" size={14} label={tr("终端","Terminal")+shortcutTipSuffix("terminal")} color={c.consoleOpen()?t().primary:t().muted} action={()=>c.consoleOpen.update(x=>!x)}/></If>
        <IconButton id="work" icon="panel_right" size={14} label={c.panel()?tr("收起检查器","Close Inspector"):tr("打开检查器","Open Inspector")} color={c.panel()?t().primary:t().muted} action={c.togglePanel}/>
      </If>
      <View ref={more.ref}><IconButton id="more-options" icon="ellipsis" size={14} label={tr("更多选项","More Options")} action={more.toggle}/></View>
      <If when={more.open()}><NavigationMenu trigger={more} width={258} align="end" items={commands()}/></If>
    </View>
  </View>;
}

