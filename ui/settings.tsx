import {Kbd} from "nsh-longbridge";
import { actionLayout, design, radii } from "./design";
import { Button as ActionButton, Switch } from "nsh-longbridge";
import themeTokens from "./theme.json";

import {InsetGroup, PageHeading, SectionEyebrow} from "./surfaces";
import { Canvas, View, Text, Scroll, signal, linkedSignal, setColorScheme, appInfo, cleanup, type JSX, type KeyEvent, type ViewRef } from "nsh";

import {type Client} from "./client";
import {locale, setLocale, tr} from "./i18n/index.ts";
import {
  SHORTCUTS,
  anyShortcutCustomized,
  formatBindingToKbd,
  isMacPlatform,
  keyEventToBinding,
  recordingShortcut,
  resetAllShortcuts,
  resetShortcut,
  setShortcutBinding,
  shortcutBinding,
  shortcutConflictFor,
  shortcutCustomized,
  shortcutGroupTitle,
  shortcutKbd,
  type ShortcutEntry,
} from "./shortcuts";
import {v2DaemonStatus,v2DefaultIsolation,v2SetDefaultIsolation} from "./v2Bridge";
import {setSystemNotificationsEnabled,systemNotificationsEnabled} from "./systemNotify";
import type {IsolationMode} from "./generated/protocol.ts";
import { Icon, IconButton, text, muted, row, theme as t, dark, tabular } from "./common";
import { canZoomIn, canZoomOut, formatZoomPercent, isDefaultZoom, resetUiZoom, sz, uiZoom, zoomIn, zoomOut } from "./zoom";
import {NavigationMenu, menuTrigger} from "./navigationMenu";
import {HubSection} from "./hub";
import {CapabilitiesPanel} from "./capabilities";
import {ProvidersPanel} from "./providers";
import {AutoRoutingPanel} from "./autoRouting";

export const settingsSections=[
 {name:"通用",en:"General",icon:"sliders_horizontal",id:"settings-general",keywords:"外观 主题 浅色 深色 缩放 字号 比例 语言 English 中文 跟随系统 对话 输入框 模型 推理强度 effort 通知 专注模式 隔离 appearance theme zoom scale font language focus isolation"},
 {name:"执行者",en:"Agents",icon:"activity",id:"open-hub",keywords:"本机连接 检测 工具 Harness 登录 agents probe install login claude codex antigravity kimi opencode deepseek pi"},
 {name:"供应商与网关",en:"Providers & Gateway",icon:"shield_check",id:"settings-providers",keywords:"第三方 API Key 中转站 网关 Coding Plan 套餐 Ollama LM Studio 本地模型 OpenRouter DeepSeek Anthropic OpenAI Gemini Kimi 智谱 火山 MiniMax 隔离 provider gateway relay vault"},
 {name:"Skills 与 MCP",en:"Skills & MCP",icon:"sparkles",id:"hub-Skills 与 MCP",keywords:"技能 扩展 插件 服务 导入 严格模式 OAuth 审批 审计 skills mcp tools capabilities hub"},
 {name:"自动路由",en:"Routing & Failover",icon:"git_branch",id:"hub-自动路由",keywords:"默认执行者 首选 备用 接力链 跨订阅 限额 冷却 容灾池 分类 规则 关键词 routing failover handoff pool"},
 {name:"快捷键",en:"Shortcuts",icon:"square_pen",id:"settings-shortcuts",keywords:"键盘 命令 快捷方式 shortcuts keymap"},
 {name:"关于 Legato",en:"About Legato",icon:"circle_help",id:"settings-about",keywords:"版本 构建号 客户端 build about daemon"}
] as const;
export type SettingsCategory=typeof settingsSections[number]["name"];
type Props={c:Client};

function Option(p:{id:string;label:string;hint:string;on:boolean;disabled?:boolean;first?:boolean;change:(on:boolean)=>void}){
 return <View style={{...row,gap:sz(18),paddingHorizontal:sz(14),paddingVertical:sz(13),borderTopWidth:p.first?0:1,borderColor:t().line}}>
  <View style={{flex:1,gap:sz(3)}}>
   <Text style={{...text(13.5,500),lineHeight:sz(19)}}>{p.label}</Text>
   <Text style={{...muted(12),lineHeight:sz(17)}}>{p.hint}</Text>
  </View>
  <Switch testID={p.id} checked={p.on} disabled={p.disabled} accessibilityLabel={p.label} accessibilityHint={p.hint}
   onChange={e=>p.change(e.checked)}/>
 </View>;
}

const themePref=signal<"light"|"dark"|"system">("system");

type ThemePalette = typeof themeTokens.cssVars.dark;

function hexAlpha(hex:string,alpha:number){
 const base=hex.slice(0,7);
 const byte=Math.round(Math.max(0,Math.min(1,alpha))*255).toString(16).padStart(2,"0");
 return base+byte;
}

function drawDesktopStage(g:Parameters<Parameters<typeof Canvas>[0]["draw"]>[0],w:number,h:number,pal:ThemePalette,isDark:boolean){
 const bg=g.createLinearGradient(0,0,w,h);
 if(isDark){
  bg.addColorStop(0,pal.card);
  bg.addColorStop(0.5,pal.muted);
  bg.addColorStop(1,pal.dock);
 }else{
  bg.addColorStop(0,pal.muted);
  bg.addColorStop(0.55,pal.border);
  bg.addColorStop(1,pal.muted);
 }
 g.fillStyle=bg;
 g.fillRect(0,0,w,h);
 // Subtle calm brand cobalt wash (satin, zero harsh glare)
 const glow=g.createLinearGradient(0,0,w,h);
 glow.addColorStop(0,hexAlpha(pal["brand-codex"],isDark?0.14:0.09));
 glow.addColorStop(1,hexAlpha(pal.primary,isDark?0.10:0.08));
 g.fillStyle=glow;
 g.fillRect(0,0,w,h);
}

