import {colorScheme, computed} from "nsh";
import {radii, motion} from "./designme";

// One native appearance. Keep the dense controls quicker than full sheets.
const studio=radii("studio"),soft=radii("soft"),pace=motion("studio");
export const design={
  reading:692, control:30,
  space:{inline:4,tight:6,row:8,block:12,panel:16,section:24},
  radius:{button:9,field:studio.field,inner:studio.inner,sheet:studio.box,composer:studio.lg,tag:soft.tag},
  type:{caption:11,detail:12,body:13,message:15,input:16,heading:21},
  motion:{press:pace.press,hover:100,reveal:150,sheet:pace.glide,ease:pace.ease}
} as const;
export const dark=()=>colorScheme()==="dark";
export const theme=computed(()=>dark()?{
  danger:"#ff9299",pressed:"#ffffff1c",action:"#365ed4",
  ink:"#f4f4f6",copy:"#dedee2",muted:"#b1b4c0",line:"#ffffff15",border:"#ffffff25",
  paper:"#1b1c20",raised:"#26272c",fill:"#2b2c32",hover:"#ffffff0f",selected:"#ffffff17",
  blue:"#99bcff",faint:"#283552",orange:"#ffc183",green:"#71d7ac",side:"#22242bdf",
  focus:"linear-gradient(110deg, #8474c6, #506eb4 65%, #428499)",
  shadow:"0 4px 18px #00000024",focusShadow:"0 0 0 2px #788aff0e, 0 6px 22px #00000028",
  floatShadow:"0 9px 32px #00000040, 0 2px 6px #00000022"
}:{
  danger:"#b13044",pressed:"#15162718",action:"#3158cd",
  ink:"#1b1c20",copy:"#38383c",muted:"#616570",line:"#10102312",border:"#10102324",
  paper:"#ffffff",raised:"#ffffff",fill:"#f3f4f7",hover:"#1f20250c",selected:"#ffffffc9",
  blue:"#3158cd",faint:"#eaf0ff",orange:"#914809",green:"#137451",side:"#eef1f7db",
  focus:"linear-gradient(110deg, #b2a4ea, #92b2f2 65%, #78c9d1)",
  shadow:"0 1px 4px #15264b0a, 0 8px 21px #16235209",
  focusShadow:"0 0 0 2px #6889ee0d, 0 8px 26px #263f8710",
  floatShadow:"0 7px 30px #16213d1c, 0 2px 5px #16213d0c"
});
export const inputStyle=(height=32)=>({
  height,borderRadius:design.radius.field,paddingHorizontal:10,backgroundColor:theme().fill,
  color:theme().ink,placeholderColor:theme().muted,caretColor:theme().blue,fontSize:design.type.body
});
export const panelStyle=()=>({
  borderRadius:design.radius.sheet,padding:design.space.block,gap:design.space.row,
  backgroundColor:theme().raised,borderWidth:1,borderColor:theme().line
});
export const menuRow={height:design.control,paddingHorizontal:8,borderRadius:design.radius.tag,gap:7};
export const composerBody=()=>({backgroundColor:theme().raised,borderRadius:design.radius.composer-1,padding:13,gap:9});


export const codeMetrics={fontFamily:"Menlo",fontSize:12,lineHeight:21} as const;
