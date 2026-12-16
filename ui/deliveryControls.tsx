import {View,Text} from "nsh";
import {Icon,row,text,muted,theme as t} from "./common";
export const field=()=>({...text(13),backgroundColor:t().fill,borderRadius:8,padding:9});
export function Option(p:{label:string;action:()=>void;active?:boolean;hint?:string;id?:string}){
 return <View role="button" testID={p.id} onPress={()=>p.action()} style={{...row,gap:7,padding:9,borderRadius:8,backgroundColor:p.active?t().faint:"transparent"}} hoverStyle={{backgroundColor:t().hover}}>
  <Text style={{...text(13,p.active?550:450,p.active?t().blue:t().copy),flex:1,numberOfLines:2}}>{p.label}</Text>
  <If when={p.hint}><Text style={muted(11,500)}>{p.hint}</Text></If>
  <Icon name={p.active?"check":"chevron_right"} size={13} color={p.active?t().blue:t().muted}/>
 </View>
}
export function Note(p:{body:string;mono?:boolean}){
 return <View selectable><Text style={{...text(12,400,t().copy),fontFamily:p.mono?"Menlo":undefined,lineHeight:19}}>{p.body}</Text></View>
}
