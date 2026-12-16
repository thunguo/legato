import { View, Scroll, Text, Overlay, signal, computed, keymap, cleanup, windowSize, type ViewRef } from "nsh";
import { Icon, flyout, muted, row, text, theme as t } from "./common";

export function menuTrigger(){
  const open=signal(false);
  let anchor!:ViewRef;
  return {
    ref:(v:ViewRef)=>{anchor=v},anchor:()=>anchor,open,
    toggle:()=>open.update(v=>!v),close:()=>open.set(false)
  };
}

export type MenuRow={
  id:string; label:string; icon?:string; hint?:string; tooltip?:string;
  selected?:boolean; disabled?:boolean; divider?:boolean; action?:()=>void;
};
type Props={
  trigger:ReturnType<typeof menuTrigger>; title?:string; items:MenuRow[]; footer?:MenuRow;
  width:number; placement?:"top"|"bottom"; align?:"start"|"end";
};
const rowHeight=35;
export function NavigationMenu(p:Props){
  const {trigger}=p;
  const active=signal("");
  const refs=new Map<string,ViewRef>();
  const choices=computed(()=>(p.footer?[...p.items,p.footer]:p.items).filter(v=>!v.disabled&&v.action));
  const height=computed(()=>Math.min(560,windowSize().height-(p.footer?195:90),
    p.items.reduce((n,item)=>n+rowHeight+(item.divider?11:0),0)));

  function press(item?:MenuRow){
    if(!item?.action||item.disabled)return;
    trigger.close();
    item.action();
  }
  function focus(item:MenuRow){
    active.set(item.id);
    const node=refs.get(item.id);
    node?.focus();
    node?.reveal({vertical:"nearest",animated:false});
  }
  // Do not override a key press that arrived during the opening frame.
  const frame=requestAnimationFrame(()=>{
    const current=choices().find(v=>v.selected);
    if(current)focus(current);
  });
  cleanup(()=>cancelAnimationFrame(frame));
  function move(step:number){
    cancelAnimationFrame(frame);
    const rows=choices();
    if(!rows.length)return;
    const index=rows.findIndex(v=>active()?v.id===active():v.selected);
    const next=rows[index<0?(step>0?0:rows.length-1):(index+step+rows.length)%rows.length];
    focus(next);
  }
  function cancel(){trigger.close();trigger.anchor().focus()}
  // Bind only while this overlay is mounted, even when the composer had focus.
  keymap.bind({
    up:()=>move(-1),down:()=>move(1),
    enter:()=>press(choices().find(v=>active()?v.id===active():v.selected))
  },{when:"always",forFocus:true});

  function Item(q:{item:MenuRow}){
    const current=()=>active()===q.item.id;
    return <View role={q.item.action?"button":undefined} testID={q.item.id}
      ref={v=>refs.set(q.item.id,v)} disabled={q.item.disabled||!q.item.action}
      accessibilityLabel={[q.item.label,q.item.hint].filter(Boolean).join(" · ")}
      accessibilityState={{selected:q.item.selected}} tooltip={q.item.tooltip}
      onFocus={()=>active.set(q.item.id)} onPress={()=>press(q.item)}
      style={{...row,height:rowHeight,gap:9,paddingHorizontal:10,borderRadius:9,
        backgroundColor:current()?t().faint:q.item.selected?t().fill:"transparent",opacity:q.item.disabled?0.48:1}}
      hoverStyle={{backgroundColor:q.item.action?t().hover:"transparent"}}>
      <If when={q.item.icon}><Icon name={q.item.icon!} size={15} color={q.item.selected?t().blue:t().muted}/></If>
      <Text style={{...text(13,q.item.selected?550:450),flex:1,numberOfLines:1}}>{q.item.label}</Text>
      <If when={q.item.hint}><Text style={{...muted(12),maxWidth:100,numberOfLines:1}}>{q.item.hint}</Text></If>
      <If when={q.item.selected}><Icon name="check" color={t().blue} size={16}/></If>
    </View>;
  }
  function Divider(){return <View style={{height:1,marginVertical:5,marginHorizontal:7,backgroundColor:t().line}}/>}
  return <Overlay anchor={trigger.anchor()} align={p.align||"start"} placement={p.placement||"bottom"}
    offset={5} margin={10} style={flyout(p.width)} onCancel={cancel} onPressOutside={trigger.close}>
    <If when={p.title}><View style={{...row,paddingHorizontal:10,height:29}}>
      <Text style={{...muted(12,520),numberOfLines:1,flex:1}}>{p.title}</Text>
    </View></If>
    <Scroll style={{height:height()}}>
      <Each of={p.items} key={item=>item.id}>{item=>
        <View>
          <If when={item().divider}><Divider/></If>
          <Item item={item()}/>
        </View>
      }</Each>
    </Scroll>
    <If when={p.footer}>{item=><View><Divider/><Item item={item()}/></View>}</If>
  </Overlay>;
}
