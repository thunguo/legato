import {colorScheme, computed, setColorScheme, signal, Storage, token, type Tokens} from "nsh";

// Legato Studio defaults over nsh-longbridge tokens. Keep opaque swatches
// in sRGB so Canvas and alpha-suffixed strokes use the same colors as controls.
export const design={
  reading:760, control:30,
  space:{inline:4,tight:6,row:8,block:12,panel:16,section:24},
  radius:{mark:2,small:4,round:999,button:8,field:8,inner:6,sheet:10,composer:16,tag:6},
  type:{micro:11,caption:11,meta:12,detail:12,ui:13,body:13,article:14.5,message:14.5,title:16,input:15,display:22,heading:22},
  motion:{micro:90,press:75,hover:90,surface:150,reveal:150,sheet:150,spatial:220,ease:"cubic-bezier(0.16,1,0.3,1)"}
} as const;
export const radii=design.radius;
export const dark=()=>colorScheme()==="dark";
export type ThemePreference="system"|"light"|"dark";
const THEME_STORAGE_KEY="legato.v2.theme";
export const themePreference=signal<ThemePreference>("system");
export function applyThemePreference(mode:ThemePreference){
  themePreference.set(mode);
  setColorScheme(mode);
  if(mode==="system")void Storage.removeItem(THEME_STORAGE_KEY).catch(()=>{});
  else void Storage.setItem(THEME_STORAGE_KEY,mode).catch(()=>{});
}
export function toggleThemePreference(){
  applyThemePreference(dark()?"light":"dark");
}
void Storage.getItem(THEME_STORAGE_KEY)
  .then(raw=>{
    if(raw==="light"||raw==="dark"||raw==="system"){
      themePreference.set(raw);
      setColorScheme(raw);
    }
  })
  .catch(()=>{});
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
    shadow:dark()?`0 4px 18px ${shadow("24")}`:`0 1px 4px ${shadow("0a")}, 0 8px 21px ${shadow("09")}`,
    focusShadow:dark()?`0 0 0 2px ${color("ring").slice(0,7)}24, 0 6px 22px ${shadow("28")}`:`0 0 0 2px ${color("ring").slice(0,7)}22, 0 8px 26px ${shadow("10")}`,
    floatShadow:dark()?`0 9px 32px ${shadow("40")}, 0 2px 6px ${shadow("22")}`:`0 7px 30px ${shadow("1c")}, 0 2px 5px ${shadow("0c")}`,
    popoverShadow:dark()?`0 18px 46px ${shadow("66")}, 0 4px 14px ${shadow("38")}`:`0 14px 40px ${shadow("20")}, 0 2px 10px ${shadow("0f")}`
  }
});
export const inputStyle=(height=32)=>({height});
export const panelStyle=()=>({
  borderRadius:design.radius.sheet,padding:design.space.block,gap:design.space.row,
  backgroundColor:theme().raised,borderWidth:1,borderColor:theme().line
});
export const menuRow={height:design.control,paddingHorizontal:8,borderRadius:design.radius.tag,gap:7};


export const codeMetrics={fontFamily:"Menlo",fontSize:12,lineHeight:21} as const;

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
  const body={fontSize:dense?design.type.body:design.type.message,lineHeight:dense?22:26,color:palette.copy};
  return {
    root:body,paragraph:body,
    heading:{fontSize:body.fontSize+2,fontWeight:600,lineHeight:body.lineHeight+2,color:palette.ink},
    code:{...codeMetrics,color:palette.primary},
    codeBlock:{backgroundColor:palette.fill,padding:design.space.block,borderRadius:design.radius.field},
    codeBlockCode:{...codeMetrics,color:palette.ink}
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

/**
 * Light/Dark adaptive 16-color ANSI palette for NSH `<Terminal>` derived strictly from
 * Legato semantic theme tokens so Light Mode is crisp & high-contrast (no dark-only canvas).
 */
export function terminalPalette(){
  const p=theme();
  const isDark=dark();
  return {
    foreground:p.ink,
    background:p.paper,
    ansi:isDark
      ?[
        p.raised,p.danger,p.success,p.warning,p.primary,p.gitMerged,p.mcp,p.copy,
        p.muted,p.danger,p.success,p.warning,p.primary,p.skill,p.mcp,p.ink
      ]
      :[
        p.ink,p.danger,p.success,p.warning,p.primary,p.gitMerged,p.mcp,p.muted,
        p.copy,p.danger,p.success,p.warning,p.primary,p.skill,p.mcp,p.line
      ]
  };
}

/**
 * Reactive cursor style for NSH `<Terminal>` (`nsh-base` leaves the cursor overlay
 * completely unstyled by default). Renders a crisp 2pt accent bar while focused
 * (never obscuring characters underneath) and a 1-cell hollow outline when unfocused.
 */
export function terminalCursorStyle(focused:boolean){
  const p=theme();
  return focused
    ?{width:2,marginVertical:1,backgroundColor:p.primary,borderWidth:0,borderRadius:1}
    :{marginVertical:1,backgroundColor:"transparent",borderWidth:1,borderColor:p.muted,borderRadius:1};
}