function drawMiniLegatoWindow(
 g:Parameters<Parameters<typeof Canvas>[0]["draw"]>[0],
 x:number,y:number,w:number,h:number,
 pal:ThemePalette,
 isDark:boolean,
 mode:"theme"|"engineering"|"focus",
){
 const r=7;
 g.save();
 // Soft macOS window shadow
 g.shadowColor=hexAlpha(pal.shadow,isDark?0.55:0.18);
 g.shadowBlur=isDark?14:10;
 g.shadowOffsetY=3;
 g.beginPath();
 g.roundRect(x,y,w,h,r);
 g.fillStyle=pal.background;
 g.fill();
 g.restore();

 // Clip window interior
 g.save();
 g.beginPath();
 g.roundRect(x,y,w,h,r);
 g.clip();

 // Window base fill
 g.fillStyle=pal.background;
 g.fillRect(x,y,w,h);

 // 1. Left Sidebar
 const sideW=Math.round(w*(mode==="theme"?0.28:0.20));
 g.fillStyle=pal.sidebar.slice(0,7);
 g.fillRect(x,y,sideW,h);
 g.fillStyle=pal.border;
 g.fillRect(x+sideW,y,1,h);

 // macOS Traffic Lights
 const dotY=y+7.5;
 const lights=[pal.destructive,pal.warning,pal.success];
 for(let i=0;i<3;i++){
  g.beginPath();
  g.arc(x+8+i*6.5,dotY,2.1,0,Math.PI*2);
  g.fillStyle=hexAlpha(lights[i]!,isDark?0.85:0.78);
  g.fill();
 }

 // Active nav pill in sidebar
 g.beginPath();
 g.roundRect(x+5,y+16,sideW-10,9,3);
 g.fillStyle=pal["sidebar-accent"].slice(0,7);
 g.fill();
 g.beginPath();
 g.roundRect(x+8,y+19,3.5,3.5,1);
 g.fillStyle=pal.primary;
 g.fill();
 g.beginPath();
 g.roundRect(x+14,y+19.3,Math.max(10,sideW-24),2.6,1.3);
 g.fillStyle=hexAlpha(pal.foreground,0.78);
 g.fill();

 // Quiet nav rows
 const navWidths=[0.56,0.44];
 for(let i=0;i<navWidths.length;i++){
  const ny=y+29+i*8.5;
  g.beginPath();
  g.roundRect(x+8,ny,3,3,1);
  g.fillStyle=hexAlpha(pal["muted-foreground"],0.5);
  g.fill();
  g.beginPath();
  g.roundRect(x+14,ny+0.4,(sideW-22)*navWidths[i]!,2.3,1.1);
  g.fillStyle=hexAlpha(pal["muted-foreground"],0.45);
  g.fill();
 }

 // Project group + active thread with cobalt tick & emerald diff
 const projY=y+50;
 g.fillStyle=hexAlpha(pal.border,0.9);
 g.fillRect(x+6,projY-4,sideW-12,0.8);
 g.beginPath();
 g.roundRect(x+8,projY,sideW*0.42,2.4,1.2);
 g.fillStyle=hexAlpha(pal["muted-foreground"],0.55);
 g.fill();
 // Selected thread row
 g.beginPath();
 g.roundRect(x+5,projY+6,sideW-10,10,3);
 g.fillStyle=hexAlpha(pal["sidebar-accent"],0.9);
 g.fill();
 g.beginPath();
 g.roundRect(x+5,projY+8,1.8,6,1);
 g.fillStyle=pal.primary;
 g.fill();
 g.beginPath();
 g.roundRect(x+10,projY+9.8,Math.max(10,sideW-28),2.5,1.2);
 g.fillStyle=hexAlpha(pal.foreground,0.8);
 g.fill();
 g.beginPath();
 g.roundRect(x+sideW-13,projY+9.8,5,2.5,1.2);
 g.fillStyle=pal.success;
 g.fill();
 // Second quiet thread row
 if(h>86){
  g.beginPath();
  g.roundRect(x+10,projY+20,Math.max(10,sideW-26),2.3,1.1);
  g.fillStyle=hexAlpha(pal["muted-foreground"],0.38);
  g.fill();
 }

 // 2. Main Area (+ Optional Right Inspector & Bottom Terminal for Engineering)
 const mainX=x+sideW+1;
 const mainTotalW=w-sideW-1;
 const inspW=mode==="engineering"?Math.round(mainTotalW*0.37):0;
 const chatW=mainTotalW-inspW;
 const termH=mode==="engineering"?Math.round(h*0.26):0;
 const chatH=h-termH;

 // Top header strip inside chat column
 const hdrH=14;
 g.fillStyle=pal.border;
 g.fillRect(mainX,y+hdrH,mainTotalW,0.8);
 g.beginPath();
 g.roundRect(mainX+8,y+5.5,Math.min(48,chatW*0.34),3,1.5);
 g.fillStyle=hexAlpha(pal.foreground,0.72);
 g.fill();
 // Mini right toolbar dots in chat header
 for(let i=0;i<2;i++){
  g.beginPath();
  g.roundRect(mainX+chatW-18+i*7,y+5.2,4,3.5,1);
  g.fillStyle=i===0&&mode==="engineering"?pal.primary:hexAlpha(pal["muted-foreground"],0.48);
  g.fill();
 }

 // Reading column inside chat pane
 const padX=mode==="focus"?Math.round(chatW*0.20):Math.round(chatW*0.08);
 const colX=mainX+padX;
 const colW=chatW-padX*2;

 // Editorial Left-Aligned User Prompt Block (signature Legato 2px cobalt left stripe!)
 const promptY=y+hdrH+7;
 const promptH=mode==="theme"?15:18;
 g.beginPath();
 g.roundRect(colX,promptY,colW,promptH,3.5);
 g.fillStyle=pal.muted;
 g.fill();
 g.strokeStyle=pal.border;
 g.lineWidth=0.75;
 g.stroke();
 // Cobalt left stripe
 g.beginPath();
 g.roundRect(colX+0.5,promptY+2.5,2,promptH-5,1);
 g.fillStyle=pal.primary;
 g.fill();
 g.beginPath();
 g.roundRect(colX+7,promptY+5,colW*0.64,2.6,1.3);
 g.fillStyle=hexAlpha(pal.foreground,0.82);
 g.fill();
 if(promptH>=17){
  g.beginPath();
  g.roundRect(colX+7,promptY+10.5,colW*0.42,2.2,1.1);
  g.fillStyle=hexAlpha(pal["muted-foreground"],0.62);
  g.fill();
 }

 // Assistant Turn Header (Claude coral dot + name + model pill)
 const replyY=promptY+promptH+6.5;
 g.beginPath();
 g.arc(colX+3.2,replyY+2.5,2.7,0,Math.PI*2);
 g.fillStyle=pal["brand-claude"];
 g.fill();
 g.beginPath();
 g.roundRect(colX+8.5,replyY+1.2,24,2.8,1.4);
 g.fillStyle=hexAlpha(pal.foreground,0.82);
 g.fill();
 g.beginPath();
 g.roundRect(colX+36,replyY+0.6,22,4.2,2);
 g.fillStyle=pal.muted;
 g.fill();

 // Assistant prose lines
 const proseY=replyY+8;
 const proseW=mode==="focus"?[0.92,0.84,0.68]:[0.90,0.74];
 for(let i=0;i<proseW.length;i++){
  g.beginPath();
  g.roundRect(colX,proseY+i*5.2,colW*proseW[i]!,2.3,1.1);
  g.fillStyle=hexAlpha(pal.foreground,0.46);
  g.fill();
 }

 // Mini Syntax-Tinted Code / Diff Snippet
 const codeY=proseY+proseW.length*5.2+3;
 const composerH=mode==="theme"?16:19;
 const composerY=y+chatH-composerH-6;
 const codeH=Math.min(mode==="focus"?24:16,composerY-codeY-5);
 if(codeH>=10){
  g.beginPath();
  g.roundRect(colX,codeY,colW,codeH,3.5);
  g.fillStyle=pal.muted;
  g.fill();
  g.strokeStyle=pal.border;
  g.lineWidth=0.65;
  g.stroke();
  // Colored syntax tokens inside code card
  g.beginPath();
  g.roundRect(colX+5,codeY+4,colW*0.24,2,1);
  g.fillStyle=pal.primary;
  g.fill();
  g.beginPath();
  g.roundRect(colX+5+colW*0.27,codeY+4,colW*0.32,2,1);
  g.fillStyle=hexAlpha(pal.foreground,0.5);
  g.fill();
  if(codeH>=14){
   g.beginPath();
   g.roundRect(colX+5,codeY+9,colW*0.46,2,1);
   g.fillStyle=pal.success;
   g.fill();
  }
  if(codeH>=20){
   g.beginPath();
   g.roundRect(colX+5,codeY+14,colW*0.35,2,1);
   g.fillStyle=hexAlpha(pal["muted-foreground"],0.55);
   g.fill();
  }
 }

 // Floating Composer Card with Brand Cobalt Send Circle
 g.beginPath();
 g.roundRect(colX,composerY,colW,composerH,5);
 g.fillStyle=pal.card;
 g.fill();
 g.strokeStyle=pal.input;
 g.lineWidth=0.85;
 g.stroke();
 g.beginPath();
 g.roundRect(colX+6,composerY+5,colW*0.36,2.2,1.1);
 g.fillStyle=hexAlpha(pal["muted-foreground"],0.48);
 g.fill();
 // Brand Cobalt Send Circle
 const sendR=mode==="theme"?4.0:4.6;
 g.beginPath();
 g.arc(colX+colW-sendR-4.5,composerY+composerH-sendR-3.2,sendR,0,Math.PI*2);
 g.fillStyle=pal["button-default"];
 g.fill();

 // 3. Engineering Mode: Bottom GPU PTY Terminal Dock
 if(mode==="engineering"&&termH>18){
  const ty=y+chatH;
  g.fillStyle=pal.dock;
  g.fillRect(mainX,ty,chatW,termH);
  g.fillStyle=pal.border;
  g.fillRect(mainX,ty,chatW,0.8);
  // Terminal mini header (branch pill + zsh tab)
  g.beginPath();
  g.roundRect(mainX+7,ty+4,16,4.5,2);
  g.fillStyle=hexAlpha(pal.primary,0.22);
  g.fill();
  g.beginPath();
  g.roundRect(mainX+26,ty+4.8,14,3,1.5);
  g.fillStyle=hexAlpha(pal["muted-foreground"],0.45);
  g.fill();
  // Terminal output lines ($ cargo test + green ok)
  g.beginPath();
  g.roundRect(mainX+7,ty+13,chatW*0.44,2.3,1.1);
  g.fillStyle=hexAlpha(pal.foreground,0.52);
  g.fill();
  g.beginPath();
  g.roundRect(mainX+7,ty+19,chatW*0.28,2.3,1.1);
  g.fillStyle=pal.success;
  g.fill();
 }

 // 4. Engineering Mode: Right 5-Slot Inspector with Miniature Interactive GraphCanvasV2!
 if(mode==="engineering"&&inspW>24){
  const ix=mainX+chatW;
  g.fillStyle=pal.background;
  g.fillRect(ix,y,inspW,h);
  g.fillStyle=pal.border;
  g.fillRect(ix,y,1,h);
  g.fillRect(ix,y+hdrH,inspW,0.8);

  // 5-Slot Tab Pills (slot 2 "Canvas" active in cobalt!)
  const slotGap=3;
  const slotW=Math.max(10,(inspW-14-slotGap*4)/5);
  for(let i=0;i<5;i++){
   const sx=ix+7+i*(slotW+slotGap);
   g.beginPath();
   g.roundRect(sx,y+4,slotW,6,2);
   g.fillStyle=i===1?hexAlpha(pal.primary,0.28):hexAlpha(pal["muted-foreground"],0.22);
   g.fill();
  }

  // Subtle architectural dot grid inside miniature canvas
  g.fillStyle=hexAlpha(pal.border,0.95);
  for(let gx=ix+9;gx<ix+inspW-5;gx+=9){
   for(let gy=y+hdrH+8;gy<y+h-16;gy+=9){
    g.fillRect(gx,gy,1.1,1.1);
   }
  }

  // 3 Stacked Miniature Workflow DAG Nodes
  const nodeW=Math.round(inspW*0.58);
  const nodeH=17;
  const nodeX=ix+Math.round((inspW-nodeW)*0.38);
  const nY=[y+hdrH+10,y+hdrH+37,y+hdrH+64];
  const nodeAccents=[pal["brand-claude"],pal.warning,pal["brand-codex"]];

  // Vertical connecting arrows
  g.strokeStyle=pal.primary;
  g.lineWidth=1;
  for(let i=0;i<2;i++){
   const cx=nodeX+nodeW/2;
   g.beginPath();
   g.moveTo(cx,nY[i]!+nodeH);
   g.lineTo(cx,nY[i+1]!);
   g.stroke();
  }

  // Signature Amber Dashed `on_fail_target` Self-Healing Loop-Back Curve!
  g.save();
  g.setLineDash([2.5,2]);
  g.strokeStyle=pal.warning;
  g.lineWidth=1.1;
  const lx1=nodeX+nodeW;
  const ly1=nY[1]!+nodeH/2;
  const ly2=nY[0]!+nodeH/2;
  const swingX=Math.min(ix+inspW-5,lx1+18);
  g.beginPath();
  g.moveTo(lx1,ly1);
  g.bezierCurveTo(swingX,ly1,swingX,ly2,lx1,ly2);
  g.stroke();
  g.restore();

  // Draw the 3 node cards on top of edges
  for(let i=0;i<3;i++){
   const ny=nY[i]!;
   g.beginPath();
   g.roundRect(nodeX,ny,nodeW,nodeH,4);
   g.fillStyle=i===0?hexAlpha(pal.primary,isDark?0.16:0.10):pal.card;
   g.fill();
   g.strokeStyle=i===0?pal.primary:pal.border;
   g.lineWidth=i===0?1.1:0.75;
   g.stroke();
   // Agent/Kind dot
   g.beginPath();
   g.arc(nodeX+6.5,ny+6,2.1,0,Math.PI*2);
   g.fillStyle=nodeAccents[i]!;
   g.fill();
   // Node title bar + subtitle bar
   g.beginPath();
   g.roundRect(nodeX+12,ny+4.8,nodeW*0.48,2.4,1.2);
   g.fillStyle=hexAlpha(pal.foreground,0.78);
   g.fill();
   g.beginPath();
   g.roundRect(nodeX+12,ny+10.5,nodeW*0.32,1.9,0.9);
   g.fillStyle=hexAlpha(pal["muted-foreground"],0.5);
   g.fill();
  }

  // Bottom mini node inspector bar
  const drawerH=16;
  const drawerY=y+h-drawerH;
  g.fillStyle=pal.muted;
  g.fillRect(ix+1,drawerY,inspW-1,drawerH);
  g.fillStyle=pal.border;
  g.fillRect(ix+1,drawerY,inspW-1,0.8);
  g.beginPath();
  g.roundRect(ix+7,drawerY+5,inspW*0.32,5,2);
  g.fillStyle=hexAlpha(pal.primary,0.24);
  g.fill();
  g.beginPath();
  g.roundRect(ix+11+inspW*0.32,drawerY+5,inspW*0.44,5,2);
  g.fillStyle=pal.card;
  g.fill();
 }

 g.restore();

 // Crisp outer window bezel stroke
 g.beginPath();
 g.roundRect(x,y,w,h,r);
 g.strokeStyle=isDark?hexAlpha(pal.foreground,0.12):hexAlpha(pal.shadow,0.14);
 g.lineWidth=1;
 g.stroke();
}

