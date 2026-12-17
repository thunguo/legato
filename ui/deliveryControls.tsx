import {View,Text} from "nsh";
import {Icon,row,ring,motion,text,muted,theme as t} from "./common";
export const field=()=>({...text(13),...motion(105),caretColor:t().blue,placeholderColor:t().muted,backgroundColor:t().fill,borderRadius:9,padding:9});
export function Option(p:{label:string;action:()=>void;active?:boolean;hint?:string;id?:string}){
 return <View role="button" testID={p.id} accessibilityState={{selected:p.active}} focusVisibleStyle={ring(true)} onPress={()=>p.action()} style={{...row,...motion(90),gap:8,padding:10,borderRadius:9,backgroundColor:p.active?t().faint:"transparent"}} hoverStyle={{backgroundColor:t().hover}}>
  <Text style={{...text(13,p.active?550:450,p.active?t().blue:t().copy),flex:1,numberOfLines:2}}>{p.label}</Text>
  <If when={p.hint}><Text style={muted(11,500)}>{p.hint}</Text></If>
  <Icon name={p.active?"check":"chevron_right"} size={13} color={p.active?t().blue:t().muted}/>
 </View>
}
export function Note(p:{body:string;mono?:boolean}){
 return <View selectable><Text style={{...text(12,400,t().copy),fontFamily:p.mono?"Menlo":undefined,lineHeight:19}}>{p.body}</Text></View>
}
