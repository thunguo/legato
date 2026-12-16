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
  stay?:boolean;selected?:boolean; disabled?:boolean; divider?:boolean; action?:()=>void;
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
    if(!item.stay)trigger.close();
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
      onPress={()=>press(q.item)}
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

type Option={label:string;hint?:string;checked?:boolean;onSelect:()=>void;tooltip?:string};
type SelectorProps={
  id:string;label:string;options:()=>Option[];icon?:string;title?:string;plain?:boolean;wide?:boolean;
  width?:number;empty?:()=>void;
};
export function Selector(p:SelectorProps){
  const trigger=menuTrigger(),options=signal<Option[]>([]),page=signal(0);
  const size=36;
  function toggle(){
    if(trigger.open()){trigger.close();return}
    const list=p.options();
    if(!list.length){p.empty?.();return}
    page.set(Math.max(0,Math.floor(list.findIndex(v=>v.checked)/size)));
    options.set(list);trigger.toggle();
  }
  function rows():MenuRow[]{
    const base=page()*size,list=options();
    const entries:MenuRow[]=list.slice(base,base+size).map((item,i)=>({
      id:p.id+"-option-"+(base+i),label:item.label,hint:item.hint,tooltip:item.tooltip||item.label,selected:item.checked,action:item.onSelect
    }));
    if(base>0)entries.unshift({id:p.id+"-prev",label:"上一页",icon:"chevron_left",stay:true,action:()=>page.update(v=>v-1)});
    if(base+size<list.length)entries.push({id:p.id+"-next",label:"下一页",icon:"chevron_right",stay:true,action:()=>page.update(v=>v+1)});
    return entries;
  }
  return <View ref={trigger.ref} role="button" testID={p.id} accessibilityLabel={p.label} accessibilityState={{expanded:trigger.open()}}
    style={{...row,flexShrink:1,flex:p.wide?1:undefined,height:30,paddingHorizontal:p.plain?5:10,borderRadius:9,gap:6,
      backgroundColor:trigger.open()?t().faint:p.plain?"transparent":t().fill}} onPress={toggle} hoverStyle={{backgroundColor:t().hover}}>
    <If when={p.icon}><Icon name={p.icon!} size={14}/></If>
    <Text style={{...text(13,500),flexShrink:1,numberOfLines:1}}>{p.label}</Text>
    <Icon name="chevron_down" size={12}/>
    <If when={trigger.open()}><Each of={[page()]} key={v=>v}>{_=>
      <NavigationMenu trigger={trigger} title={p.title} width={Math.min(p.width||258,windowSize().width-30)} items={rows()}/>
    }</Each></If>
  </View>
}
export function projectOptions(paths:string[],selected:string,choose:(p:string)=>void):Option[]{
  const name=(path:string)=>path.split("/").filter(Boolean).at(-1)||path;
  return paths.map(path=>({label:name(path),tooltip:path,checked:path===selected,
    hint:paths.some(p=>p!==path&&name(p)===name(path))?name(path.slice(0,-name(path).length)):undefined,
    onSelect:()=>choose(path)}));
}