function ThemePreviewCanvas(p:{variant:"system"|"light"|"dark"}){
 const lightPal=themeTokens.cssVars.light;
 const darkPal=themeTokens.cssVars.dark;
 return <Canvas style={{width:"100%",height:112}} draw={(g,{width:w,height:h})=>{
  if(w<20||h<20)return;
  const insetX=10,insetY=9;
  const winW=w-insetX*2,winH=h-insetY*2;
  if(p.variant==="light"){
   drawDesktopStage(g,w,h,lightPal,false);
   drawMiniLegatoWindow(g,insetX,insetY,winW,winH,lightPal,false,"theme");
  }else if(p.variant==="dark"){
   drawDesktopStage(g,w,h,darkPal,true);
   drawMiniLegatoWindow(g,insetX,insetY,winW,winH,darkPal,true,"theme");
  }else{
   // Apple macOS Sequoia/Tahoe iconic diagonal split: full Light Legato | full Dark Legato
   const topX=w*0.56,botX=w*0.44;
   g.save();
   g.beginPath();
   g.moveTo(0,0);g.lineTo(topX,0);g.lineTo(botX,h);g.lineTo(0,h);g.closePath();
   g.clip();
   drawDesktopStage(g,w,h,lightPal,false);
   drawMiniLegatoWindow(g,insetX,insetY,winW,winH,lightPal,false,"theme");
   g.restore();

   g.save();
   g.beginPath();
   g.moveTo(topX,0);g.lineTo(w,0);g.lineTo(w,h);g.lineTo(botX,h);g.closePath();
   g.clip();
   drawDesktopStage(g,w,h,darkPal,true);
   drawMiniLegatoWindow(g,insetX,insetY,winW,winH,darkPal,true,"theme");
   g.restore();

   // Crisp 1px diagonal glass sheen divider
   g.beginPath();
   g.moveTo(topX,0);g.lineTo(botX,h);
   g.strokeStyle=hexAlpha(lightPal.background,0.42);
   g.lineWidth=1;
   g.stroke();
  }
 }}/>;
}

