import { mount, View, Text, cleanup } from "nsh";
import { Button as ActionButton } from "nsh-longbridge";
import {mainTitleBar} from "./ui/windowBar";
import { Window, Application } from "nsh/desktop";
import { Desk } from './ui/desk';
import { client,epoch } from "./ui/client";
import { Sidebar, Header, navigation } from "./ui/navigation";

import {OutlinePanel} from "./ui/outline";
import {Launcher} from "./ui/launcher";
import {Dock} from "./ui/terminal";
import { Panel } from "./ui/panel";
import { Chat } from "./ui/chat";
import { Automation, Notifications } from "./ui/automation";
import { MemoryPage } from "./ui/memory";
import { Inbox, Running } from "./ui/requests";
import { Button, Icon, IconButton, row, theme, text, tabular } from "./ui/common";
import { isDefaultZoom, resetUiZoom, sz, zoomHud } from "./ui/zoom";
import { tr } from "./ui/i18n/index.ts";

let saveOnClose:(()=>Promise<void>)|undefined;
function App(){
  const c=client();
  saveOnClose=c.flushDraft;
  cleanup(Application.on("quit",c.flushDraft));
  cleanup(()=>{if(saveOnClose===c.flushDraft)saveOnClose=undefined});
  const nav=navigation(c);
  return <View style={{flex:1,flexDirection:"row"}}>
    <If when={c.visibleSide()}><Sidebar c={c} nav={nav}/></If>
    <View style={{flex:1,minWidth:0,backgroundColor:theme().paper}}>
     <View style={{flex:1,minHeight:0,flexDirection:c.dockLeft()?"row-reverse":"row"}}>
      <View style={{flex:1,minWidth:0,display:c.compactPanel()?"none":"flex",flexDirection:"column"}}>

      <Header c={c} nav={nav}/>
      <If when={c.error()}>
        <View role="alert" style={{...row,paddingHorizontal:22,paddingVertical:4,gap:8}}>
          <Icon name="circle_alert" color={theme().warning}/>
          <Text style={{...text(13,400,theme().warning),flex:1}}>{c.error()}</Text>
          <IconButton icon="x" label={tr("关闭提示","Dismiss")} action={()=>c.error.set("")}/>
        </View>
      </If>
      <If when={c.ready()&&!c.data().worker&&c.data().active.some(j=>j.state!=="blocked")}>
        <View style={{...row,paddingHorizontal:22,paddingVertical:5,gap:8}}>
          <Text style={{...text(13,400,theme().warning),flex:1}}>{tr("本地服务已停止，任务状态需要核对。","Local daemon stopped — restart to sync active runs.")}</Text>
          <Button label={tr("启动服务","Start Daemon")} action={()=>void c.act("start")}/>
        </View>
      </If>
      <If when={c.page()==="chat"}><Chat c={c}/></If>

      <If when={c.page()==="personal"||c.page()==="memory"||c.page()==="project"}><Each of={[c.page()==="project"?c.projectRoot():c.page()]} key={root=>root}>{_root=><MemoryPage c={c}/>}</Each></If>
      <If when={c.page()==="desk"}><Desk c={c}/></If>
      <If when={c.page()==="inbox"}><Inbox c={c}/></If>
      <If when={c.page()==="automation"||c.keepAutomation()}>
        <View style={{flex:1,display:c.page()==="automation"?"flex":"none",flexDirection:"column"}}><Automation c={c}/></View>
      </If>
      <If when={c.page()==="notifications"}><Notifications c={c}/></If>
      <If when={c.page()==="running"}><Running c={c}/></If>
      </View>
      <Panel c={c}/>
     </View>
     <Dock c={c}/>
    </View>
    <If when={c.launcher()}><If when={c.launcher()==="outline"} else={<Launcher c={c}/>}><OutlinePanel c={c}/></If></If>
    <If when={zoomHud()}>{hud=>
      <View testID="zoom-hud" role="status" style={{
        position:"absolute",top:14,right:16,zIndex:90,
        ...row,gap:sz(6),paddingLeft:sz(11),paddingRight:isDefaultZoom(hud().scale)?sz(11):sz(6),paddingVertical:sz(5),
        borderRadius:sz(10),borderWidth:1,borderColor:theme().border,
        backgroundColor:theme().raised,boxShadow:theme().floatShadow,
      }}>
        <Text style={{...text(12,600,theme().ink),...tabular}}>{hud().percent}</Text>
        <If when={!isDefaultZoom(hud().scale)}>
          <ActionButton variant="ghost" size="xs" testID="zoom-hud-reset"
            accessibilityLabel={tr("重置界面缩放为 100%","Reset Interface Zoom to 100%")}
            onPress={()=>void resetUiZoom(true)}>
            {tr("重置","Reset")}
          </ActionButton>
        </If>
      </View>
    }</If>
  </View>;
}

mount(()=><Window id="main" onClosePress={()=>void saveOnClose?.()} title="Legato" titleBar={mainTitleBar}
  defaultSize={{width:1220,height:790}} minSize={{width:820,height:540}} restoreBounds defaultPosition="center">
  <Each of={[epoch()]} key={id=>id}>{_id=><App/>}</Each>
</Window>);

