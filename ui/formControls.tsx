import {Text} from "nsh";
import { design, inputStyle } from "./design";
import { Button, Field, FieldLabel, Input, Textarea } from "nsh-longbridge";

// Inputs own their chrome and focus ring. Forms only constrain the layout.
export const formField=(height=32,multiline=false)=>({height:multiline?height:Math.max(32,height)});
export const inlineField=(height=32)=>({...inputStyle(height),flex:1,minWidth:0});

export const searchText=(height:number,size:number=design.type.body)=>({
  ...inlineField(height),paddingHorizontal:0,borderWidth:0,backgroundColor:"transparent",fontSize:size
});

// Secondary commands and mutually selectable choices share focus and press feedback.
// Accent is an action emphasis. Only "on" represents a selected value.
export function QuietButton(p:{label:string;action:()=>void;id?:string;on?:boolean;accent?:boolean;primary?:boolean;compact?:boolean;disabled?:boolean}){
  return <Button testID={p.id} size={p.compact?"xs":"sm"} variant={p.on?"secondary":p.primary?"default":p.accent?"outline":"ghost"}
    selected={p.on} disabled={p.disabled} accessibilityLabel={p.label} onPress={()=>p.action()} style={{maxWidth:"100%"}}>{p.label}</Button>;
}

// A form entry owns the visible label, accessible name and keyboard policy.
// Inline rows give their remaining width to the editor, never to the submit button.
export function FormEntry(p:{
  id?:string;label?:string;placeholder:string;value:string;height?:number;
  inline?:boolean;blur?:boolean;change:(value:string)=>void;submit?:()=>void
}){
  const name=()=>p.label||p.placeholder;
  return <Field style={p.inline?{flex:1,minWidth:0}:undefined}>
    <If when={p.label}><FieldLabel><Text>{p.label}</Text></FieldLabel></If>
    <If when={!!p.height} else={
      <Input cleanable={false} testID={p.id} accessibilityLabel={name()} value={p.value}
        placeholder={p.placeholder} submitBehavior={p.blur?"blurAndSubmit":"submit"}
        onChange={e=>p.change(e.value)} onSubmit={()=>p.submit?.()}/>
    }>
      <Textarea testID={p.id} accessibilityLabel={name()} value={p.value} placeholder={p.placeholder}
        submitBehavior="newline" style={{height:p.height}} onChange={e=>p.change(e.value)}/>
    </If>
  </Field>;
}
