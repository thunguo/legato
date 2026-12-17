import {setTranslator} from "nsh-longbridge";
import {colorScheme, computed, token, type Tokens} from "nsh";

const labels:Record<string,string>={
  loading:"加载中",close:"关闭",back:"返回",search:"搜索",clear:"清除",remove:"移除",
  "no-items":"没有符合条件的选项",cancel:"取消",apply:"应用",done:"完成",create:"创建",
  "select-all":"全选","clear-selection":"清除选择","command-palette":"命令面板",
  "more-tabs":"更多标签页",previous:"上一项",next:"下一项"
};
setTranslator(key=>labels[key]??null);

// Longbridge neutral defaults for NSH drawing primitives. Keep opaque swatches
// in sRGB so Canvas and alpha-suffixed strokes use the same colors as controls.
export const design={
  reading:692, control:32,
  space:{inline:4,tight:4,row:8,block:12,panel:16,section:24},
  radius:{mark:2,small:4,round:999,button:8,field:8,inner:6,sheet:10,composer:14,tag:6},
  type:{caption:12,detail:12,body:14,message:16,input:16,heading:20},
  motion:{press:75,hover:150,reveal:150,sheet:150,ease:"cubic-bezier(0,0,.2,1)"}
} as const;
export const radii=design.radius;
export const dark=()=>colorScheme()==="dark";
export const theme=computed(()=>{
  const color=(key:keyof Tokens)=>String(token(key)).replace(/^(#[0-9a-f]{6})ff$/i,"$1");
  const ink=color("foreground"),primary=color("primary"),accent=color("accent");
  const shadow=(alpha:string)=>color("overlay").slice(0,7)+alpha;
  return {
    ink,copy:ink,paper:color("background"),raised:color("card"),line:color("border"),
    primary,destructiveText:color("destructive-foreground"),overlay:color("overlay"),contrast:color("primary-foreground"),
    muted:color("muted-foreground"),border:color("input"),ring:color("ring"),
    fill:color("secondary"),hover:accent,pressed:color("border"),faint:accent,selected:color("sidebar-accent"),
    side:color("sidebar"),danger:color("destructive"),
    success:color("success"),warning:color("warning"),
    shadow:`0 1px 3px ${shadow("1a")}, 0 1px 2px ${shadow("0f")}`,
    focusShadow:`0 0 0 3px ${color("ring").slice(0,7)}40`,
    floatShadow:`0 4px 6px -1px ${shadow("1a")}, 0 2px 4px -2px ${shadow("1a")}`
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
