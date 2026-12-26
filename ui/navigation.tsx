import { radii, actionLayout, design } from "./design";
import {
  Button as ActionButton,
  ContextMenu,
  DropdownMenuItem,
  DropdownMenuSeparator,
  Input,
  type InputRef,
} from "nsh-longbridge";

import {Segments} from "./controls";
import { linkedSignal, Text, View, Scroll, Overlay, signal, computed, effect, cleanup, setColorScheme, platform, keymap, PanResponder, windowSize, type ViewRef } from "nsh";
import {Outline} from "./outline";
import {barHeight,controlsInset} from "./windowBar";
import {menuTrigger, NavigationMenu, type MenuRow} from "./navigationMenu";
import {SheetShield, StudioToast} from "./surfaces";
import {dragReference} from "./references";
import {searchText} from "./formControls";
import {settingsSections, type SettingsCategory} from "./settings";
import {recordingShortcut, shortcutBinding, shortcutKbd, shortcutTipSuffix} from "./shortcuts";
import {canZoomIn, canZoomOut, formatZoomPercent, isDefaultZoom, resetUiZoom, sz, uiZoom, zoomIn, zoomOut} from "./zoom";

import { Menu, type MenuItem } from "nsh/desktop";
import { type Client, type Session, nameOf, folderName } from "./client";
import { locale, setLocale, toggleLocale, tr } from "./i18n/index.ts";
import {
  v2BranchForWorkspace,
  v2DaemonStatus,
  v2DiscussionsForThread,
  v2LastExcerptForThread,
  v2LatestLedgerForThread,
  v2PatchesForThread,
  v2ProbeAgents,
  v2QueuedMessagesForThread,
  v2RunNodesForRun,
  v2RunsForThread,
  v2SuggestedMemoryCount,
  v2ThreadUuidForSession,
  v2WorktreeLeasesForThread,
} from "./v2Bridge";
import { theme as t, Icon, IconButton, Hint, text, muted, mono, row, center, dark, ring, tabular, motion, quiet, singleLine } from "./common";
import { AgentMark } from "./agentMark";
import { MiniLevels } from "./agentScore";
import { ParallelHeaderTrigger } from "./parallelFloatSwitch";
import {
  DEFAULT_PROJECT_VISIBLE_SESSIONS,
  SIDEBAR_DEFAULT_WIDTH,
  deriveSessionMeta,
  formatShortRelativeTime,
  resolveSidebarDrag,
  sliceProjectSessions,
} from "./sidebarLogic";
import type { IconName } from "./icons";

