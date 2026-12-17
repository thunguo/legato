import { LayoutAnimation, type ViewRef, View, Text, Image, colorScheme, computed, context, reduceMotion, type KeyEvent, type PressEvent } from "nsh";
import { Tooltip } from "nsh/base";
import { icons, type IconName } from "./icons";

export const dark = () => colorScheme() === "dark";
export const theme = computed(()=> dark() ? {
  danger:"#ff888d",pressed:"#ffffff1c",
  ink:"#f4f4f6", copy:"#dedee2", muted:"#b1b4c0", line:"#ffffff13", border:"#ffffff24",
  paper:"#1b1c20", raised:"#26272c", fill:"#2a2a2e", hover:"#ffffff0f", selected:"#ffffff17",
  blue:"#95b8ff", faint:"#283552", orange:"#ffb87a", green:"#64d09a", side:"#22242bdf",
  focus:"linear-gradient(110deg, #796bb6, #4f678c 65%, #428499)", shadow:"0 6px 22px #00000025",
} : {
  danger:"#bd3d45",pressed:"#15162718",
  ink:"#1b1c20",copy:"#38383c",muted:"#626773",line:"#10102310",border:"#10102320",
  paper:"#ffffff",raised:"#ffffff",fill:"#f4f4f6",hover:"#1f20250c",selected:"#ffffffc9",
  blue:"#3158cd",faint:"#eaf0ff",orange:"#a45411",green:"#157853",side:"#eef1f7db",
  focus:"linear-gradient(110deg, #cfc5fc, #c7d6ff 65%, #9dd7e5)",shadow:"0 2px 5px #15264b0a, 0 10px 26px #1623520b",
});
export const flyout=(width=292)=>({
  padding:6,borderRadius:16,width,borderColor:theme().border,borderWidth:1,backgroundColor:theme().raised,
  boxShadow:"0 6px 32px #0000001f, 0 2px 5px #0000000d"
});
export const row = {flexDirection:"row",alignItems:"center"} as const;
export const center = {alignItems:"center",justifyContent:"center"} as const;
export const column = {width:"100%",maxWidth:692,alignSelf:"center"} as const;
export const card = () => ({backgroundColor:theme().raised,borderColor:theme().border,borderWidth:1,borderRadius:16,padding:16,gap:12});
export const text = (size=13,weight=400,color=theme().ink) => ({fontSize:size,fontWeight:weight,color});
export const muted = (size=12,weight=400) => text(size,weight,theme().muted);

const marks:Record<string,string>={pi:"π"};
export function Icon(p:{name:string;size?:number;color?:string}) {
  const brand=()=>["codex","claude","deepseek","antigravity"].includes(p.name);
  const size=()=>p.size??16;
  return <If when={marks[p.name]} else={<Image src={p.name==="dsh"?icons.deepseek:Object.prototype.hasOwnProperty.call(icons,p.name)?icons[p.name as IconName]:p.name==="auto"?icons.git_branch:icons.layers} fadeDuration={0}
    style={{width:p.size??16,height:p.size??16,flexShrink:0,objectFit:"contain",
      tintColor:brand()||p.name==="dsh"?undefined:["kimi","opencode"].includes(p.name)?theme().ink:p.color??theme().muted}}/>}>
    <View style={{...center,width:size(),height:size(),borderRadius:size()*0.28,borderWidth:1,borderColor:theme().border,backgroundColor:theme().fill}}>
      <Text style={text(Math.round(size()*0.66),650,p.color??theme().copy)}>{marks[p.name]}</Text>
    </View>
  </If>;
}
// A host may opt out of movement, but cannot override the system preference.
export const QuietMotion=context(false);
export const quiet=()=>reduceMotion()||QuietMotion();
export const motion=(ms:number,property="backgroundColor")=>({
  transitionDuration:quiet()?0:ms,transitionProperty:property,
  transitionTimingFunction:"cubic-bezier(.23,1,.32,1)" as const
});
// Removal is immediate for input and focus. Only the outgoing pixels fade.
export function fadeOut(ms=95){
  if(!quiet())LayoutAnimation.configureNext({duration:ms,delete:{type:"easeOut",property:"opacity"}});
}
// Move a specific frame without animating the streaming list in the same commit.
export function reflow(ref:ViewRef|undefined,duration=160){
  if(!quiet())ref?.animateLayout({type:"bezier",duration,bezier:[.23,1,.32,1]});
}
export const ring=(inside=false)=>({outlineColor:theme().blue,outlineWidth:2,outlineOffset:inside?-2:2});
export const fieldFocus=()=>({outlineColor:theme().blue,outlineWidth:1.5,outlineOffset:0});
export function Hint(p:{label:string;shortcut?:string}){
  return <Tooltip delay={450} margin={12} offset={6}
    style={{...row,gap:10,maxWidth:320,paddingHorizontal:10,paddingVertical:6,borderRadius:8,
      backgroundColor:dark()?"#41424a":"#24252b",boxShadow:"0 3px 10px #00000021",...motion(110,"opacity")}}
    startingStyle={{opacity:0}} endingStyle={{opacity:0,...motion(80,"opacity")}}>
    <Text style={{...text(12,470,"#ffffff"),flexShrink:1}}>{p.label}</Text>
    <If when={p.shortcut}><Text style={text(12,450,"#d1d3de")}>{p.shortcut}</Text></If>
  </Tooltip>;
}