function LayoutPreviewCanvas(p:{mode:"engineering"|"focus"}){
 const lightPal=themeTokens.cssVars.light;
 const darkPal=themeTokens.cssVars.dark;
 return <Canvas style={{width:"100%",height:146}} draw={(g,{width:w,height:h})=>{
  if(w<20||h<20)return;
  const isDark=dark();
  const pal=isDark?darkPal:lightPal;
  const insetX=11,insetY=10;
  drawDesktopStage(g,w,h,pal,isDark);
  drawMiniLegatoWindow(g,insetX,insetY,w-insetX*2,h-insetY*2,pal,isDark,p.mode);
 }}/>;
}

function Appearance(){
 const pick=(mode:"light"|"dark"|"system")=>{themePref.set(mode);setColorScheme(mode)};
 const cards:[{id:"system"|"light"|"dark";zh:string;en:string}][0][]=[
  {id:"system",zh:"跟随系统",en:"Auto"},
  {id:"light",zh:"浅色",en:"Light"},
  {id:"dark",zh:"深色",en:"Dark"},
 ];
 return <View style={{gap:10}}>
  <SectionEyebrow title={tr("外观主题","Appearance")}/>
  <View testID="settings-theme" style={{...row,gap:14,alignItems:"flex-start"}}>
   <Each of={cards} key={item=>item.id}>{item=>{
    const active=()=>themePref()===item().id;
    const label=()=>tr(item().zh,item().en);
    return <ActionButton variant="ghost" size="sm" testID={"appearance-"+item().id} accessibilityLabel={label()} selected={active()}
     onPress={()=>pick(item().id)}
     style={[actionLayout.stack,{flex:1,minWidth:0,borderRadius:radii.sheet,backgroundColor:"transparent"}]}
     hoverStyle={{backgroundColor:"transparent"}}>
     <View style={{width:"100%",gap:8,alignItems:"center"}}>
      <View style={{
       width:"100%",
       borderRadius:radii.sheet,
       overflow:"hidden",
       borderWidth:active()?2:1,
       borderColor:active()?t().primary:t().border,
       boxShadow:active()?t().focusShadow:t().shadow,
      }}>
       <ThemePreviewCanvas variant={item().id}/>
      </View>
      <Text style={text(12.5,active()?600:460,active()?t().primary:t().copy)}>{label()}</Text>
     </View>
    </ActionButton>;
   }}</Each>
  </View>
 </View>;
}