export function navigation(c:Client) {
  function search() {c.launcher.set("search")}
  function newChat(cwd:string|null=null) {c.switchTo(0,cwd);}
  function toggle() {
    const on=!c.visibleSide();c.side.set(on);c.forceSide.set(on);if(on)c.maximized.set(false);
  }
  function toggleTheme() {setColorScheme(dark()?"light":"dark");}
  const project=c.pick;
  const shortcutOf=(id:string)=>shortcutBinding(id)||undefined;
  const actions:Record<string,()=>void>={
    new_chat:()=>newChat(),
    open_project:project,
    command_palette:()=>c.launcher.set("all"),
    search_chats:search,
    quick_file:()=>c.launcher.set("files"),
    inbox:()=>c.go("inbox"),
    memory:()=>c.go("memory"),
    settings:()=>c.openSettings(),
    overview:c.openOverviewPanel,
    models:()=>c.openModels(),
    agent_codex:()=>c.select("codex"),
    agent_claude:()=>c.select("claude"),
    git:()=>{if(c.cwd()){c.go("chat");c.show("git")}else c.pick()},
    terminal:()=>{if(c.cwd()){c.go("chat");c.consoleOpen.update(v=>!v)}else c.pick()},
    sidebar:toggle,
    zoom_in:()=>void zoomIn(),
    zoom_out:()=>void zoomOut(),
    zoom_reset:()=>void resetUiZoom(),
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
  // Suspend all bindings while the user is recording a new shortcut in Settings.
  effect(()=>{
    if(recordingShortcut())return;
    const disposers:(() => void)[]=[];
    const boundKeys=new Set<string>();
    for(const id of Object.keys(actions)){
      const key=shortcutOf(id);
      if(!key)continue;
      boundKeys.add(key);
      try{
        disposers.push(keymap.bind(key,()=>invokeAction(id),{when:"always",overFocused:true}));
      }catch(e){
        console.warn("无法绑定快捷键",id,key,e);
      }
    }
    // On US keyboards `+` is Shift+=, so also accept `mod+shift+plus` when `zoom_in` is bound to `mod+plus`.
    if(shortcutOf("zoom_in")==="mod+plus"&&!boundKeys.has("mod+shift+plus")){
      try{
        disposers.push(keymap.bind("mod+shift+plus",()=>invokeAction("zoom_in"),{when:"always",overFocused:true}));
      }catch(e){
        console.warn("无法绑定快捷键","zoom_in_shift","mod+shift+plus",e);
      }
    }
    return ()=>{for(const dispose of disposers)dispose()};
  });
  if(platform.os==="macos") {
    effect(()=>{
      locale();
      const zoom=uiZoom();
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
          {label:tr("放大界面","Zoom In"),shortcut:menuShortcut("zoom_in"),disabled:!canZoomIn(zoom),onSelect:()=>invokeAction("zoom_in")},
          {label:tr("缩小界面","Zoom Out"),shortcut:menuShortcut("zoom_out"),disabled:!canZoomOut(zoom),onSelect:()=>invokeAction("zoom_out")},
          {label:isDefaultZoom(zoom)?tr("实际大小 (100%)","Actual Size (100%)"):tr(`实际大小 (当前 ${formatZoomPercent(zoom)})`,`Actual Size (${formatZoomPercent(zoom)})`),shortcut:menuShortcut("zoom_reset"),disabled:isDefaultZoom(zoom),onSelect:()=>invokeAction("zoom_reset")},sep,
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
  const device=menuTrigger();
  const rowMore=menuTrigger();
  const folderMore=menuTrigger();
  const archiveTrigger=menuTrigger();

  const closed=signal<string[]>([]);
  const expandedProjects=signal<string[]>([]);
  const hoveredFolder=signal("");
  const folderMenuPath=signal("");
  const hoveredSid=signal(0);
  const rowMenuSession=signal<Session|null>(null);
  const renamingSid=signal(0);
  const renameDraft=signal("");
  const dragging=signal(false);
  const resizeHover=signal(false);
  const snapCollapse=signal(false);
  const archiveQuery=signal("");
  const archiveShown=signal(false);
  const archiveToast=signal<{session:number;title:string;archived:boolean}|null>(null);

  // Single shared hover preview state (1 natively anchored Overlay, zero remount, zero measure lag)
  const rowRefs=new Map<number,ViewRef>();
  const rowMoreRefs=new Map<number,ViewRef>();
  const folderMoreRefs=new Map<string,ViewRef>();
  const previewTarget=signal<{session:number;link?:string}|null>(null);
  const previewAnchor=signal<ViewRef|null>(null);
  const previewMounted=signal(false);
  const previewEntered=signal(false);
  let previewOpenTimer:number|undefined;
  let previewCloseTimer:number|undefined;
  let previewUnmountTimer:number|undefined;
  let previewFrame:number|undefined;
  let hoverRowClearTimer:number|undefined;
  let hoverFolderClearTimer:number|undefined;
  let archiveFrame:number|undefined;
  let toastTimer:number|undefined;

  // Authoritative v7 sidebar translucent tokens derived strictly from semantic theme()
  const sideHover=()=>t().ink.slice(0,7)+(dark()?"0f":"0c");
  const sideSelected=()=>t().ink.slice(0,7)+(dark()?"17":"12");
  const sideHoverIcon=()=>t().ink.slice(0,7)+(dark()?"1c":"14");
  const sideDivider=()=>t().ink.slice(0,7)+(dark()?"12":"10");
  const cardBorder=()=>t().ink.slice(0,7)+(dark()?"17":"11");
  const branchBorder=()=>t().ink.slice(0,7)+(dark()?"15":"13");

  function clearPreviewTimers(){
    clearTimeout(previewOpenTimer);
    clearTimeout(previewCloseTimer);
    clearTimeout(previewUnmountTimer);
    if(previewFrame!==undefined)cancelAnimationFrame(previewFrame);
    previewOpenTimer=undefined;
    previewCloseTimer=undefined;
    previewUnmountTimer=undefined;
    previewFrame=undefined;
  }
  function hidePreviewImmediate(){
    clearPreviewTimers();
    previewEntered.set(false);
    previewMounted.set(false);
    previewAnchor.set(null);
    previewTarget.set(null);
  }
  function anyOverlayOpen(){
    return device.open()||rowMore.open()||folderMore.open()||archiveTrigger.open()||dragging()||!!renamingSid();
  }
  function scheduleShowPreview(sid:number,link?:string){
    if(anyOverlayOpen()){hidePreviewImmediate();return;}
    clearTimeout(previewCloseTimer);
    clearTimeout(previewUnmountTimer);
    previewCloseTimer=undefined;
    previewUnmountTimer=undefined;
    const ref=rowRefs.get(sid);
    if(!ref)return;

    if(previewMounted()){
      // Warm switch or cancel-exit: keep single Overlay alive, reposition synchronously in Rust
      clearTimeout(previewOpenTimer);
      previewOpenTimer=undefined;
      previewAnchor.set(ref);
      previewTarget.set({session:sid,link});
      previewEntered.set(true);
      return;
    }

    clearTimeout(previewOpenTimer);
    previewOpenTimer=setTimeout(()=>{
      if(anyOverlayOpen())return;
      const liveRef=rowRefs.get(sid);
      if(!liveRef)return;
      previewAnchor.set(liveRef);
      previewTarget.set({session:sid,link});
      previewEntered.set(false);
      previewMounted.set(true);
      previewFrame=requestAnimationFrame(()=>previewEntered.set(true));
    },150);
  }
  function scheduleHidePreview(){
    clearTimeout(previewOpenTimer);
    previewOpenTimer=undefined;
    clearTimeout(previewCloseTimer);
    previewCloseTimer=setTimeout(()=>{
      previewEntered.set(false);
      clearTimeout(previewUnmountTimer);
      previewUnmountTimer=setTimeout(()=>{
        if(!previewEntered()){
          previewMounted.set(false);
          previewAnchor.set(null);
          previewTarget.set(null);
        }
      },110);
    },75);
  }

  function closeRowMenu(){
    rowMore.close();
    rowMenuSession.set(null);
  }
  function openRowMenu(s:Session){
    hidePreviewImmediate();
    const anchor=rowMoreRefs.get(s.session)||rowRefs.get(s.session);
    if(!anchor)return;
    rowMore.ref(anchor);
    rowMenuSession.set(s);
    if(!rowMore.open())rowMore.open.set(true);
  }
  function closeFolderMenu(){
    folderMore.close();
    folderMenuPath.set("");
  }
  function openFolderMenuFor(folder:string){
    hidePreviewImmediate();
    const anchor=folderMoreRefs.get(folder);
    if(!anchor)return;
    folderMore.ref(anchor);
    folderMenuPath.set(folder);
    if(!folderMore.open())folderMore.open.set(true);
  }
  function closeArchivePopover(){
    if(archiveFrame!==undefined)cancelAnimationFrame(archiveFrame);
    archiveShown.set(false);
    archiveTrigger.close();
    archiveQuery.set("");
  }
  function toggleArchivePopover(){
    hidePreviewImmediate();
    if(archiveTrigger.open()){
      closeArchivePopover();
      return;
    }
    archiveQuery.set("");
    archiveShown.set(false);
    archiveTrigger.open.set(true);
    archiveFrame=requestAnimationFrame(()=>archiveShown.set(true));
  }
  function dismissArchiveToast(){
    clearTimeout(toastTimer);
    toastTimer=undefined;
    archiveToast.set(null);
  }

  cleanup(()=>{
    clearPreviewTimers();
    clearTimeout(hoverRowClearTimer);
    clearTimeout(hoverFolderClearTimer);
    if(archiveFrame!==undefined)cancelAnimationFrame(archiveFrame);
    clearTimeout(toastTimer);
  });

  const collapsed=(path:string)=>closed().includes(path)===c.data().sessions.some(s=>s.cwd===path);
  const recent=computed(()=>c.sessions().filter(s=>!s.cwd));
  const allArchived=computed(()=>c.data().sessions.filter(s=>!s.hidden&&!!s.archived));
  const filteredArchived=computed(()=>{
    const q=archiveQuery().toLowerCase().trim();
    const items=allArchived();
    if(!q)return items;
    return items.filter(s=>s.title.toLowerCase().includes(q)||(s.cwd?folderName(s.cwd).toLowerCase().includes(q):false));
  });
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
  effect(()=>{
    if(renamingSid())return keymap.bind({escape:()=>renamingSid.set(0)},{when:"always",forFocus:true});
  });
  const readyAgentsCount=computed(()=>c.agents().filter(h=>!c.unavailable(h)).length);
  const localTip=()=>{
    if(!c.data().worker)return tr("本地服务未连接（点击管理）","Local daemon offline (click to manage)");
    if(c.data().draining)return tr("正在停止本地服务","Stopping local daemon");
    const ready=readyAgentsCount(),total=c.agents().length;
    if(c.data().active.length>0)return tr(`本机 · ${c.data().active.length} 运行中 · ${ready}/${total} 就绪`,`Local · ${c.data().active.length} running · ${ready}/${total} ready`);
    return total>0?tr(`本机 · ${ready}/${total} 执行者就绪`,`Local · ${ready}/${total} agents ready`):tr("本机 · 运行中","Local · Running");
  };

  let dragStartWidth=SIDEBAR_DEFAULT_WIDTH;
  let dragMoved=false;
  let lastHandleTap=0;
  const resizePan=PanResponder.create({
    onStartShouldSetPanResponder:()=>true,
    onPanResponderGrant:()=>{
      hidePreviewImmediate();
      dragStartWidth=c.sidebarWidth();
      dragMoved=false;
      dragging.set(true);
      snapCollapse.set(false);
    },
    onPanResponderMove:(_,s)=>{
      if(Math.abs(s.dx)>=2)dragMoved=true;
      const next=resolveSidebarDrag(dragStartWidth,s.dx);
      snapCollapse.set(next.shouldCollapse);
      if(!next.shouldCollapse)c.setSidebarWidth(next.width,false);
    },
    onPanResponderRelease:()=>{
      dragging.set(false);
      if(!dragMoved){
        const now=Date.now();
        if(now-lastHandleTap<320){
          lastHandleTap=0;
          c.setSidebarWidth(SIDEBAR_DEFAULT_WIDTH,true);
        }else{
          lastHandleTap=now;
        }
        snapCollapse.set(false);
        return;
      }
      if(snapCollapse()){
        snapCollapse.set(false);
        c.side.set(false);
        c.forceSide.set(false);
        return;
      }
      c.setSidebarWidth(c.sidebarWidth(),true);
    },
    onPanResponderTerminate:()=>{
      dragging.set(false);
      snapCollapse.set(false);
    },
  });

  function startRename(s:Session){
    hidePreviewImmediate();
    renameDraft.set(s.title);
    renamingSid.set(s.session);
  }
  function commitRename(sid:number){
    const next=renameDraft().trim();
    renamingSid.set(0);
    if(!next)return;
    void c.act("rename",{session:sid,title:next});
  }
  function toggleArchive(s:Session,showFeedback=true){
    hidePreviewImmediate();
    const nextArchived=!s.archived;
    void c.act("archive",{session:s.session,archive:nextArchived});
    if(showFeedback){
      clearTimeout(toastTimer);
      archiveToast.set({session:s.session,title:s.title,archived:nextArchived});
      toastTimer=setTimeout(()=>archiveToast.set(null),4200);
    }
  }

  function sessionMeta(item:Session,link?:string){
    c.flowRevision();
    locale();
    const tid=v2ThreadUuidForSession(item.session);
    const curJob=c.data().active.find(a=>a.session===item.session);
    const hasBranch=c.desk().branches.some(b=>b.session===item.session);
    const runs=tid?v2RunsForThread(tid):[];
    const latestRun=runs[runs.length-1];
    const latestRunNodes=latestRun?v2RunNodesForRun(latestRun.id):[];
    const discussions=tid?v2DiscussionsForThread(tid):[];
    const worktreeLeases=tid?v2WorktreeLeasesForThread(tid):[];
    const patches=tid?v2PatchesForThread(tid):[];
    const queuedCount=tid?v2QueuedMessagesForThread(tid).length:0;
    const ledger=tid?v2LatestLedgerForThread(tid):undefined;
    const activeMsgs=c.data().current?.session===item.session?c.data().current?.messages:undefined;
    const liveReply=activeMsgs?.slice().reverse().find(m=>m.role==="assistant"&&m.body?.trim())?.body;
    const lastMessageExcerpt=liveReply||(tid?v2LastExcerptForThread(tid):"");
    const wsPath=link||item.cwd;
    const wsBranch=wsPath&&c.cwd()===wsPath&&c.repoBrief()?.branch
      ?c.repoBrief()!.branch
      :v2BranchForWorkspace(wsPath);
    return deriveSessionMeta({
      title:item.title,
      cwd:item.cwd,
      archived:!!item.archived,
      updatedAt:item.updated_at,
      jobState:curJob?.state,
      jobHarness:curJob?.harness,
      jobPreview:curJob?.preview,
      workerOnline:c.data().worker,
      hasWorktreeBranch:hasBranch,
      workspaceBranch:wsBranch,
      runs,
      latestRunNodes,
      discussions,
      worktreeLeases,
      patches,
      queuedCount,
      ledgerSummary:ledger?.changes_digest?.[0]||ledger?.goal_md,
      lastMessageExcerpt,
      isZh:locale()==="zh-CN",
    });
  }

  const previewData=computed(()=>{
    const target=previewTarget();
    if(!target)return null;
    const item=c.data().sessions.find(s=>s.session===target.session);
    if(!item)return null;
    return {item,meta:sessionMeta(item,target.link)};
  });

  const rowMenuItems=computed<MenuRow[]>(()=>{
    const s=rowMenuSession();
    if(!s)return [];
    const m=sessionMeta(s);
    const busyArchive=m.status==="running"||m.status==="waiting";
    const items:MenuRow[]=[
      {id:"row-rename",label:tr("重命名…","Rename…"),icon:"square_pen",action:()=>startRename(s)},
      {id:"row-ref",label:tr("引用到当前会话","Reference in Current Chat"),icon:"paperclip",action:()=>c.pin({kind:"session",session:s.session})},
    ];
    if(s.cwd){
      items.push({id:"row-new-in-proj",label:tr("在此项目新建会话","New Chat in Project"),icon:"plus",action:()=>nav.newChat(s.cwd)});
    }
    items.push({
      id:"row-archive",
      divider:true,
      label:s.archived?tr("取消归档","Unarchive"):tr("归档会话","Archive Chat"),
      icon:s.archived?"rotate_ccw":"archive",
      hint:busyArchive?tr("进行中","Active"):undefined,
      disabled:busyArchive,
      action:()=>toggleArchive(s),
    });
    return items;
  });

  const folderMenuItems=computed<MenuRow[]>(()=>{
    const folder=folderMenuPath();
    if(!folder)return [];
    const isCollapsed=collapsed(folder);
    return [
      {id:"folder-new-chat",label:tr("在此项目新建会话","New Chat in Project"),icon:"square_pen",action:()=>nav.newChat(folder)},
      {id:"folder-settings",label:tr("项目规则与设置","Project Rules & Settings"),icon:"settings_2",action:()=>c.openProject(folder)},
      {
        id:"folder-toggle",
        divider:true,
        label:isCollapsed?tr("展开项目","Expand Project"):tr("折叠项目","Collapse Project"),
        icon:isCollapsed?"folder_open":"folder",
        action:()=>closed.update(a=>a.includes(folder)?a.filter(v=>v!==folder):[...a,folder]),
      },
    ];
  });

  const group=()=>({...row,minHeight:sz(22),marginTop:sz(10),marginBottom:sz(4),paddingLeft:sz(8),paddingRight:sz(4),justifyContent:"space-between"}) as const;
  const selected=(active:boolean)=>({
    backgroundColor:active?sideSelected():undefined,
  });

  function sideIconBtn(q:{id?:string;icon:IconName;label:string;action:()=>void;size?:number;box?:number;radius?:number;color?:string}){
    const box=q.box??26;
    return <ActionButton variant="ghost" size="xs" iconOnly testID={q.id}
      accessibilityLabel={q.label} tooltip={<Hint label={q.label}/>}
      onPress={q.action}
      style={[actionLayout.square,{width:sz(box),height:sz(box),borderRadius:sz(q.radius??7),...motion(85,"backgroundColor")}]}
      hoverStyle={{backgroundColor:sideHover()}}>
      <Icon name={q.icon} size={q.size??14.5} color={q.color??t().muted}/>
    </ActionButton>;
  }

  function NavItem(q:{id?:string;label:string;icon:IconName;action:()=>void;active:boolean;count?:number;dot?:boolean;keyHint?:string}) {
    return <ActionButton variant="ghost" size="sm" testID={q.id} onPress={()=>{hidePreviewImmediate();q.action()}} accessibilityLabel={q.label} selected={q.active}
      style={[actionLayout.row,{...row,...selected(q.active),width:"100%",minHeight:sz(29),height:sz(29),paddingHorizontal:sz(8),gap:sz(8),borderRadius:sz(9),...motion(85,"backgroundColor")}]}
      hoverStyle={{backgroundColor:q.active?sideSelected():sideHover()}}>
      <View style={{...center,width:sz(15),flexShrink:0}}>
        <Icon name={q.icon} size={14.5} color={q.active?t().primary:t().muted}/>
      </View>
      <View style={{flex:1,minWidth:0}}>
        <Text style={{...text(13,q.active?500:400,q.active?t().ink:t().copy),numberOfLines:1}}>{q.label}</Text>
      </View>
      <If when={q.dot}><View accessibilityLabel={tr("有未读动态","Unread activity")} style={{width:6,height:6,borderRadius:radii.round,backgroundColor:t().primary,flexShrink:0}}/></If>
      <If when={q.keyHint}>
        <View style={{flexShrink:0}}>
          <Text style={{...text(11,400,t().muted),opacity:0.58,letterSpacing:0.4,...tabular}}>{q.keyHint!}</Text>
        </View>
      </If>
      <If when={q.count}>
        <View style={{...center,minWidth:sz(17),height:sz(17),paddingHorizontal:sz(5),borderRadius:radii.round,flexShrink:0,
          backgroundColor:q.icon==="inbox"?t().primary:t().primarySubtle}}>
          <Text style={{...text(10.5,600,q.icon==="inbox"?t().contrast:t().primary),...tabular}}>{String(q.count)}</Text>
        </View>
      </If>
    </ActionButton>;
  }

  function projectLabel(path:string) {
    const branch=c.desk().branches.find(b=>b.kind!=="dialog"&&(c.data().sessions.some(s=>s.session===b.session&&s.cwd===path)||c.desk().links.some(l=>l.session===b.session&&l.path===path)));
    if(!branch)return folderName(path);
    return folderName(path)+(branch.kind==="history"?tr(" · 历史副本"," · History"):tr(" · 工作副本"," · Worktree"));
  }

  function History(q:{items:Session[];inset?:boolean;link?:string}) {
    return <View style={{gap:2}}>
    <Each of={q.items} key={s=>s.session}>{s=>{
      const active=()=>c.sid()===s().session&&c.page()==="chat"&&(!q.link||q.link===s().cwd);
      const meta=computed(()=>sessionMeta(s(),q.link));
      const source=()=>({kind:"session" as const,session:s().session});
      const drag=dragReference(c,source);
      const isRenaming=()=>renamingSid()===s().session;
      const isMenuOpen=()=>rowMore.open()&&rowMenuSession()?.session===s().session;
      const rowHot=()=>!isRenaming()&&(hoveredSid()===s().session||isMenuOpen());
      const archiveDisabled=()=>meta().status==="running"||meta().status==="waiting";

      const rowTrigger=<View {...drag} ref={v=>{if(v)rowRefs.set(s().session,v)}} testID={q.link&&q.link!==s().cwd?"linked-"+q.link+"-"+s().session:"session-"+s().session} role="button"
        onPress={()=>{if(!isRenaming()){hidePreviewImmediate();c.switchTo(s().session)}}}
        onMouseEnter={()=>{
          clearTimeout(hoverRowClearTimer);
          hoveredSid.set(s().session);
          scheduleShowPreview(s().session,q.link);
        }}
        onMouseLeave={()=>{
          clearTimeout(hoverRowClearTimer);
          hoverRowClearTimer=setTimeout(()=>{if(hoveredSid()===s().session)hoveredSid.set(0)},25);
          scheduleHidePreview();
        }}
        accessibilityLabel={s().title}
        focusVisibleStyle={ring(true)}
        accessibilityState={{selected:active()}}
        style={{
          ...row,
          backgroundColor:active()?sideSelected():rowHot()?sideHover():undefined,
          height:sz(31),
          marginLeft:q.inset?sz(14):0,
          paddingLeft:q.inset?sz(11):sz(8),
          paddingRight:sz(9),
          gap:sz(8),
          borderRadius:sz(9),
          ...motion(85,"backgroundColor"),
        }}
        hoverStyle={{backgroundColor:active()?sideSelected():sideHover()}}>
        <If when={isRenaming()} else={<>
          <Text style={{...text(13,active()?500:400,t().ink),numberOfLines:1,flex:1}}>{s().title}</Text>
          <View style={{flexShrink:0,minWidth:sz(22),height:sz(22),alignItems:"flex-end",justifyContent:"center"}}>
            <If when={rowHot()} else={
              <If when={meta().status==="running"} else={
                <If when={meta().status==="waiting"} else={
                  <If when={meta().status==="queued"} else={
                    <If when={meta().shortTime}>
                      <Text style={{...text(11.5,400,t().muted),opacity:0.68,...tabular}}>{meta().shortTime}</Text>
                    </If>
                  }>
                    <View testID={"session-liveness-"+s().session} style={{width:sz(14),height:sz(14),alignItems:"center",justifyContent:"center"}}>
                      <View style={{width:sz(6.5),height:sz(6.5),borderRadius:radii.round,backgroundColor:c.data().worker?t().queue:t().muted}}/>
                    </View>
                  </If>
                }>
                  <View testID={"session-liveness-"+s().session} style={{width:sz(14),height:sz(14),alignItems:"center",justifyContent:"center"}}>
                    <View style={{width:sz(8),height:sz(8),borderRadius:radii.round,borderWidth:1.8,borderColor:c.data().worker?(dark()?t().warning:t().dirty):t().muted,backgroundColor:c.data().worker?t().warningSubtle:"transparent"}}/>
                  </View>
                </If>
              }>
                <View testID={"session-liveness-"+s().session} style={{width:sz(14),height:sz(14),alignItems:"center",justifyContent:"center"}}>
                  <MiniLevels active={c.data().worker} color={c.data().worker?t().primary:t().muted}/>
                </View>
              </If>
            }>
              <View style={{...row,gap:1}}>
                <ActionButton variant="ghost" size="xs" iconOnly disabled={archiveDisabled()}
                  testID={"session-archive-"+s().session}
                  accessibilityLabel={s().archived?tr("取消归档","Unarchive"):tr("归档会话","Archive Chat")}
                  tooltip={<Hint label={archiveDisabled()?tr("进行中的会话暂不可归档","Cannot archive active session"):s().archived?tr("取消归档","Unarchive"):tr("归档会话","Archive Chat")}/>}
                  onPress={()=>toggleArchive(s())}
                  style={[actionLayout.square,{width:sz(22),height:sz(22),borderRadius:sz(6)}]}
                  hoverStyle={{backgroundColor:sideHoverIcon()}}>
                  <Icon name={s().archived?"rotate_ccw":"archive"} size={13} color={t().muted}/>
                </ActionButton>
                <View ref={v=>{if(v)rowMoreRefs.set(s().session,v)}}>
                  <ActionButton variant="ghost" size="xs" iconOnly
                    testID={"session-more-"+s().session}
                    accessibilityLabel={tr("更多会话操作","More Session Actions")}
                    expanded={isMenuOpen()}
                    onPress={()=>isMenuOpen()?closeRowMenu():openRowMenu(s())}
                    style={[actionLayout.square,{width:sz(22),height:sz(22),borderRadius:sz(6),backgroundColor:isMenuOpen()?sideHoverIcon():undefined}]}
                    hoverStyle={{backgroundColor:sideHoverIcon()}}>
                    <Icon name="ellipsis" size={13} color={isMenuOpen()?t().ink:t().muted}/>
                  </ActionButton>
                </View>
              </View>
            </If>
          </View>
        </>}>
          <Input accessibilityLabel={tr("重命名会话","Rename session")} cleanable={false} autoFocus
            value={renameDraft()} onChange={e=>renameDraft.set(e.value)}
            onSubmit={()=>commitRename(s().session)}
            style={{...text(12.5,400,t().ink),flex:1,height:sz(22),paddingHorizontal:sz(6),backgroundColor:t().paper,borderRadius:sz(5)}}/>
          <ActionButton variant="ghost" size="xs" iconOnly accessibilityLabel={tr("保存名称","Save Name")} onPress={()=>commitRename(s().session)}
            style={[actionLayout.square,{width:sz(20),height:sz(20)}]}>
            <Icon name="check" size={12} color={t().primary}/>
          </ActionButton>
          <ActionButton variant="ghost" size="xs" iconOnly accessibilityLabel={tr("取消重命名","Cancel Rename")} onPress={()=>renamingSid.set(0)}
            style={[actionLayout.square,{width:sz(20),height:sz(20)}]}>
            <Icon name="x" size={12} color={t().muted}/>
          </ActionButton>
        </If>
      </View>;

      return <ContextMenu trigger={rowTrigger} onOpenChange={({open})=>{if(open)hidePreviewImmediate()}}>
        <DropdownMenuItem onSelect={()=>startRename(s())}><Text>{tr("重命名…","Rename…")}</Text></DropdownMenuItem>
        <DropdownMenuItem onSelect={()=>c.pin(source())}><Text>{tr("引用到当前会话","Reference in Current Chat")}</Text></DropdownMenuItem>
        <DropdownMenuSeparator/>
        <DropdownMenuItem disabled={archiveDisabled()} onSelect={()=>toggleArchive(s())}>
          <Text>{s().archived?tr("取消归档","Unarchive"):tr("归档会话","Archive Chat")}</Text>
        </DropdownMenuItem>
      </ContextMenu>;
    }}</Each>
    </View>;
  }

  return <View macos={{backdrop:{material:"sidebar",blending:"behindWindow"}}}
    style={{width:c.sidebarWidth(),backgroundColor:t().side,borderRightWidth:1,borderColor:t().line,paddingHorizontal:sz(8),position:"relative",opacity:snapCollapse()?0.48:1,...motion(130,"opacity")}}>
    {/* 1. Top 42px Window Bar — Quiet Utility Cluster (Zero Bottom Dock!) */}
    <View desktop={{windowDrag:true}} style={{...row,height:barHeight,justifyContent:"flex-end",gap:sz(2),paddingRight:2}}>
      <ActionButton variant="ghost" size="xs" iconOnly testID="device" ref={device.ref} onPress={()=>{hidePreviewImmediate();device.toggle()}} expanded={device.open()}
        accessibilityLabel={localTip()} tooltip={<Hint label={localTip()}/>}
        style={[actionLayout.square,{width:sz(26),height:sz(26),borderRadius:sz(7),...motion(85,"backgroundColor")}]}
        hoverStyle={{backgroundColor:sideHover()}}>
        <View style={{position:"relative",width:sz(16),height:sz(16),alignItems:"center",justifyContent:"center"}}>
          <Icon name="laptop" size={14.5} color={device.open()?t().ink:t().muted}/>
          <View style={{position:"absolute",bottom:-1,right:-1,width:6,height:6,borderRadius:radii.round,
            backgroundColor:c.data().worker?t().success:t().muted,borderColor:t().side,borderWidth:1.2}}/>
        </View>
      </ActionButton>
      <If when={device.open()}>
        <NavigationMenu trigger={device} width={256} placement="bottom" align="start"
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
      {sideIconBtn({id:"theme-toggle",icon:dark()?"sun":"moon",label:dark()?tr("切换到浅色外观","Switch to Light Mode"):tr("切换到深色外观","Switch to Dark Mode"),action:nav.toggleTheme})}
      {sideIconBtn({id:"settings",icon:"settings",color:c.page()==="personal"?t().primary:t().muted,label:tr("设置与偏好","Settings")+shortcutTipSuffix("settings"),action:()=>{hidePreviewImmediate();c.openSettings()}})}
      {sideIconBtn({id:"hide-sidebar",icon:"panel_left",label:tr("收起侧栏","Hide Sidebar")+shortcutTipSuffix("sidebar"),action:()=>{hidePreviewImmediate();nav.toggle()}})}
    </View>

    <If when={c.page()==="personal"} else={
    <View style={{flex:1,minHeight:0}}>
      {/* 2. Top-Level 4 Primary Nav Entries + Hairline Divider */}
      <View style={{marginTop:2,gap:1.5,paddingBottom:sz(8)}}>
        <NavItem label={tr("新会话","New Chat")} icon="square_pen" active={c.page()==="chat"&&!c.sid()} keyHint={shortcutKbd("new_chat",true)||undefined} action={()=>nav.newChat()}/>
        <NavItem id="search" label={tr("搜索","Search")} icon="search" active={false} keyHint={shortcutKbd("search_chats",true)||undefined} action={nav.search}/>
        <NavItem id="nav-inbox" label={tr("收件箱","Inbox")} icon="inbox" active={c.page()==="inbox"} count={c.badge()} dot={!c.badge()&&c.unreadActivity()>0} keyHint={c.badge()?undefined:shortcutKbd("inbox",true)||undefined} action={()=>c.go("inbox")}/>
        <NavItem id="rules-memory" label={tr("规则与记忆","Rules & Memory")} icon="book_open" active={c.page()==="memory"} count={pendingMem()||undefined} keyHint={pendingMem()?undefined:shortcutKbd("memory",true)||undefined} action={()=>c.go("memory")}/>
      </View>
      <View style={{height:1,marginHorizontal:sz(8),marginBottom:sz(6),backgroundColor:sideDivider()}}/>

      {/* 3. Airy-Blocks Project Tree & Session Rail (Full Bleed to Bottom!) */}
      <Scroll style={{flex:1}} contentStyle={{paddingTop:sz(2),paddingBottom:sz(24)}} onScroll={hidePreviewImmediate} onMouseLeave={scheduleHidePreview}>
        <View style={{...group(),marginTop:sz(2)}}>
          <Text style={{...text(11,400,t().muted),opacity:0.65,letterSpacing:0.2}}>{tr("项目","Projects")}</Text>
          {sideIconBtn({icon:"plus",size:13.5,box:22,radius:6,label:tr("选择项目","Select Project")+shortcutTipSuffix("open_project"),action:nav.project})}
        </View>

        <Each of={c.projects()}>{folder=>{
          const toggleFolder=()=>closed.update(a=>a.includes(folder())?a.filter(v=>v!==folder()):[...a,folder()]);
          const toggleExpanded=()=>expandedProjects.update(a=>a.includes(folder())?a.filter(v=>v!==folder()):[...a,folder()]);
          const projectSessions=computed(()=>c.sessions().filter(s=>s.cwd===folder()||c.desk().links.some(l=>l.session===s.session&&l.path===folder())));
          const sliced=computed(()=>sliceProjectSessions(projectSessions(),expandedProjects().includes(folder()),DEFAULT_PROJECT_VISIBLE_SESSIONS));
          const isFolderMenuOpen=()=>folderMore.open()&&folderMenuPath()===folder();
          const folderHot=()=>hoveredFolder()===folder()||isFolderMenuOpen();
          return <View style={{marginBottom:sz(18)}}>
            <View
              onMouseEnter={()=>{clearTimeout(hoverFolderClearTimer);hoveredFolder.set(folder())}}
              onMouseLeave={()=>{clearTimeout(hoverFolderClearTimer);hoverFolderClearTimer=setTimeout(()=>{if(hoveredFolder()===folder())hoveredFolder.set("")},25)}}
              style={{...row,minHeight:sz(26),marginBottom:sz(4),paddingLeft:sz(8),paddingRight:sz(4),gap:sz(4),borderRadius:sz(9),backgroundColor:folderHot()?sideHover():undefined,...motion(85,"backgroundColor")}}
              hoverStyle={{backgroundColor:sideHover()}}>
              <ActionButton variant="ghost" size="sm" testID={"home-"+folderName(folder())} tooltip={folder()} onPress={toggleFolder}
                style={[actionLayout.row,{...row,gap:sz(7),flex:1,minHeight:sz(26)}]}
                hoverStyle={{backgroundColor:"transparent"}}>
                <View style={{...center,width:sz(14),flexShrink:0,opacity:folderHot()?1:0.72}}>
                  <Icon name={collapsed(folder())?"folder":"folder_open"} size={14} color={folderHot()?t().ink:t().muted}/>
                </View>
                <View style={{flex:1,minWidth:0}}>
                  <Text style={{...text(12,400,folderHot()?t().ink:t().muted),numberOfLines:1}}>{projectLabel(folder())}</Text>
                </View>
              </ActionButton>
              <If when={folderHot()} else={
                <If when={projectSessions().length>0}>
                  <Text style={{...text(11,400,t().muted),opacity:0.62,paddingRight:sz(4),...tabular}}>{projectSessions().length}</Text>
                </If>
              }>
                <View style={{...row,gap:1}}>
                  <View ref={v=>{if(v)folderMoreRefs.set(folder(),v)}}>
                    <ActionButton variant="ghost" size="xs" iconOnly
                      testID={"folder-more-"+folderName(folder())}
                      accessibilityLabel={tr("项目操作","Project Actions")}
                      expanded={isFolderMenuOpen()}
                      onPress={()=>isFolderMenuOpen()?closeFolderMenu():openFolderMenuFor(folder())}
                      style={[actionLayout.square,{width:sz(22),height:sz(22),borderRadius:sz(6),backgroundColor:isFolderMenuOpen()?sideHoverIcon():undefined}]}
                      hoverStyle={{backgroundColor:sideHoverIcon()}}>
                      <Icon name="ellipsis" size={13} color={isFolderMenuOpen()?t().ink:t().muted}/>
                    </ActionButton>
                  </View>
                  <ActionButton variant="ghost" size="xs" iconOnly
                    accessibilityLabel={tr("在此项目新建会话","New Chat in Project")}
                    tooltip={<Hint label={tr("在此项目新建会话","New Chat in Project")}/>}
                    onPress={()=>nav.newChat(folder())}
                    style={[actionLayout.square,{width:sz(22),height:sz(22),borderRadius:sz(6)}]}
                    hoverStyle={{backgroundColor:sideHoverIcon()}}>
                    <Icon name="plus" size={13} color={t().muted}/>
                  </ActionButton>
                </View>
              </If>
            </View>
            <If when={!collapsed(folder())}>
              <History link={folder()} items={sliced().visible} inset/>
              <If when={sliced().hiddenCount>0||sliced().canCollapse}>
                <ActionButton variant="ghost" size="xs" onPress={toggleExpanded}
                  accessibilityLabel={sliced().hiddenCount>0?tr(`展开其余 ${sliced().hiddenCount} 条`,`Show ${sliced().hiddenCount} more`):tr("收起","Show less")}
                  style={[actionLayout.row,{height:sz(26),marginLeft:sz(14),marginTop:2,paddingLeft:sz(11),paddingRight:sz(8),borderRadius:sz(7)}]}
                  hoverStyle={{backgroundColor:sideHover()}}>
                  <View>
                    <Text style={{...text(12,400,t().muted),opacity:0.72}}>
                      {sliced().hiddenCount>0?tr(`展开其余 ${sliced().hiddenCount} 条`,`Show ${sliced().hiddenCount} more`):tr("收起","Show less")}
                    </Text>
                  </View>
                </ActionButton>
              </If>
            </If>
          </View>;
        }}</Each>

        <If when={!c.projects().length}>
          <View style={{marginHorizontal:sz(4),marginTop:sz(4),marginBottom:sz(10),padding:sz(12),borderRadius:sz(radii.button),borderWidth:1,borderStyle:"dashed",borderColor:t().border,gap:sz(8)}}>
            <Text style={{...text(12,400,t().muted),lineHeight:sz(18)}}>{tr("打开本地项目文件夹以按仓库组织会话与分支。","Open a local folder to organize chats and branches by repository.")}</Text>
            <ActionButton variant="outline" size="xs" onPress={nav.project} accessibilityLabel={tr("打开文件夹","Open Folder")}
              style={[actionLayout.row,{...row,gap:sz(6),height:sz(26),paddingHorizontal:sz(9),borderRadius:sz(7),alignSelf:"flex-start"}]}>
              <Icon name="folder" size={13} color={t().copy}/>
              <View><Text style={text(12,500,t().ink)}>{tr("打开文件夹","Open Folder")}</Text></View>
            </ActionButton>
          </View>
        </If>

        <If when={recent().length>0||allArchived().length>0||c.archives()}>
          <View style={group()}>
            <Text style={{...text(11,400,t().muted),opacity:0.65,letterSpacing:0.2}}>{recent().length===0&&allArchived().length>0?tr("已归档","Archived"):tr("最近会话","Recent")}</Text>
            <View ref={archiveTrigger.ref}>
              <ActionButton variant="ghost" size="xs" iconOnly testID="archive-popover-trigger"
                expanded={archiveTrigger.open()}
                accessibilityLabel={allArchived().length>0?tr(`已归档会话 (${allArchived().length})`,`Archived Sessions (${allArchived().length})`):tr("查看已归档会话","View Archived Sessions")}
                tooltip={<Hint label={allArchived().length>0?tr(`已归档会话 · ${allArchived().length} 条`,`Archived · ${allArchived().length}`):tr("查看已归档会话","Archived Sessions")}/>}
                onPress={toggleArchivePopover}
                style={[actionLayout.square,{width:sz(22),height:sz(22),borderRadius:sz(6),backgroundColor:archiveTrigger.open()?sideHoverIcon():undefined,...motion(85,"backgroundColor")}]}
                hoverStyle={{backgroundColor:sideHover()}}>
                <View style={{position:"relative",width:sz(14),height:sz(14),...center}}>
                  <Icon name="archive" size={13.5} color={archiveTrigger.open()?t().ink:t().muted}/>
                  <If when={allArchived().length>0}>
                    <View style={{position:"absolute",top:-1,right:-1,width:4.5,height:4.5,borderRadius:radii.round,backgroundColor:t().primary}}/>
                  </If>
                </View>
              </ActionButton>
            </View>
          </View>
          <If when={recent().length>0}>
            <History items={recent()}/>
          </If>
        </If>
      </Scroll>
    </View>}>
      {/* Single-Sidebar Settings Mode (Decision 1A — Zero 425px Double Sidebar!) */}
      <View style={{flex:1,minHeight:0,gap:sz(10),paddingTop:sz(2)}}>
        <ActionButton variant="ghost" size="sm" testID="settings-back" accessibilityLabel={tr("返回工作区","Back to Workspace")}
          onPress={()=>c.go("chat")}
          style={[actionLayout.row,{...row,width:"100%",height:sz(30),paddingHorizontal:sz(8),gap:sz(8),borderRadius:sz(9)}]}
          hoverStyle={{backgroundColor:sideHover()}}>
          <Icon name="chevron_left" size={14} color={t().copy}/>
          <View style={{flex:1,minWidth:0}}><Text style={text(13,500)}>{tr("返回工作区","Back to Workspace")}</Text></View>
        </ActionButton>
        <View style={{...row,gap:sz(6),height:sz(30),paddingLeft:sz(9),paddingRight:sz(4),borderRadius:sz(radii.button),borderWidth:1,
          backgroundColor:t().fill,borderColor:settingsFocus()?t().primary:"transparent"}}>
          <Icon name="search" size={13.5}/>
          <Input cleanable={false} variant="unstyled" testID="settings-search" ref={v=>settingsSearchRef=v}
            accessibilityLabel={tr("搜索设置","Search settings")} value={settingsQuery()} placeholder={tr("搜索设置","Search settings")} autoCorrect={false}
            onChange={e=>settingsQuery.set(e.value)} onCompositionChange={e=>settingsComposing.set(e.composing)}
            onFocus={()=>settingsFocus.set(true)} onBlur={()=>settingsFocus.set(false)}
            onSubmit={()=>{if(!settingsComposing()&&settingsMatches()[0])pickSettings(settingsMatches()[0].name)}}
            style={searchText(26)}/>
          <If when={settingsQuery()}>{sideIconBtn({id:"settings-clear",icon:"x",size:11.5,box:22,radius:6,label:tr("清除搜索","Clear search"),action:()=>{settingsQuery.set("");settingsSearchRef?.focus()}})}</If>
        </View>
        <Scroll keyboardShouldPersistTaps="handled" style={{flex:1}} contentStyle={{gap:2,paddingBottom:sz(20)}}>
          <If when={!settingsMatches().length}><Text style={{...muted(12.5),padding:sz(8)}}>{tr("没有匹配的设置","No matching settings")}</Text></If>
          <Each of={settingsMatches()} key={x=>x.id}>{s=>{
            const isActive=()=>(c.settingsSection()||"通用")===s().name;
            return <ActionButton variant="ghost" size="sm" testID={s().id} accessibilityLabel={tr(s().name,s().en)}
              onPress={()=>pickSettings(s().name)} selected={isActive()}
              style={[actionLayout.row,{...row,width:"100%",height:sz(32),gap:sz(9),paddingHorizontal:sz(8),borderRadius:sz(9),
                marginTop:!settingsQuery()&&s().name==="快捷键"?sz(10):0,
                backgroundColor:isActive()?sideSelected():"transparent"}]}
              hoverStyle={{backgroundColor:isActive()?sideSelected():sideHover()}}>
              <Icon name={s().icon} size={14} color={isActive()?t().primary:t().muted}/>
              <View style={{flex:1,minWidth:0}}>
                <Text style={{...text(13,isActive()?500:400,isActive()?t().ink:t().copy),numberOfLines:1}}>{tr(s().name,s().en)}</Text>
              </View>
            </ActionButton>;
          }}</Each>
        </Scroll>
      </View>
    </If>

    {/* Single Natively Anchored 3-Layer Session Hover Preview (Exact v7 Spec, Zero Remount!) */}
    <If when={previewMounted()}>
      <Overlay testID="sidebar-session-preview" anchor={previewAnchor()} placement="right" align="start" offset={sz(18)} margin={12}
        focusable={false} closing={!previewEntered()}
        style={{
          width:sz(288),
          paddingTop:sz(13),
          paddingHorizontal:sz(15),
          paddingBottom:sz(11),
          borderRadius:sz(12),
          borderWidth:1,
          borderColor:cardBorder(),
          backgroundColor:t().raised,
          boxShadow:t().popoverShadow,
          gap:sz(9),
          pointerEvents:"none",
          opacity:previewEntered()||quiet()?1:0,
          transform:[
            {translateY:-6},
            {translateX:previewEntered()||quiet()?0:-4},
            {scale:previewEntered()||quiet()?1:0.985},
          ],
          transitionProperty:"opacity, transform",
          transitionDuration:quiet()?0:(previewEntered()?125:95),
          transitionTimingFunction:design.motion.ease,
        }}>
        <View style={{gap:sz(9)}}>
          <View style={{...row,alignItems:"flex-start",justifyContent:"space-between",gap:sz(12)}}>
            <Text style={{...text(13,600,t().ink),lineHeight:sz(19),numberOfLines:2,flex:1}}>{previewData()?.item.title||""}</Text>
            <If when={!!previewData()?.meta.isLive} else={
              <If when={previewData()?.meta.hoverTime}>
                <Text style={{...text(11.5,400,t().muted),opacity:0.72,...tabular,flexShrink:0}}>{previewData()?.meta.hoverTime}</Text>
              </If>
            }>
              <Text style={{...text(11.5,500,(()=>{
                if(!c.data().worker)return t().muted;
                const st=previewData()?.meta.status;
                return st==="running"?t().primary:st==="waiting"?t().warning:st==="queued"?t().queue:t().muted;
              })()),...tabular,flexShrink:0}}>{previewData()?.meta.statusLabel}</Text>
            </If>
          </View>
          <If when={previewData()?.meta.excerpt}>
            <Text style={{...text(12,400,previewData()?.meta.isUrgent?t().copy:t().muted),lineHeight:sz(19.5),numberOfLines:2}}>
              {previewData()?.meta.excerpt}
            </Text>
          </If>
          <If when={(()=>{
            const d=previewData();
            if(!d)return false;
            return d.meta.shape!=="chat"||!!d.meta.branch||!d.item.cwd||d.meta.agents.length>0||(d.meta.hasDiff&&d.meta.isLive);
          })()}>
            <View style={{...row,justifyContent:"space-between",gap:sz(10),paddingTop:sz(9),borderTopWidth:1,borderColor:sideDivider()}}>
              <View style={{...row,gap:sz(8),flex:1,minWidth:0,overflow:"hidden"}}>
                <If when={previewData()?.meta.shape!=="chat"&&!!previewData()?.meta.shapeIcon}>
                  <View style={{...row,gap:sz(4.5),flexShrink:0}}>
                    <Icon name={previewData()?.meta.shapeIcon||"git_branch"} size={12.5} color={(()=>{
                      const sh=previewData()?.meta.shape;
                      return sh==="parallel"?t().primary:sh==="discuss"?t().mcp:sh==="workflow"?t().success:t().muted;
                    })()}/>
                    <Text style={text(11.5,500,(()=>{
                      const sh=previewData()?.meta.shape;
                      return sh==="parallel"?t().primary:sh==="discuss"?t().mcp:sh==="workflow"?t().success:t().muted;
                    })())}>{previewData()?.meta.shapeLabel}</Text>
                  </View>
                </If>
                <If when={previewData()?.meta.branch} else={
                  <If when={!previewData()?.item.cwd}>
                    <View style={{...row,gap:sz(5),flexShrink:0}}>
                      <Icon name="laptop" size={12} color={t().muted}/>
                      <Text style={muted(11.5,400)}>{tr("本机","Local")}</Text>
                    </View>
                  </If>
                }>
                  <View style={{...row,gap:sz(4),height:sz(21),paddingHorizontal:sz(7),borderRadius:sz(6),backgroundColor:t().fill,borderWidth:1,borderColor:branchBorder(),maxWidth:sz(160),minWidth:0}}>
                    <If when={previewData()?.meta.shape!=="parallel"}>
                      <Icon name="git_branch" size={11} color={t().muted}/>
                    </If>
                    <Text style={{...mono(11,400,t().copy),numberOfLines:1,flexShrink:1}}>{previewData()?.meta.branch}</Text>
                  </View>
                </If>
              </View>
              <View style={{...row,gap:sz(6),flexShrink:0}}>
                <If when={(previewData()?.meta.agents.length??0)>1} else={
                  <If when={!!previewData()?.meta.hasDiff&&!!previewData()?.meta.isLive} else={
                    <If when={(previewData()?.meta.agents.length??0)===1}>
                      <AgentMark id={previewData()?.meta.agents[0]||"claude"} size={14}/>
                    </If>
                  }>
                    <View testID={"session-diff-"+(previewData()?.item.session??0)} style={{...row,gap:sz(4)}}>
                      <If when={(previewData()?.meta.addCount??0)>0}><Text style={mono(11,500,t().success)}>+{previewData()?.meta.addCount}</Text></If>
                      <If when={(previewData()?.meta.delCount??0)>0}><Text style={mono(11,500,t().danger)}>−{previewData()?.meta.delCount}</Text></If>
                    </View>
                  </If>
                }>
                  <View style={{...row,gap:sz(5)}}>
                    <Each of={previewData()?.meta.agents??[]} key={a=>a}>{a=><AgentMark id={a()} size={14}/>}</Each>
                  </View>
                </If>
              </View>
            </View>
          </If>
        </View>
      </Overlay>
    </If>

    {/* Studio Floating Menu for Session Row '⋯' */}
    <If when={rowMore.open()&&!!rowMenuSession()}>
      <NavigationMenu trigger={rowMore} width={216} placement="bottom" align="end"
        title={singleLine(rowMenuSession()?.title)}
        items={rowMenuItems()}/>
    </If>

    {/* Studio Floating Menu for Project Folder '⋯' */}
    <If when={folderMore.open()&&!!folderMenuPath()}>
      <NavigationMenu trigger={folderMore} width={216} placement="bottom" align="end"
        title={folderName(folderMenuPath())}
        items={folderMenuItems()}/>
    </If>

    {/* Studio Floating Popover for Archived Sessions ('已归档') */}
    <If when={archiveTrigger.open()}>
      <SheetShield close={closeArchivePopover}/>
      <Overlay anchor={archiveTrigger.anchor()} testID="archive-popover" placement="right" align="end" offset={14} margin={12}
        onCancel={closeArchivePopover}
        style={{
          width:Math.min(sz(316),windowSize().width-28),
          borderRadius:sz(12),
          borderWidth:1,
          borderColor:cardBorder(),
          backgroundColor:t().raised,
          boxShadow:t().popoverShadow,
          overflow:"hidden",
          opacity:archiveShown()||quiet()?1:0,
          transform:[{translateX:archiveShown()||quiet()?0:-5},{scale:archiveShown()||quiet()?1:0.985}],
          ...motion(155,"opacity, transform"),
        }}>
        <View>
          <View style={{...row,justifyContent:"space-between",paddingHorizontal:sz(12),paddingVertical:sz(10),borderBottomWidth:1,borderColor:sideDivider(),gap:sz(8)}}>
            <View style={{...row,gap:sz(7)}}>
              <Icon name="archive" size={14} color={t().muted}/>
              <Text style={text(13,600,t().ink)}>{tr("已归档会话","Archived Sessions")}</Text>
              <If when={allArchived().length>0}>
                <View style={{paddingHorizontal:sz(6),height:sz(18),borderRadius:radii.round,backgroundColor:t().fill,alignItems:"center",justifyContent:"center"}}>
                  <Text style={{...text(11,500,t().muted),...tabular}}>{allArchived().length}</Text>
                </View>
              </If>
            </View>
            {sideIconBtn({id:"archive-popover-close",icon:"x",size:13,box:22,radius:6,label:tr("关闭","Close"),action:closeArchivePopover})}
          </View>

          <If when={allArchived().length>3}>
            <View style={{paddingHorizontal:sz(10),paddingTop:sz(8),paddingBottom:sz(4)}}>
              <View style={{...row,gap:sz(6),height:sz(28),paddingHorizontal:sz(8),borderRadius:sz(7),backgroundColor:t().fill,borderWidth:1,borderColor:branchBorder()}}>
                <Icon name="search" size={12.5} color={t().muted}/>
                <Input cleanable={false} variant="unstyled" testID="archive-search"
                  accessibilityLabel={tr("筛选已归档会话","Filter archived sessions")}
                  value={archiveQuery()} placeholder={tr("按标题或项目筛选…","Filter by title or project…")}
                  onChange={e=>archiveQuery.set(e.value)}
                  style={searchText(24)}/>
                <If when={archiveQuery()}>
                  {sideIconBtn({icon:"x",size:11,box:20,radius:5,label:tr("清除筛选","Clear filter"),action:()=>archiveQuery.set("")})}
                </If>
              </View>
            </View>
          </If>

          <If when={filteredArchived().length>0} else={
            <View style={{paddingHorizontal:sz(18),paddingVertical:sz(24),alignItems:"center",gap:sz(8)}}>
              <View style={{...center,width:sz(34),height:sz(34),borderRadius:radii.round,backgroundColor:t().fill}}>
                <Icon name="archive" size={16} color={t().muted}/>
              </View>
              <Text style={text(12.5,500,t().ink)}>
                {allArchived().length>0?tr("没有匹配的已归档会话","No matching archived sessions"):tr("暂无已归档会话","No archived sessions")}
              </Text>
              <Text style={{...text(11.5,400,t().muted),textAlign:"center",lineHeight:sz(17)}}>
                {allArchived().length>0?tr("换个关键词试试","Try a different search keyword"):tr("悬停任意会话行点击归档图标，即可收纳到这里。","Hover any chat row and click Archive to store it here.")}
              </Text>
            </View>
          }>
            <Scroll style={{maxHeight:sz(320)}} contentStyle={{padding:sz(6),gap:2}}>
              <Each of={filteredArchived()} key={s=>s.session}>{s=>{
                const relTime=()=>formatShortRelativeTime(s().updated_at);
                return <View style={{...row,gap:sz(6),paddingLeft:sz(8),paddingRight:sz(6),paddingVertical:sz(6),borderRadius:sz(radii.button)}}
                  hoverStyle={{backgroundColor:t().hover}}>
                  <ActionButton variant="ghost" size="sm" testID={"archived-item-"+s().session}
                    accessibilityLabel={s().title}
                    onPress={()=>{closeArchivePopover();c.switchTo(s().session)}}
                    style={[actionLayout.stack,{flex:1,minWidth:0,gap:sz(2)}]}
                    hoverStyle={{backgroundColor:"transparent"}}>
                    <View style={{minWidth:0}}>
                      <Text style={{...text(12.5,500,t().ink),numberOfLines:1}}>{s().title}</Text>
                    </View>
                    <View style={{...row,gap:sz(6)}}>
                      <View style={{...row,gap:sz(3.5),flexShrink:1,minWidth:0}}>
                        <Icon name={s().cwd?"folder":"laptop"} size={11} color={t().muted}/>
                        <Text style={{...muted(11,400),numberOfLines:1,flexShrink:1}}>
                          {s().cwd?folderName(s().cwd!):tr("本机","Local")}
                        </Text>
                      </View>
                      <If when={relTime()}>
                        <Text style={{...muted(11,400),opacity:0.7,...tabular}}>· {relTime()}</Text>
                      </If>
                    </View>
                  </ActionButton>
                  <ActionButton variant="ghost" size="xs" testID={"archived-restore-"+s().session}
                    accessibilityLabel={tr("恢复会话","Restore Session")}
                    onPress={()=>toggleArchive(s(),false)}
                    style={[actionLayout.row,{...row,gap:sz(4),height:sz(24),paddingHorizontal:sz(7),borderRadius:sz(6),flexShrink:0}]}
                    hoverStyle={{backgroundColor:sideHoverIcon()}}>
                    <Icon name="rotate_ccw" size={11.5} color={t().primary}/>
                    <View><Text style={text(11.5,500,t().primary)}>{tr("恢复","Restore")}</Text></View>
                  </ActionButton>
                </View>;
              }}</Each>
            </Scroll>
          </If>
        </View>
      </Overlay>
    </If>

    {/* Quick Archive Undo Toast (Dark-Ink Studio Toast) */}
    <If when={archiveToast()}>{info=>
      <Overlay testID="sidebar-archive-toast" focusable={false}
        style={{position:"absolute",bottom:sz(18),left:0,right:0,alignItems:"center",pointerEvents:"box-none"}}>
        <StudioToast
          id="archive-undo-toast"
          tone="info"
          title={info().archived?tr(`已归档「${info().title}」`,`Archived "${info().title}"`):tr(`已恢复「${info().title}」`,`Restored "${info().title}"`)}
          actions={[{
            id:"archive-toast-undo",
            label:tr("撤销","Undo"),
            onPress:()=>{
              const cur=info();
              dismissArchiveToast();
              void c.act("archive",{session:cur.session,archive:!cur.archived});
            },
          }]}
          onDismiss={dismissArchiveToast}
        />
      </Overlay>
    }</If>

    {/* Right-Edge Drag-to-Resize Handle (188–340px, <124px snap-collapse, double-click resets to 240px) */}
    <View {...resizePan.panHandlers} testID="sidebar-resize-handle"
      onMouseEnter={()=>resizeHover.set(true)}
      onMouseLeave={()=>resizeHover.set(false)}
      style={{position:"absolute",top:0,bottom:0,right:-4,width:8,cursor:"col-resize",zIndex:20,alignItems:"center"}}>
      <View style={{width:2,flex:1,backgroundColor:dragging()?t().primary:resizeHover()?t().primary+"5c":"transparent"}}/>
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
  const more=menuTrigger();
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
      <Text style={text(13.5,600)}>{c.page()==="memory"?tr("规则与记忆","Rules & Memory"):c.page()==="personal"?tr("设置","Settings"):c.page()==="inbox"?tr("收件箱","Inbox"):c.page()==="desk"?tr("工作空间","Workspaces"):tr("会话","Chat")}</Text>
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
        <If when={naming()} else={<Text style={{...text(13.5,550),numberOfLines:1,flexShrink:1}}>{c.selected()?.title||"会话"}</Text>}>
          <Input accessibilityLabel="会话名称" cleanable={false} autoFocus value={title()} onChange={e=>title.set(e.value)} onSubmit={rename} style={{...text(13.5),width:sz(150),height:sz(28),backgroundColor:t().fill}}/>
          <IconButton icon="check" label="确认名称" action={rename}/><IconButton icon="x" label="取消重命名" action={()=>naming.set(false)}/>
        </If>
        <If when={!naming()}><ParallelHeaderTrigger c={c}/></If>
        <If when={!naming()&&c.stream().length>=6}><Outline c={c}/></If>
      </View>
    </If>
    <View style={{flex:1}}/>
    <If when={c.page()!=="chat"&&c.page()!=="personal"&&c.page()!=="memory"&&c.page()!=="inbox"&&c.pages().length&&c.pages().at(-1)!=="chat"}>
      <ActionButton variant="ghost" size="sm" accessibilityLabel={tr("返回会话","Back to Chat")} onPress={()=>c.go("chat")}
      style={[actionLayout.stack, {padding:6}]}><Text style={muted(12,500)}>{tr("返回会话","Back to Chat")}</Text></ActionButton>
    </If>
    <If when={!c.visibleSide()&&c.badge()}><IconButton id="top-inbox" icon="inbox" label={tr("收件箱","Inbox")} color={t().primary} action={()=>c.go("inbox")}/></If>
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
            height:sz(28),
            paddingHorizontal:sz(10),
            gap:sz(6),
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
          style={[actionLayout.row, {...row,gap:sz(5),height:sz(28),paddingHorizontal:sz(8),borderRadius:sz(radii.field)}]}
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

