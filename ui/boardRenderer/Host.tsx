import { Text, View, WebView, signal } from "nsh";
import { Button, muted, theme } from "../common";
import { dark } from "../design";
import { tr } from "../i18n/index.ts";
import { rendererLabPage } from "./page.ts";

// Unmounted when the user leaves the lab tab. No daemon, conversation data or native message bridge.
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
