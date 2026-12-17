import { radii, actionLayout } from "./design";
import { Button as ActionButton, Badge, Kbd, ContextMenu, DropdownMenuItem, Input } from "nsh-longbridge";

import {Segments} from "./controls";
import { linkedSignal, Text, View, Scroll, signal, computed, setColorScheme, platform } from "nsh";
import {Outline} from "./outline";
import {barHeight,controlsInset} from "./windowBar";
import {menuTrigger, NavigationMenu, type MenuRow} from "./navigationMenu";
import {dragReference} from "./references";

import { Menu, type MenuItem } from "nsh/desktop";
import { type Client, type Session, nameOf, folderName, states } from "./client";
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
        {label:"模型与推理强度",shortcut:"alt+m",onSelect:()=>c.openModels()},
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
  return {newChat,search,toggle,toggleTheme,project};
}
type Props={c:Client;nav:ReturnType<typeof navigation>};

export function Sidebar(p:Props) {
  const {c,nav}=p;
  const spaces=menuTrigger(),device=menuTrigger();
  const closed=signal<string[]>([]);
  const collapsed=(path:string)=>closed().includes(path)===c.data().sessions.some(s=>s.cwd===path);
  const recent=computed(()=>c.sessions().filter(s=>!s.cwd));
  const status=()=>c.data().draining?"停止中":c.data().worker?"运行中":"待机";
  const group={...row,height:30,marginTop:22,paddingLeft:12,paddingRight:4,justifyContent:"space-between"} as const;
  const selected=(active:boolean)=>({
    backgroundColor:active?t().selected:undefined,
  });
  function NavItem(q:{id?:string;label:string;icon:IconName;action:()=>void;active:boolean;count?:number;keyHint?:string}) {
    return <ActionButton variant="ghost" size="sm" testID={q.id} onPress={()=>q.action()} accessibilityLabel={q.label} selected={q.active}
      style={[actionLayout.row, {...row,...selected(q.active),height:37,paddingHorizontal:11,gap:11}]}>
      <Icon name={q.icon} size={17} color={q.active?t().primary:t().copy}/>
      <Text style={{...text(14,q.active?600:500),flex:1}}>{q.label}</Text>
      <If when={q.icon==="activity"&&c.data().automation.notes.some(n=>!n.seen)}><View accessibilityLabel="有未读通知" style={{width:6,height:6,borderRadius:radii.round,backgroundColor:t().primary}}/></If>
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
      const source=()=>({kind:"session" as const,session:s().session});
      const drag=dragReference(c,source);
      return <ContextMenu trigger={<View {...drag} testID={q.link&&q.link!==s().cwd?"linked-"+q.link+"-"+s().session:"session-"+s().session} role="button" onPress={()=>c.switchTo(s().session)} tooltip={s().title}
        accessibilityLabel={s().title} focusVisibleStyle={ring(true)} accessibilityState={{selected:active()}} style={{...row,...selected(active()),borderRadius:radii.field,paddingLeft:q.inset?38:11,
          paddingRight:10,height:34,gap:6}} hoverStyle={{backgroundColor:active()?t().selected:t().hover}}>
        <Text style={{...text(13,active()?550:400,t().copy),numberOfLines:1,flex:1}}>{s().title}</Text>
        <If when={c.desk().branches.some(b=>b.session===s().session)}><Icon name="git_branch" size={13}/></If>
        <If when={job()}>{a=><View tooltip={states[a().state]}><Icon name={a().state==="waiting"?"inbox":a().state==="blocked"||a().state==="queued"?"clock_3":"activity"}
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
      <NavItem label="新会话" icon="square_pen" active={c.page()==="chat"&&!c.sid()} keyHint="⌘ N" action={()=>nav.newChat()}/>
      <NavItem id="search" label="搜索" icon="search" active={false} keyHint="⇧⌘ F" action={nav.search}/>
      <NavItem label="收件箱" icon="inbox" active={c.page()==="inbox"} count={c.badge()} action={()=>c.go("inbox")}/>
      <NavItem label="活动" icon="activity" active={c.page()==="running"||c.page()==="notifications"} action={()=>c.go(c.activity())}/>
    </View>
    <Scroll style={{flex:1}} contentStyle={{paddingBottom:18}}>
      <View style={group}><Text style={muted(12,550)}>项目</Text>
        <IconButton icon="plus" label="选择项目  ⌘O" action={nav.project} size={15}/>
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
          <Icon name="folder"/><Text style={muted(13)}>打开文件夹</Text>
        </ActionButton>
      </If>
      <View style={group}><Text style={muted(12,550)}>{c.archives()?"已归档":"最近会话"}</Text>
        <IconButton label={c.archives()?"返回最近会话":"显示已归档会话"} icon={c.archives()?"chevron_left":"archive"} size={14} action={()=>c.archives.update(v=>!v)}/>
      </View>
      <History items={recent()}/>
      <If when={!recent().length}>
        <Text style={{...muted(12),marginLeft:12,marginTop:7}}>暂无会话</Text>
      </If>
    </Scroll>
    <ActionButton variant="ghost" size="sm" testID="automation" accessibilityLabel="自动化" onPress={()=>c.go("automation")}
      style={[actionLayout.row, {...row,gap:11,paddingHorizontal:11,height:35,backgroundColor:c.page()==="automation"?t().selected:"transparent"}]}>
      <Icon name="clock_3"/><Text style={muted(13,500)}>自动化</Text>
    </ActionButton>
    <View style={{height:1,marginVertical:6,backgroundColor:t().line}}/>
    <View style={{...row,marginBottom:12,height:36,gap:6}}>
      <ActionButton variant="ghost" size="sm" testID="device" ref={device.ref} onPress={device.toggle} expanded={device.open()}
      style={[actionLayout.row, {...row,flex:1,gap:9,paddingHorizontal:11,height:34}]}>
        <View><Icon name="laptop" size={17} color={t().ink}/><View style={{position:"absolute",bottom:-1,right:-2,width:8,height:8,borderRadius:radii.round,
          backgroundColor:c.data().worker?t().success:t().muted,borderColor:t().paper,borderWidth:1}}/></View>
        <Text style={text(13,500)}>本机</Text><Text style={muted(12)}>{status()}</Text><Icon name="chevron_down" size={12}/>
      </ActionButton>
      <If when={device.open()}>
        <NavigationMenu trigger={device} width={254} placement="top"
          title={c.data().worker?(c.data().draining?"正在停止服务":"本地服务正在运行"):"首次发送时自动启动服务"}
          items={[
            ...c.agents().map(h=>({id:"local-agent-"+h,icon:h,label:nameOf(h),hint:c.unavailable(h)||"已安装",tooltip:c.unavailable(h)||nameOf(h)})),
            {id:"manage-agents",label:"管理执行者",divider:true,icon:"settings_2",action:()=>c.go("hub")},
            {id:"detect-agents",label:"重新检测",icon:"rotate_ccw",action:()=>void c.refresh(true)}
          ]}
          footer={{id:"local-service",icon:"laptop",label:c.data().worker?"完成当前任务后停止服务":"启动本地服务",
            disabled:c.data().draining,action:()=>void c.act(c.data().worker?"stop":"start")}}/>
      </If>
      <IconButton id="settings" icon="settings" action={()=>c.go("personal")} label="设置与个人记忆  ⌘,"/>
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
  const more=menuTrigger(),projects=menuTrigger();
  function commands():MenuRow[]{
    const chat=c.page()==="chat"&&!!c.sid(),root=c.selected()?.cwd;
    const list:MenuRow[]=[
      {id:"more-commands",label:"命令面板",icon:"search",hint:"⌘K",action:()=>c.launcher.set("all")},
    ];
    if(chat)list.push(
      {id:"session-goals",label:"任务与进度…",icon:"layers",action:()=>c.organizer.set("goals")},
      {id:"more-rename",label:"重命名…",icon:"square_pen",divider:true,action:()=>{title.set(c.selected()?.title??"");naming.set(true)}},
      {id:"more-archive",label:c.selected()?.archived?"取消归档":"归档会话",icon:"archive",disabled:c.busy(),
        action:()=>void c.act("archive",{session:c.sid(),archive:!c.selected()?.archived})});
    if(c.sid()&&root)list.push({id:"more-in-project",label:"在当前项目新建会话",icon:"folder",action:()=>nav.newChat(root)});
    if(chat)list.push(
      {id:"more-link",label:"关联项目…",icon:"folder_open",divider:true,action:()=>c.manage()},
      {id:"more-checkpoint",label:"分支与检查点…",icon:"git_branch",action:()=>c.manage("检查点")}
    );
    return list;
  }
  function chooseProject(){
    if(!c.projects().length&&!c.project())return c.pick();
    projects.toggle();
  }
  function projectItems():MenuRow[]{
    const paths=[...new Set([...c.projects(),...(c.project()?[c.project()!]:[])])];
    return [
      {id:"project-independent",label:"独立会话",icon:"square_pen",selected:!c.project(),action:()=>c.chooseProject(null)},
      ...paths.map((path,i)=>({
        id:"project-option-"+i,label:folderName(path),tooltip:path,icon:"folder",
        hint:paths.some(v=>v!==path&&folderName(v)===folderName(path))?folderName(path.slice(0,-folderName(path).length-1)):undefined,
        selected:path===c.project(),action:()=>c.chooseProject(path)
      }))
    ];
  }
  return <View desktop={{windowDrag:true}} style={{...row,height:barHeight,paddingLeft:c.visibleSide()||(c.visiblePanel()&&c.dockLeft())?22:controlsInset(90),paddingRight:20,gap:9}}>
    <If when={!c.visibleSide()}><IconButton id="show-sidebar" icon="panel_left" action={nav.toggle} label="展开侧栏  ⌘B"/></If>
    <If when={c.page()!=="chat"}>
      <IconButton icon="chevron_left" id="back" label={c.pages().at(-1)&&c.pages().at(-1)!=="chat"?"返回上一页":"返回会话"} action={c.back}/>
      <Text style={text(15,600)}>{c.page()==="desk"?(c.deskTab()==="空间"?"工作空间":c.deskTab()==="项目"?"关联项目":c.deskTab()==="搜索"?"搜索消息":c.deskTab()+" · "+(c.current()?.title||"当前会话")):c.page()==="automation"?"自动化":c.page()==="notifications"?"活动":c.page()==="personal"||c.page()==="hub"?"设置":c.page()==="project"?"项目主页":c.page()==="inbox"?"收件箱":"活动"}</Text>
      <If when={c.page()==="running"||c.page()==="notifications"}>
        <View style={{width:196,flexShrink:1}}>
          <Segments id="activity-type" label="活动分类" tabs compact selected={c.page()==="running"?0:1}
            testId={i=>i?"activity-notifications":"activity-running"}
            options={["运行中"+(c.runningCount()?" · "+c.runningCount():""),"通知"+(c.data().automation.notes.some(n=>!n.seen)?" · "+c.data().automation.notes.filter(n=>!n.seen).length:"")]}
            change={i=>{const key=i?"notifications":"running";c.page.set(key);c.activity.set(key)}}/>
        </View>
      </If>
    </If>
    <If when={c.page()==="chat" && !c.sid()}>
      <ActionButton variant="ghost" size="sm" testID="select-project" ref={projects.ref} onPress={chooseProject} tooltip={c.project()||"可选择本地目录，也可以直接开始"} expanded={projects.open()}
      style={[actionLayout.row, {...row,paddingHorizontal:8,height:30,gap:7,flexShrink:1}]}>
        <Icon name="folder"/><Text style={{...muted(13,500),numberOfLines:1,flexShrink:1}}>{c.project()?folderName(c.project()!):"选择项目"}</Text>
        <Icon name="chevron_down" size={12}/>
      </ActionButton>
      <If when={projects.open()}>
        <NavigationMenu trigger={projects} width={260} title="选择项目" items={projectItems()}
          footer={{id:"open-folder",icon:"folder_open",label:"打开文件夹…",action:c.pick}}/>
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
    <If when={c.page()!=="chat"&&c.pages().length&&c.pages().at(-1)!=="chat"}>
      <ActionButton variant="ghost" size="sm" accessibilityLabel="返回会话" onPress={()=>c.go("chat")}
      style={[actionLayout.stack, {padding:6}]}><Text style={muted(12,500)}>返回会话</Text></ActionButton>
    </If>
    <If when={c.page()==="chat"&&c.pages().length>0}><IconButton id="previous-page" icon="chevron_left" label="返回上一页" action={c.back}/></If>
    <If when={!c.visibleSide()&&c.badge()}><IconButton id="top-inbox" icon="inbox" label="收件箱" color={t().primary} action={()=>c.go("inbox")}/></If>
    <View style={{...row,borderRadius:radii.round,borderColor:t().line,borderWidth:1,backgroundColor:t().raised,padding:1,boxShadow:t().shadow}}>
      <If when={c.page()==="chat"&&!c.flowVisible()}>
        <ActionButton variant="ghost" size="sm" testID="flow-panel" accessibilityLabel="工作流" tooltip="打开工作流  ⌘⇧W"
          onPress={()=>!c.sid()&&c.wf.intent()<0&&!c.wf.items().length?c.planWith(0):c.toggleFlow()}
      style={[actionLayout.row, {...row,gap:6,height:30,paddingHorizontal:8}]}>
          <Icon name="workflow"/><If when={c.chatWidth()>554}><Text style={muted(13,500)}>工作流</Text></If>
        </ActionButton>
      </If>
      <If when={c.page()==="chat"&&(c.sid()||c.panel()||c.cwd())}>
        <If when={c.cwd()}><IconButton id="dock" icon="terminal" label="终端  ⌃`" color={c.consoleOpen()?t().primary:t().muted} action={()=>c.consoleOpen.update(x=>!x)}/></If>
        <IconButton id="work" icon="panel_right" label={c.panel()?"收起工作面板":"打开工作面板"} color={c.panel()?t().primary:t().muted} action={c.togglePanel}/>
      </If>
      <View ref={more.ref}><IconButton id="more-options" icon="ellipsis" label="更多选项" action={more.toggle}/></View>
      <If when={more.open()}><NavigationMenu trigger={more} width={258} align="end" items={commands()}/></If>
    </View>
  </View>;
}