function General(p:Props){
 const {c}=p;
 const langMenu=menuTrigger();
 const isoMenu=menuTrigger();
 const iso=signal<IsolationMode>(v2DefaultIsolation());
 const isoLabel=(m:IsolationMode)=>m==="worktree_cow"?tr("Worktree 隔离","Worktree Isolation"):m==="read_only"?tr("只读分析","Read-Only"):tr("直写快照","Direct Snapshot");
 const pickIso=(m:IsolationMode)=>{iso.set(m);v2SetDefaultIsolation(m)};
 return <View style={{gap:24}}>
  <PageHeading title={tr("通用","General")}/>
  <Appearance/>

  {/* High-Fidelity Visual Workspace Mode Selector — self-explanatory Retina previews, zero redundant sub-copy */}
  <View style={{gap:10}}>
   <SectionEyebrow title={tr("工作台布局","Workspace Layout")}/>
   <View style={{...row,gap:14,alignItems:"flex-start"}}>
    <ActionButton variant="ghost" size="sm" testID="layout-mode-engineering" selected={!c.focusMode()}
     accessibilityLabel={tr("工程模式","Engineering Mode")} onPress={()=>c.setFocusMode(false)}
     style={[actionLayout.stack,{flex:1,minWidth:0,borderRadius:radii.sheet,backgroundColor:"transparent"}]}
     hoverStyle={{backgroundColor:"transparent"}}>
     <View style={{width:"100%",gap:8,alignItems:"center"}}>
      <View style={{
       width:"100%",
       borderRadius:radii.sheet,
       overflow:"hidden",
       borderWidth:!c.focusMode()?2:1,
       borderColor:!c.focusMode()?t().primary:t().border,
       boxShadow:!c.focusMode()?t().focusShadow:t().shadow,
      }}>
       <LayoutPreviewCanvas mode="engineering"/>
      </View>
      <Text style={text(12.5,!c.focusMode()?600:460,!c.focusMode()?t().primary:t().copy)}>{tr("工程模式","Engineering")}</Text>
     </View>
    </ActionButton>
    <ActionButton variant="ghost" size="sm" testID="toggle-focus-mode" selected={c.focusMode()}
     accessibilityLabel={tr("专注模式","Focus Mode")} onPress={()=>c.setFocusMode(true)}
     style={[actionLayout.stack,{flex:1,minWidth:0,borderRadius:radii.sheet,backgroundColor:"transparent"}]}
     hoverStyle={{backgroundColor:"transparent"}}>
     <View style={{width:"100%",gap:8,alignItems:"center"}}>
      <View style={{
       width:"100%",
       borderRadius:radii.sheet,
       overflow:"hidden",
       borderWidth:c.focusMode()?2:1,
       borderColor:c.focusMode()?t().primary:t().border,
       boxShadow:c.focusMode()?t().focusShadow:t().shadow,
      }}>
       <LayoutPreviewCanvas mode="focus"/>
      </View>
      <Text style={text(12.5,c.focusMode()?600:460,c.focusMode()?t().primary:t().copy)}>{tr("专注模式","Focus")}</Text>
     </View>
    </ActionButton>
   </View>
  </View>

  {/* Grouped Language, Isolation & Composer Display */}
  <View style={{gap:10}}>
   <SectionEyebrow title={tr("界面与语言","Display & Language")}/>
   <InsetGroup>
    <View testID="settings-zoom" style={{...row,paddingHorizontal:sz(14),paddingVertical:sz(13),gap:sz(12)}}>
     <View style={{flex:1,gap:sz(3)}}>
      <Text style={text(13.5,500)}>{tr("界面缩放","Interface Zoom")}</Text>
      <Text style={muted(12)}>{tr("在 85%–150% 间联动缩放文字、行高、控件与图标；支持快捷键 ⌘+ / ⌘− / ⌘0。","Scale typography, line height, controls, and icons from 85% to 150%. Shortcuts: ⌘+ / ⌘− / ⌘0.")}</Text>
     </View>
     <View style={{...row,gap:sz(6),flexShrink:0}}>
      <ActionButton variant="outline" size="xs" testID="settings-zoom-out" accessibilityLabel={tr("缩小界面","Zoom Out")}
       disabled={!canZoomOut(uiZoom())} onPress={()=>void zoomOut(false)}
       style={{minWidth:sz(28),paddingHorizontal:sz(8)}}>
       <Text style={{...text(13,600),...tabular}}>−</Text>
      </ActionButton>
      <ActionButton variant="ghost" size="xs" testID="settings-zoom-value"
       accessibilityLabel={tr("重置界面缩放为 100%","Reset Interface Zoom to 100%")}
       tooltip={isDefaultZoom(uiZoom())?tr("当前为默认缩放","Default zoom"):tr("点击重置为 100%","Click to reset to 100%")}
       onPress={()=>{if(!isDefaultZoom(uiZoom()))resetUiZoom(false)}}
       style={{minWidth:sz(54),paddingHorizontal:sz(8),backgroundColor:t().fill,borderWidth:1,borderColor:t().line,borderRadius:sz(radii.field)}}>
       <Text style={{...text(12.5,600,isDefaultZoom(uiZoom())?t().ink:t().primary),...tabular}}>{formatZoomPercent(uiZoom())}</Text>
      </ActionButton>
      <ActionButton variant="outline" size="xs" testID="settings-zoom-in" accessibilityLabel={tr("放大界面","Zoom In")}
       disabled={!canZoomIn(uiZoom())} onPress={()=>void zoomIn(false)}
       style={{minWidth:sz(28),paddingHorizontal:sz(8)}}>
       <Text style={{...text(13,600),...tabular}}>+</Text>
      </ActionButton>
      <If when={!isDefaultZoom(uiZoom())}>
       <IconButton id="settings-zoom-reset" icon="rotate_ccw" size={12} label={tr("重置为 100%","Reset to 100%")} action={()=>void resetUiZoom(false)}/>
      </If>
     </View>
    </View>
    <View style={{...row,paddingHorizontal:sz(14),paddingVertical:sz(13),gap:sz(12),borderTopWidth:1,borderColor:t().line}}>
     <View style={{flex:1,gap:sz(3)}}>
      <Text style={text(13.5,500)}>{tr("界面语言","Language")}</Text>
      <Text style={muted(12)}>{tr("即时切换简体中文与英文界面及错误提示。","Switch immediately between Simplified Chinese and English.")}</Text>
     </View>
     <ActionButton variant="ghost" size="sm" ref={langMenu.ref} testID="settings-language" accessibilityLabel={tr("选择界面语言","Select Language")} onPress={langMenu.toggle} expanded={langMenu.open()}
         style={[actionLayout.row, {...row,gap:sz(8),paddingHorizontal:sz(10),height:sz(design.control),backgroundColor:t().fill,borderWidth:1,borderColor:t().line,borderRadius:sz(design.radius.button)}]}>
      <Text style={text(12.5,500)}>{locale()==="zh-CN"?"简体中文":"English"}</Text>
      <Icon name="chevron_down" size={12}/>
     </ActionButton>
     <If when={langMenu.open()}>
      <NavigationMenu trigger={langMenu} align="end" width={168} items={[
       {id:"lang-zh",label:"简体中文",hint:"zh-CN",selected:locale()==="zh-CN",action:()=>setLocale("zh-CN")},
       {id:"lang-en",label:"English",hint:"en-US",selected:locale()==="en-US",action:()=>setLocale("en-US")}
      ]}/>
     </If>
    </View>
    <View style={{...row,paddingHorizontal:sz(14),paddingVertical:sz(13),gap:sz(12),borderTopWidth:1,borderColor:t().line}}>
     <View style={{flex:1,gap:sz(3)}}>
      <Text style={text(13.5,500)}>{tr("默认代码执行隔离","Default Execution Isolation")}</Text>
      <Text style={muted(12)}>{tr("决定执行者修改项目文件时的保护策略，多模型对比默认自动隔离。","Protection strategy when agents edit files. Parallel Compare always auto-isolates.")}</Text>
     </View>
     <ActionButton variant="ghost" size="sm" ref={isoMenu.ref} testID="settings-isolation" accessibilityLabel={tr("默认代码执行隔离","Default Execution Isolation")} onPress={isoMenu.toggle} expanded={isoMenu.open()}
         style={[actionLayout.row, {...row,gap:sz(8),paddingHorizontal:sz(10),height:sz(design.control),backgroundColor:t().fill,borderWidth:1,borderColor:t().line,borderRadius:sz(design.radius.button)}]}>
      <Icon name="shield_check" size={14} color={t().primary}/>
      <Text style={text(12.5,500)}>{isoLabel(iso())}</Text>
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
    <Option id="toggle-model-label" label={tr("显示模型名称与推理强度","Show Model & Reasoning Effort")} hint={tr("关闭后仍可从输入框「模型」菜单调整。","You can still adjust them anytime from the model picker.")}
     on={c.showModel()} change={on=>c.showModel.set(on)}/>
   </InsetGroup>
  </View>

  {/* Grouped Notifications */}
  <View style={{gap:10}}>
   <SectionEyebrow title={tr("通知与后台运行","Notifications & Background")}/>
   <InsetGroup>
    <Option first id="settings-notify" label={tr("macOS 系统通知","macOS System Notifications")} hint={tr("应用在后台时，有待办审批或任务完成摘要通过系统通知提醒。","Deliver macOS notifications for pending decisions and completed summaries while in background.")}
     on={systemNotificationsEnabled()} change={on=>{setSystemNotificationsEnabled(on)}}/>
   </InsetGroup>
  </View>
 </View>;
}