// A single press cannot submit and then cancel when a running job replaces the action.
export function singleAction(run:()=>void){
  return {
    captureKeys:["enter","space"],
    onKeyDown:(e:KeyEvent)=>{
      if(e.defaultPrevented&&!e.repeat&&(e.key==="Enter"||e.key===" "))run();
    },
    onPress:(e:PressEvent)=>{if(e.clickCount<=1)run()}
  };
}
type Action={id?:string;label:string;action:()=>void;disabled?:boolean;busy?:boolean;reason?:string;shortcut?:string};
export function IconButton(p:Action & {icon:IconName;size?:number;color?:string;confirmed?:boolean}) {
  const off=()=>!!(p.disabled||p.busy);
  return <View testID={p.id} role="button" accessibilityLabel={p.label}
    accessibilityHint={p.reason||p.shortcut} disabled={off()} accessibilityState={{busy:p.busy}}
    tooltip={<Hint label={p.reason||p.label} shortcut={p.shortcut}/>} onPress={()=>{if(!off())p.action()}}
    style={{...center,width:30,height:30,borderRadius:9,opacity:off()?0.52:1,backgroundColor:p.confirmed?theme().green+"16":"transparent",transform:[{scale:p.confirmed&&!quiet()?1.04:1}],...motion(100,"backgroundColor, transform")}}
    focusVisibleStyle={ring()} hoverStyle={{backgroundColor:theme().hover}}
    activeStyle={{backgroundColor:theme().pressed,transform:[{scale:quiet()?1:0.98}],...motion(55,"backgroundColor, transform")}}>
      <Icon name={p.busy?"clock_3":p.icon} size={p.size??16} color={p.color}/>
    </View>;
}
export function Button(p:Action & {icon?:string;primary?:boolean;danger?:boolean}) {
  const off=()=>!!(p.disabled||p.busy);
  const ink=()=>p.primary?"#ffffff":p.danger?theme().danger:theme().copy;
  return <View role="button" testID={p.id} disabled={off()} accessibilityLabel={p.label}
    accessibilityHint={p.reason||p.shortcut} accessibilityState={{busy:p.busy}}
    tooltip={p.reason||p.shortcut?<Hint label={p.reason||p.label} shortcut={p.shortcut}/>:undefined}
    onPress={()=>{if(!off())p.action()}}
    style={{...row,...center,gap:6,paddingHorizontal:11,height:30,borderRadius:9,borderWidth:1,
      borderColor:p.primary?"#14295e2a":theme().line,backgroundColor:p.primary?(p.danger?"#b83240":"#3158cd"):theme().fill,
      opacity:p.disabled?0.48:p.busy?0.78:1,boxShadow:p.primary&&!off()?"0 1px 2px #13286824":"none",...motion(100)}}
    focusVisibleStyle={ring()}
    hoverStyle={{backgroundColor:p.primary?(p.danger?"#a62632":"#284fc1"):(dark()?"#34353b":"#ebedf2")}}
    activeStyle={{backgroundColor:p.primary?(p.danger?"#98232e":"#2345a8"):(dark()?"#3c3d45":"#e1e3ea"),...motion(55)}}>
    <If when={p.icon}><Icon name={p.busy?"clock_3":p.icon!} size={14} color={ink()}/></If>
    <Text style={{...text(13,500,ink()),numberOfLines:1}}>{p.label}</Text>
  </View>;
}
export function Empty(p:{icon:IconName;title:string;detail:string}) {
  return <View style={{...center,flex:1,gap:8,paddingHorizontal:28,paddingBottom:52}}>
    <Icon name={p.icon} color={theme().muted} size={30}/>
    <Text style={{...text(16,600),marginTop:6}}>{p.title}</Text>
    <Text style={{...muted(13),textAlign:"center"}}>{p.detail}</Text>
  </View>;
}

