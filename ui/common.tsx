import { View, Text, Image, colorScheme, computed } from "nsh";
import { icons, type IconName } from "./icons";

export const dark = () => colorScheme() === "dark";
export const theme = computed(()=> dark() ? {
  ink:"#f4f4f6", copy:"#dedee2", muted:"#b1b4c0", line:"#ffffff13", border:"#ffffff24",
  paper:"#1b1c20", raised:"#26272c", fill:"#2a2a2e", hover:"#ffffff0f", selected:"#ffffff17",
  blue:"#95b8ff", faint:"#283552", orange:"#ffb87a", green:"#64d09a", side:"#22242bdf",
  focus:"linear-gradient(110deg, #796bb6, #4f678c 65%, #428499)", shadow:"0 6px 22px #00000025",
} : {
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
export function IconButton(p:{id?:string;icon:IconName;label:string;action:()=>void;size?:number;color?:string}) {
  return <View testID={p.id} role="button" accessibilityLabel={p.label} tooltip={p.label} onPress={()=>p.action()}
    style={{...center,width:30,height:30,borderRadius:9}} hoverStyle={{backgroundColor:theme().hover}}
    activeStyle={{backgroundColor:theme().line}}>
      <Icon name={p.icon} size={p.size??16} color={p.color}/>
    </View>;
}
export function Button(p:{id?:string;label:string;icon?:string;primary?:boolean;disabled?:boolean;action:()=>void}) {
  return <View role="button" testID={p.id} disabled={p.disabled} accessibilityLabel={p.label} onPress={()=>p.action()}
    style={{...row,...center,gap:6,paddingHorizontal:12,height:30,borderRadius:9,
      backgroundColor:p.primary?"#3158cd":theme().fill,opacity:p.disabled?0.45:1}}
    hoverStyle={{backgroundColor:p.primary?"#2e52cb":theme().line}}>
    <If when={p.icon}><Icon name={p.icon!} size={14} color={p.primary?"#ffffff":theme().copy}/></If>
    <Text style={text(13,500,p.primary?"#ffffff":theme().copy)}>{p.label}</Text>
  </View>;
}
export function Empty(p:{icon:IconName;title:string;detail:string}) {
  return <View style={{...center,flex:1,gap:8,paddingHorizontal:28,paddingBottom:52}}>
    <Icon name={p.icon} color={theme().muted} size={30}/>
    <Text style={{...text(16,600),marginTop:6}}>{p.title}</Text>
    <Text style={{...muted(13),textAlign:"center"}}>{p.detail}</Text>
  </View>;
}