const shortcutGroups:readonly ShortcutEntry["group"][]=["navigation","session","workspace","inbox"];
function Shortcuts(){
 const notice=signal<{id:string;text:string}|null>(null);
 const conflict=signal<{id:string;binding:string;other:ShortcutEntry}|null>(null);
 let recorderRef:ViewRef|undefined;

 cleanup(()=>{
  if(recordingShortcut())recordingShortcut.set(null);
 });

 function stopRecording(){
  recordingShortcut.set(null);
  notice.set(null);
  conflict.set(null);
 }

 function startRecording(id:string){
  notice.set(null);
  conflict.set(null);
  recordingShortcut.set(id);
  requestAnimationFrame(()=>recorderRef?.focus());
 }

 function clearBinding(id:string){
  setShortcutBinding(id,"");
  stopRecording();
 }

 function applyConflictReplace(){
  const pending=conflict();
  if(!pending)return;
  setShortcutBinding(pending.id,pending.binding,pending.other.id);
  stopRecording();
 }

 function handleRecordKey(item:ShortcutEntry,e:KeyEvent){
  if(e.repeat||e.isComposing)return;
  const outcome=keyEventToBinding(e,isMacPlatform());
  if(outcome.kind==="ignore")return;
  if(outcome.kind==="cancel"){
   stopRecording();
   return;
  }
  if(outcome.kind==="clear"){
   clearBinding(item.id);
   return;
  }
  if(outcome.kind==="invalid"){
   conflict.set(null);
   if(outcome.reason==="need_modifier"){
    notice.set({
     id:item.id,
     text:tr("请搭配 ⌘ / ⌃ / ⌥ 修饰键，或使用 F1–F24 功能键","Combine with ⌘ / ⌃ / ⌥ or press an F1–F24 key")
    });
   }else if(outcome.reason==="reserved"){
    notice.set({
     id:item.id,
     text:tr(`${outcome.label||""} 为系统或文本编辑保留键，请换用其他组合`,`${outcome.label||""} is reserved by system or text editing`)
    });
   }else{
    notice.set({
     id:item.id,
     text:tr("暂不支持此按键，请尝试其他组合","This key is not supported — try another combination")
    });
   }
   return;
  }

  const hit=shortcutConflictFor(item.id,outcome.binding);
  if(hit){
   notice.set(null);
   conflict.set({id:item.id,binding:outcome.binding,other:hit});
   return;
  }

  setShortcutBinding(item.id,outcome.binding);
  stopRecording();
 }

 return <View style={{gap:20}}>
  <View style={{...row,alignItems:"flex-start",justifyContent:"space-between",gap:12}}>
   <View style={{flex:1,minWidth:0}}>
    <PageHeading
     title={tr("快捷键","Keyboard Shortcuts")}
     subtitle={tr("点击任意全局快捷键即可录制修改；即时检测冲突，全局与输入框内均生效。","Click any global shortcut to rebind. Conflicts are checked live and bindings work even while typing.")}
    />
   </View>
   <If when={anyShortcutCustomized()}>
    <ActionButton variant="outline" size="xs" testID="shortcuts-reset-all" onPress={()=>{stopRecording();resetAllShortcuts()}}>
     {tr("恢复全部默认","Reset All Defaults")}
    </ActionButton>
   </If>
  </View>
  <Each of={shortcutGroups}>{grp=>
   <View style={{gap:8}}>
    <SectionEyebrow title={shortcutGroupTitle(grp())}/>
    <InsetGroup>
     <Each of={SHORTCUTS.filter(s=>s.group===grp())} key={s=>s.id}>{(item,idx)=>{
      const isRec=()=>recordingShortcut()===item().id;
      const isCustom=()=>item().configurable&&shortcutCustomized(item().id);
      const currentKbd=()=>shortcutKbd(item().id);
      const rowNotice=()=>notice()?.id===item().id?notice()!.text:"";
      const rowConflict=()=>conflict()?.id===item().id?conflict()!:null;
      return <View style={{borderTopWidth:idx()>0?1:0,borderColor:t().line}}>
       <View style={{...row,paddingHorizontal:14,paddingVertical:10,gap:10,minHeight:46,alignItems:"center"}}>
        <View style={{...row,flex:1,gap:7,alignItems:"center",minWidth:0}}>
         <Text style={{...text(13,450,t().ink),numberOfLines:1}}>{tr(item().zh,item().en)}</Text>
         <If when={isCustom()}>
          <View testID={"shortcut-custom-dot-"+item().id} tooltip={tr("已自定义","Customized")} style={{width:5.5,height:5.5,borderRadius:radii.round,backgroundColor:t().primary,flexShrink:0}}/>
         </If>
        </View>
        <If when={item().configurable} else={
         <View style={{...row,gap:8,alignItems:"center",flexShrink:0}}>
          <Text style={muted(11)}>{tr("语境固定","Contextual")}</Text>
          <Kbd>{item().kbd}</Kbd>
         </View>
        }>
         <If when={isRec()} else={
          <View style={{...row,gap:6,alignItems:"center",flexShrink:0}}>
           <If when={isCustom()}>
            <IconButton id={"shortcut-reset-"+item().id} icon="rotate_ccw" size={12} label={tr("恢复默认","Reset to default")} action={()=>{stopRecording();resetShortcut(item().id)}}/>
           </If>
           <ActionButton
            variant="ghost"
            size="xs"
            testID={"shortcut-btn-"+item().id}
            accessibilityLabel={tr(`修改「${item().zh}」快捷键`,`Rebind ${item().en}`)}
            tooltip={tr("点击录制新快捷键","Click to record shortcut")}
            onPress={()=>startRecording(item().id)}
            style={[actionLayout.row,{...row,height:28,paddingHorizontal:4,borderRadius:radii.field}]}
            hoverStyle={{backgroundColor:t().hover}}
           >
            <If when={currentKbd()} else={
             <View style={{paddingHorizontal:8,height:22,borderRadius:5,borderWidth:1,borderColor:t().line,backgroundColor:t().fill,justifyContent:"center"}}>
              <Text style={muted(11.5,500)}>{tr("未设置","Unbound")}</Text>
             </View>
            }>
             <Kbd>{currentKbd()}</Kbd>
            </If>
           </ActionButton>
          </View>
         }>
          <View style={{...row,gap:6,alignItems:"center",flexShrink:0}}>
           <View
            ref={v=>{recorderRef=v;if(v)requestAnimationFrame(()=>v.focus())}}
            focusable
            captureKeys="all"
            testID={"shortcut-recorder-"+item().id}
            accessibilityLabel={tr(`正在录制「${item().zh}」快捷键`,`Recording shortcut for ${item().en}`)}
            onKeyDown={e=>handleRecordKey(item(),e)}
            style={{
             ...row,
             height:28,
             paddingHorizontal:10,
             gap:6,
             borderRadius:radii.field,
             borderWidth:1.5,
             borderColor:t().primary,
             backgroundColor:t().faint,
             boxShadow:t().focusShadow,
            }}
           >
            <View style={{width:6,height:6,borderRadius:radii.round,backgroundColor:t().primary}}/>
            <Text style={text(12,540,t().primary)}>{tr("按下快捷键…","Press keys…")}</Text>
           </View>
           <If when={!!shortcutBinding(item().id)}>
            <ActionButton variant="ghost" size="xs" testID={"shortcut-clear-"+item().id} onPress={()=>clearBinding(item().id)}>
             {tr("清除","Clear")}
            </ActionButton>
           </If>
           <ActionButton variant="ghost" size="xs" testID={"shortcut-cancel-"+item().id} onPress={stopRecording}>
            {tr("取消","Cancel")}
           </ActionButton>
          </View>
         </If>
        </If>
       </View>
       <If when={!!rowNotice()}>
        <View testID="shortcut-notice" style={{...row,gap:6,paddingHorizontal:14,paddingBottom:10,alignItems:"center"}}>
         <Icon name="circle_alert" size={12.5} color={t().warning}/>
         <Text style={text(12,480,t().warning)}>{rowNotice()}</Text>
        </View>
       </If>
       <If when={rowConflict()}>{pending=>
        <View testID="shortcut-conflict-bar" style={{...row,gap:8,marginHorizontal:14,marginBottom:10,paddingHorizontal:10,paddingVertical:8,borderRadius:radii.field,borderWidth:1,borderColor:t().warning+"44",backgroundColor:t().warning+"12",alignItems:"center",flexWrap:"wrap"}}>
         <Icon name="circle_alert" size={13} color={t().warning}/>
         <Text style={{...text(12,500,t().ink),flex:1,minWidth:160}}>
          {tr(
           `${formatBindingToKbd(pending().binding,isMacPlatform()?"macos":"other")} 已绑定给「${pending().other.zh}」`,
           `${formatBindingToKbd(pending().binding,isMacPlatform()?"macos":"other")} is already bound to "${pending().other.en}"`
          )}
         </Text>
         <ActionButton variant="default" size="xs" testID="shortcut-conflict-replace" onPress={applyConflictReplace}>
          {tr("替换并解绑原项","Replace")}
         </ActionButton>
         <ActionButton variant="ghost" size="xs" testID="shortcut-conflict-cancel" onPress={stopRecording}>
          {tr("取消","Cancel")}
         </ActionButton>
        </View>
       }</If>
      </View>;
     }}</Each>
    </InsetGroup>
   </View>
  }</Each>
 </View>;
}

