import {colorScheme, computed, token, type Tokens} from "nsh";
import {fontPx, sz} from "./zoom.ts";

// Legato Studio defaults over nsh-longbridge tokens. Keep opaque swatches
// in sRGB so Canvas and alpha-suffixed strokes use the same colors as controls.
export const design={
  reading:740, control:28,
  space:{inline:4,tight:6,row:8,block:12,panel:16,section:22},
  radius:{mark:2,small:4,round:999,button:8,field:7,inner:6,sheet:9,composer:16,tag:6},
  type:{micro:10.5,caption:11,meta:11.5,detail:11.5,ui:12.5,body:12.5,article:13.5,message:13.5,title:15,input:13.5,display:20,heading:20},
  motion:{micro:90,press:75,hover:90,surface:150,reveal:150,sheet:150,spatial:220,ease:"cubic-bezier(0.16,1,0.3,1)"}
} as const;
export const radii=design.radius;
export const dark=()=>colorScheme()==="dark";
export const theme=computed(()=>{
  const color=(key:keyof Tokens)=>String(token(key)).replace(/^(#[0-9a-f]{6})ff$/i,"$1");
  const extra=(key:string,fallback:string)=>{
    const raw=token(key as keyof Tokens);
    return raw?String(raw).replace(/^(#[0-9a-f]{6})ff$/i,"$1"):fallback;
  };
  const ink=color("foreground"),copy=color("secondary-foreground"),primary=color("primary"),accent=color("accent");
  const shadow=(alpha:string)=>color("overlay").slice(0,7)+alpha;
  const faint=primary.slice(0,7)+(dark()?"26":"1a");
  const fill=color("secondary"),success=color("success"),warning=color("warning"),danger=color("destructive");
  return {
    ink,copy,paper:color("background"),raised:color("card"),line:color("border"),
    primary,destructiveText:color("destructive-foreground"),overlay:color("overlay"),contrast:color("button-default-foreground"),
    muted:color("muted-foreground"),border:color("input"),ring:color("ring"),
    fill,hover:accent,pressed:color("border"),faint,selected:color("sidebar-accent"),
    primarySubtle:faint,
    primaryBorder:primary.slice(0,7)+(dark()?"55":"44"),
    successSubtle:success.slice(0,7)+(dark()?"20":"16"),
    warningSubtle:warning.slice(0,7)+(dark()?"22":"16"),
    warningBorder:warning.slice(0,7)+(dark()?"55":"44"),
    dangerSubtle:danger.slice(0,7)+(dark()?"22":"16"),
    dangerBorder:danger.slice(0,7)+(dark()?"55":"44"),
    side:color("sidebar"),danger,success,warning,
    dock:extra("dock",fill),
    queue:extra("queue",primary),
    dirty:extra("dirty",warning),
    gitOpen:extra("git-open",success),
    gitMerged:extra("git-merged",primary),
    gitClosed:extra("git-closed",danger),
    skill:extra("skill",primary),
    mcp:extra("mcp",success),
    paste:extra("paste",warning),
    brandClaude:extra("brand-claude",warning),
    brandCodex:extra("brand-codex",primary),
    brandAntigravity:extra("brand-antigravity",primary),
    brandDsh:extra("brand-dsh",primary),
    brandKimi:extra("brand-kimi",primary),
    focusBorder:extra("focus-border",primary.slice(0,7)+(dark()?"3d":"30")),
    focusBorderNeutral:extra("focus-border-neutral",color("input")),
    toastBgStart:extra("toast-bg-start",ink),
    toastBgEnd:extra("toast-bg-end",ink),
    toastBorder:extra("toast-border",color("border")),
    toastRim:extra("toast-rim",color("border")),
    toastFg:extra("toast-fg",color("primary-foreground")),
    toastMuted:extra("toast-muted",color("muted-foreground")),
    toastBtnBg:extra("toast-btn-bg",fill),
    toastBtnHover:extra("toast-btn-hover",accent),
    toastDotWarn:extra("toast-dot-warn",warning),
    toastDotOk:extra("toast-dot-ok",success),
    toastDotInfo:extra("toast-dot-info",primary),
    plusKbdBg:extra("plus-kbd-bg",fill),
    shadow:dark()?`0 4px 18px ${shadow("2c")}`:`0 1px 2px ${shadow("09")}, 0 5px 16px ${shadow("0c")}`,
    focusShadow:dark()?`0 0 0 3px ${primary.slice(0,7)}11, 0 10px 30px ${shadow("48")}`:`0 0 0 3px ${primary.slice(0,7)}0c, 0 2px 6px ${shadow("0b")}, 0 12px 30px ${shadow("14")}`,
    focusRibbonShadow:dark()?`0 10px 30px ${shadow("48")}`:`0 2px 6px ${shadow("0b")}, 0 12px 30px ${shadow("14")}`,
    toastShadow:dark()?`0 16px 40px ${shadow("5c")}, 0 4px 12px ${shadow("36")}`:`0 14px 36px ${shadow("38")}, 0 3px 10px ${shadow("1a")}`,
    floatShadow:dark()?`0 9px 32px ${shadow("40")}, 0 2px 6px ${shadow("22")}`:`0 7px 30px ${shadow("1c")}, 0 2px 5px ${shadow("0c")}`,
    popoverShadow:dark()?`0 18px 46px ${shadow("66")}, 0 4px 14px ${shadow("38")}`:`0 14px 40px ${shadow("20")}, 0 2px 10px ${shadow("0f")}`
  }
});
export const inputStyle=(height=32)=>({height:sz(height)});
export const panelStyle=()=>({
  borderRadius:sz(design.radius.sheet),padding:sz(design.space.block),gap:sz(design.space.row),
  backgroundColor:theme().raised,borderWidth:1,borderColor:theme().line
});
export const menuRow={height:design.control,paddingHorizontal:8,borderRadius:design.radius.tag,gap:7};


export const codeMetrics={fontFamily:"Menlo",fontSize:11.5,lineHeight:19} as const;

// Content-sized ghost buttons in lists and toolbars. Longbridge owns
// focus, keyboard activation, pointer feedback and disabled appearance.
const fit={height:"auto",minHeight:24,paddingHorizontal:0,paddingVertical:0} as const;
export const actionLayout={
  square:{...fit,justifyContent:"center"},
  row:{...fit,justifyContent:"flex-start"},
  stack:{...fit,flexDirection:"column",alignItems:"stretch"}
} as const;

// The three Markdown hosts share one scale. Dense panes use the smaller
// body step, while a conversation uses the article step.
export function markdownOptions(streaming=false){
  return {math:true,html:false,images:false,links:false,preserveLineBreaks:true,streaming};
}
export function markdownStyles(dense=false){
  const palette=theme();
  const baseSize=dense?design.type.body:design.type.message;
  const baseLine=dense?20:23.5;
  const body={fontSize:fontPx(baseSize),lineHeight:sz(baseLine),color:palette.copy};
  return {
    root:body,paragraph:body,
    heading:{fontSize:fontPx(baseSize+1.5),fontWeight:600,lineHeight:sz(baseLine+2),color:palette.ink},
    code:{...codeMetrics,fontSize:fontPx(codeMetrics.fontSize),lineHeight:sz(codeMetrics.lineHeight),color:palette.ink,backgroundColor:palette.fill,borderRadius:sz(design.radius.small)},
    codeBlock:{backgroundColor:palette.fill,padding:sz(design.space.block),borderRadius:sz(design.radius.field)},
    codeBlockCode:{...codeMetrics,fontSize:fontPx(codeMetrics.fontSize),lineHeight:sz(codeMetrics.lineHeight),color:palette.ink}
  };
}
export function diffStyles(){
  const palette=theme();
  return {
    side:{color:palette.copy},lineNumber:{color:palette.muted},
    lineNumberAdded:{color:palette.success},lineNumberDeleted:{color:palette.danger},
    lineAdded:{backgroundColor:palette.success+"16"},lineDeleted:{backgroundColor:palette.danger+"16"},
    wordAdded:{backgroundColor:palette.success+"32"},wordDeleted:{backgroundColor:palette.danger+"32"},
    filler:{backgroundColor:palette.fill}
  };
}
