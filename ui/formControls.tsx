import {design,inputStyle} from "./design";
import {View,Text} from "nsh";
import {theme as t,motion,ring,row,text} from "./common";

// Keep the controller, IME and submit policy on the native Input.
export function formField(height=34, multiline=false) {
  return {...inputStyle(height),borderWidth:1,borderColor:t().border,
    backgroundColor:t().paper,paddingVertical:multiline?design.space.row:0,
    lineHeight:20,...motion(design.motion.hover,"borderColor, backgroundColor")};
}

export const inlineField=(height=32)=>({
  ...inputStyle(height),flex:1,minWidth:0,...motion(design.motion.hover)
});

export const searchText=(height:number,size:number=design.type.body)=>({
  ...inlineField(height),paddingHorizontal:0,borderWidth:0,backgroundColor:"transparent",fontSize:size
});

// Secondary commands and mutually selectable choices share focus and press feedback.
// Accent is an action emphasis. Only "on" represents a selected value.
export function QuietButton(p:{label:string;action:()=>void;id?:string;on?:boolean;accent?:boolean;compact?:boolean}){
  const fill=()=>p.on?t().faint:"transparent";
  return <View testID={p.id} role="button" accessibilityLabel={p.label}
    accessibilityState={{selected:p.on}} focusVisibleStyle={ring(true)}
    onPress={()=>p.action()} tooltip={p.label.length>22?p.label:undefined}
    style={{...row,justifyContent:"center",maxWidth:"100%",paddingHorizontal:p.compact?6:design.space.row,
      minHeight:p.compact?26:design.control,borderRadius:design.radius.button,
      backgroundColor:fill(),...motion(design.motion.hover)}}
    hoverStyle={{backgroundColor:p.on?t().faint:t().hover}}
    activeStyle={{backgroundColor:t().pressed,...motion(design.motion.press)}}>
      <Text style={{...text(p.compact?design.type.detail:design.type.body,p.on?560:480,
        p.on||p.accent?t().blue:p.compact?t().muted:t().copy),flexShrink:1,numberOfLines:2}}>{p.label}</Text>
  </View>;
}