function About(){
 const app=appInfo();
 const st=v2DaemonStatus();
 return <View style={{gap:18}}>
  <PageHeading title={tr("关于 Legato","About Legato")}/>
  <InsetGroup>
   <View selectable style={{padding:16,gap:6}}>
    <Text style={text(15,600)}>Legato {app.version||""}{app.build!=null?" ("+app.build+")":""}</Text>
    <Text style={muted(12.5)}>{app.id}</Text>
   </View>
   <If when={st}>{s=>
    <View selectable style={{gap:5,padding:16,borderTopWidth:1,borderColor:t().line,backgroundColor:t().fill}}>
     <Text style={{...text(13,600),...tabular}}>{tr("本地核心服务","Local Daemon")} · legatod {s().daemon_version}</Text>
     <Text style={{...muted(12),...tabular}}>{tr("协议","Protocol")} v{s().protocol_version} · PID {s().pid} · {tr("已就绪执行者","Ready Agents")} {s().ready_agents}</Text>
     <Text style={{...muted(11.5),fontFamily:"Menlo"}}>Socket: {s().socket_path}</Text>
     <Text style={{...muted(11.5),fontFamily:"Menlo"}}>{tr("数据库","Database")}: {s().db_path}</Text>
    </View>
   }</If>
  </InsetGroup>
 </View>;
}

export function Settings(p:Props&{children?:JSX.Element}){
 const {c}=p;
 const isCategory=(name:string):name is SettingsCategory=>settingsSections.some(s=>s.name===name);
 const selected=linkedSignal<SettingsCategory>(()=>{
  const sec=c.settingsSection();
  if(isCategory(sec))return sec;
  const {section}=c.settingsTarget();
  return isCategory(section)?section:"通用";
 });

 return <Scroll keyboardShouldPersistTaps="handled" style={{flex:1}} contentStyle={{paddingHorizontal:36,paddingTop:24,paddingBottom:48}}>
  <View style={{width:"100%",maxWidth:740,alignSelf:"center"}}>
   <If when={selected()==="通用"}><General c={c}/></If>
   <If when={selected()==="执行者"}><HubSection c={c}/></If>
   <If when={selected()==="供应商与网关"}><ProvidersPanel c={c}/></If>
   <If when={selected()==="Skills 与 MCP"}><CapabilitiesPanel c={c}/></If>
   <If when={selected()==="自动路由"}><AutoRoutingPanel c={c}/></If>
   <If when={selected()==="快捷键"}><Shortcuts/></If>
   <If when={selected()==="关于 Legato"}><About/></If>
  </View>
 </Scroll>;
}
