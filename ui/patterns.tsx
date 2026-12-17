import { radii, actionLayout } from "./design";
import { Button as ActionButton, Switch, Badge } from "nsh-longbridge";

import { View, Text, Scroll } from "nsh";
import { row, motion, text, muted, Icon, theme as t, design } from "./common";

export function OptionRow(p:{id?:string;label:string;detail?:string;on:boolean;disabled?:boolean;choose:()=>void}){
 return <ActionButton variant="ghost" size="sm" testID={p.id} disabled={!!p.disabled} accessibilityLabel={p.label} accessibilityHint={p.detail} onPress={()=>{if(!p.disabled)p.choose()}} selected={p.on}
      style={[actionLayout.row, {...row,gap:10,borderRadius:design.radius.field,paddingHorizontal:12,paddingVertical:10,borderWidth:1,
     ...motion(design.motion.hover,"backgroundColor, borderColor"),opacity:p.disabled ? 0.65 : 1,
     borderColor:p.on?t().primary+"77":t().line,backgroundColor:p.on?t().faint:t().fill}]}>
   <View style={{flex:1,gap:4}}>
     <Text style={{...text(13,550,p.on?t().primary:t().ink),lineHeight:18}}>{p.label}</Text>
     <If when={p.detail}><Text style={{...muted(12),lineHeight:17}}>{p.detail}</Text></If>
   </View>
   <View style={{width:16}}><If when={p.on}><Icon name="check" color={t().primary}/></If></View>
 </ActionButton>;
}

export function Identity(p:{icon:string;title:string;state:string;label:string;accepted?:boolean}){
 return <View style={{...row,gap:7}}>
   <Icon name={p.icon} size={18}/>
   <Text style={{...text(13,580),flex:1,numberOfLines:1}}>{p.title}</Text>
   <Badge variant={p.accepted?"success":p.state==="failed"?"destructive":p.state==="waiting"?"warning":"secondary"}>{p.label}</Badge>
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
    <View style={{width:6*p.zoom,height:6*p.zoom,borderRadius:radii.round,backgroundColor:p.color}}/>
    <Text style={{...text(11*p.zoom,530,p.color),flex:1,numberOfLines:1}}>{p.status}</Text>
    <Text style={muted(10*p.zoom)}>{p.condition}</Text>
   </View>
 </>;
}
export function SwitchRow(p:{id:string;label:string;on:boolean;action:()=>void}){
 return <Switch testID={p.id} checked={p.on} accessibilityLabel={p.label} onChange={()=>p.action()}>{p.label}</Switch>;
}

export function Transcript(p:{value:string}){
 return <Scroll style={{maxHeight:242,borderRadius:design.radius.field,backgroundColor:t().paper,borderWidth:1,borderColor:t().line}} contentStyle={{padding:11}}>
   <View selectable><Text style={{...text(12,400,t().copy),fontFamily:"Menlo",lineHeight:19}}>{p.value}</Text></View>
 </Scroll>;
}
