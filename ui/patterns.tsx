import {View,Text,Scroll} from "nsh";
import {row,ring,motion,text,muted,Icon,theme as t,design} from "./common";

export function OptionRow(p:{id?:string;label:string;detail?:string;on:boolean;disabled?:boolean;choose:()=>void}){
 return <View testID={p.id} role="button" focusVisibleStyle={ring(true)} disabled={!!p.disabled}
   accessibilityLabel={p.label} accessibilityHint={p.detail} accessibilityState={{selected:p.on}}
   onPress={()=>{if(!p.disabled)p.choose()}}
   style={{...row,gap:10,borderRadius:design.radius.field,paddingHorizontal:12,paddingVertical:10,borderWidth:1,
     ...motion(design.motion.hover,"backgroundColor, borderColor"),opacity:p.disabled ? 0.65 : 1,
     borderColor:p.on?t().blue+"77":t().line,backgroundColor:p.on?t().faint:t().fill}}
   hoverStyle={{backgroundColor:p.on?t().faint:t().hover,borderColor:p.on?t().blue:t().border}}>
   <View style={{flex:1,gap:4}}>
     <Text style={{...text(13,550,p.on?t().blue:t().ink),lineHeight:18}}>{p.label}</Text>
     <If when={p.detail}><Text style={{...muted(12),lineHeight:17}}>{p.detail}</Text></If>
   </View>
   <View style={{width:16}}><If when={p.on}><Icon name="check" color={t().blue}/></If></View>
 </View>;
}

export function Identity(p:{icon:string;title:string;state:string;label:string;accepted?:boolean}){
 const tone=()=>p.accepted?t().green:p.state==="failed"?t().danger:p.state==="waiting"?t().orange:p.state==="running"?t().blue:t().muted;
 return <View style={{...row,gap:7}}>
   <Icon name={p.icon} size={18}/>
   <Text style={{...text(13,580),flex:1,numberOfLines:1}}>{p.title}</Text>
   <View style={{...row,gap:4,paddingHorizontal:6,paddingVertical:3,borderRadius:design.radius.tag,backgroundColor:tone()+"12"}}>
    <Icon name={p.accepted||p.state==="done"?"check":p.state==="failed"?"circle_alert":p.state==="running"?"activity":"clock_3"} size={12} color={tone()}/>
    <Text style={text(11,510,tone())}>{p.label}</Text>
   </View>
 </View>;
}

export function NodeFace(p:{title:string;icon:string;agent:string;status:string;condition:string;color:string;zoom:number}){
 return <>
   <View style={{...row,gap:5*p.zoom}}>
    <Icon name={p.icon} size={16*p.zoom}/>
    <Text style={{...text(13*p.zoom,600),flex:1,numberOfLines:1}}>{p.title}</Text>
   </View>
   <Text style={{...muted(11*p.zoom),numberOfLines:1}}>{p.agent}</Text>
   <View style={{...row,gap:5*p.zoom}}>
    <View style={{width:6*p.zoom,height:6*p.zoom,borderRadius:4*p.zoom,backgroundColor:p.color}}/>
    <Text style={{...text(11*p.zoom,530,p.color),flex:1,numberOfLines:1}}>{p.status}</Text>
    <Text style={muted(10*p.zoom)}>{p.condition}</Text>
   </View>
 </>;
}
export function SwitchRow(p:{id:string;label:string;on:boolean;action:()=>void}){
 return <View focusVisibleStyle={ring(true)} role="button" testID={p.id} accessibilityLabel={p.label}
  accessibilityState={{selected:p.on}} style={{...row,gap:9,minHeight:design.control,paddingHorizontal:2}} onPress={()=>p.action()}>
  <View style={{width:32,height:19,borderRadius:10,padding:2,backgroundColor:p.on?t().action:t().border,...motion(115)}}>
    <View style={{width:15,height:15,borderRadius:9,backgroundColor:"#fff",transform:[{translateX:p.on?13:0}],...motion(135,"transform")}}/>
  </View>
  <Text style={{...text(13,450),flexShrink:1}}>{p.label}</Text>
 </View>;
}

export function Transcript(p:{value:string}){
 return <Scroll style={{maxHeight:242,borderRadius:design.radius.field,backgroundColor:t().paper,borderWidth:1,borderColor:t().line}} contentStyle={{padding:11}}>
   <View selectable><Text style={{...text(12,400,t().copy),fontFamily:"Menlo",lineHeight:19}}>{p.value}</Text></View>
 </Scroll>;
}
