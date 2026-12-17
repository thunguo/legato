import { actionLayout } from "./design";
import { Button as ActionButton } from "nsh-longbridge";
import { formField } from "./formControls";
import { View, Text } from "nsh";
import { Icon, row, text, muted, theme as t } from "./common";
export const field=(height=34)=>formField(height,height>34);
export function Option(p:{label:string;action:()=>void;active?:boolean;hint?:string;id?:string}){
 return <ActionButton variant="ghost" size="sm" testID={p.id} onPress={()=>p.action()} selected={p.active}
      style={[actionLayout.row, {...row,gap:8,padding:10,backgroundColor:p.active?t().faint:"transparent"}]}>
  <Text style={{...text(13,p.active?550:450,p.active?t().primary:t().copy),flex:1,numberOfLines:2}}>{p.label}</Text>
  <If when={p.hint}><Text style={muted(11,500)}>{p.hint}</Text></If>
  <Icon name={p.active?"check":"chevron_right"} size={13} color={p.active?t().primary:t().muted}/>
 </ActionButton>
}
export function Note(p:{body:string;mono?:boolean}){
 return <View selectable><Text style={{...text(12,400,t().copy),fontFamily:p.mono?"Menlo":undefined,lineHeight:19}}>{p.body}</Text></View>
}
