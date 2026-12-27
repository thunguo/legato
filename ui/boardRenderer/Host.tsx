import { Text, View, WebView, effect, signal, type WebViewRef } from "nsh";
import { Button, muted, theme } from "../common";
import { dark } from "../design";
import { tr } from "../i18n/index.ts";
import type { BoardView } from "../generated/protocol.ts";
import { boardSuggestion } from "../stores/runBoard.ts";
import { liveBoardPage, preparingHeight, rendererLabPage } from "./page.ts";

// Standalone fixture. No daemon, conversation data or native message bridge.
export function RenderLab() {
  const failure = signal("");
  const html = rendererLabPage(dark() ? "dark" : "light");
  return <View testID="render-lab" style={{flex:1,minHeight:0,backgroundColor:theme().paper}}>
    <If when={failure()} else={
      <WebView testID="render-lab-web" html={html} incognito allowNavigation={[]}
        accessibilityLabel={tr("白板渲染测试","Whiteboard Render Lab")}
        style={{flex:1,minHeight:0}}
        onError={e=>failure.set(e.code||"ERR_WEBVIEW")}/>
    }>
      <View testID="render-lab-error" style={{flex:1,alignItems:"center",justifyContent:"center",gap:12,padding:20}}>
        <Text style={muted(14)}>{failure()==="ERR_FEATURE_UNAVAILABLE_ON_PLATFORM"
          ?tr("此平台不支持内嵌网页。","Web views are unavailable on this platform.")
          :tr("无法加载渲染测试页面。","Could not load the render lab.")}</Text>
        <Text style={muted(12)}>{failure()}</Text>
        <Button id="render-lab-retry" label={tr("重新加载","Reload")} action={()=>failure.set("")}/>
      </View>
    </If>
  </View>;
}

// One WebView per expanded run. Wait for the bundled page to install its
// message listener before sending the latest complete snapshot.
export function LiveBoard(p:{view:()=>BoardView|undefined;suggest:(prompt:string)=>void}) {
  const ready=signal(0), height=signal(p.view()?.scene?128:preparingHeight), invalid=signal(false), failed=signal(false);
  let web:WebViewRef|undefined;
  effect(()=>{
    const board=p.view();
    if(!ready()||failed()||!board)return;
    web?.postMessage(JSON.stringify({revision:board.revision,scene:board.scene,preparing:!board.scene,dark:dark()}));
  });
  function receive(e:{data:string}) {
    let m;
    try { m=JSON.parse(e.data); } catch { return; }
    switch(m?.kind) {
      case "ready":ready.update(n=>n+1);break;
      case "resize":if(Number.isSafeInteger(m.height)&&m.height>0)height.set(m.height);break;
      case "invalid":invalid.set(true);break;
      case "painted":invalid.set(false);break;
      case "suggest":{
        const prompt=boardSuggestion(p.view(),m.revision,m.prompt);
        if(prompt)p.suggest(prompt);
      }
    }
  }
  return <View style={{gap:6}}>
    <If when={!failed()} else={
      <Button label={tr("重新加载画面","Reload drawing")} action={()=>{ready.set(0);failed.set(false);}}/>
    }>
      <WebView testID={(p.view()?.scene?"board-live-":"board-skeleton-")+p.view()?.run_id} ref={v=>web=v} html={liveBoardPage}
        accessibilityLabel={p.view()?.scene?tr("Codex 实时绘图","Codex live drawing"):tr("正在准备画面…","Preparing the drawing…")}
        incognito allowNavigation={[]} scrollable={height()>4096}
        style={{height:Math.min(height(),4096),backgroundColor:"transparent"}}
        onMessage={receive} onError={()=>failed.set(true)}/>
    </If>
    <If when={invalid()}><Text style={muted(12)}>{tr("无法显示最新画面，执行不受影响。","Cannot show the latest drawing. Execution is unaffected.")}</Text></If>
  </View>;
}
