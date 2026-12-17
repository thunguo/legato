import { radii, actionLayout } from "./design";
import { Button as ActionButton, Separator, Select, Button, DropdownMenu, DropdownMenuLabel, DropdownMenuItem, DropdownMenuShortcut } from "nsh-longbridge";

import { View, Scroll, Text, Overlay, signal, computed, keymap, cleanup, windowSize, type ScrollRef, type ViewRef } from "nsh";
import { fadeOut, Icon, Hint, flyout, muted, row, center, motion, quiet, text, theme as t, singleLine } from "./common";

export function menuTrigger(){
  const open=signal(false);
  let anchor!:ViewRef;
  return {
    ref:(v:ViewRef)=>{anchor=v},anchor:()=>anchor,open,
    toggle:()=>{if(open())fadeOut();open.update(v=>!v)},close:()=>{if(open())fadeOut();open.set(false)}
  };
}

export type MenuRow={
  id:string; label:string; icon?:string; hint?:string; tooltip?:string;
  detail?:string; children?:MenuRow[]; stay?:boolean;selected?:boolean; disabled?:boolean; divider?:boolean; action?:()=>void;
};
type Props={
  trigger:ReturnType<typeof menuTrigger>; title?:string; items:MenuRow[]; footer?:MenuRow;
  width:number; placement?:"top"|"bottom"; align?:"start"|"end";
};
type Page={row:MenuRow;offset:number};
const enabled=(v:MenuRow)=>!v.disabled&&!!(v.action||v.children);
const rowHeight=(v:MenuRow)=>v.detail?52:36;

export function NavigationMenu(p:Props){
  const {trigger}=p;
  const keyboard=signal(false),active=signal(""),firstResponder=signal(""), path=signal<Page[]>([]),hot=signal(""),slide=signal(false);
  const refs=new Map<string,ViewRef>();
  const current=()=>path().at(-1)?.row;
  const items=computed(()=>current()?.children??p.items);
  const footer=()=>current()?undefined:p.footer;
  const choices=computed(()=>[...items(),...(footer()?[footer()!]:[])].filter(enabled));
  const width=()=>Math.min(p.width,windowSize().width-24);
  const available=signal(Infinity);
  const height=computed(()=>Math.min(520,Math.max(52,available()-14-(p.title||current()?32:0)-(footer()?47:0)),Math.max(72,windowSize().height-(footer()?195:135)),
    items().reduce((n,v)=>n+rowHeight(v)+(v.divider?11:0),0)));
  const shown=signal(false),above=signal(p.placement==="top");
  let list:ScrollRef|undefined,offset=0,frame=0;
  function focus(item:MenuRow){
    active.set(item.id);firstResponder.set(item.id);
    const node=refs.get(item.id);
    node?.focus();
    node?.reveal({vertical:"nearest",animated:false});
  }
  function settle(target?:Page){
    cancelAnimationFrame(frame);
    frame=requestAnimationFrame(()=>{
      if(target)list?.scrollTo({y:target.offset,animated:false});
      const rows=choices();
      const item=target?rows.find(v=>v.id===target.row.id):rows.find(v=>v.selected)??(current()?rows[0]:undefined);
      if(item)focus(item);
    });
  }
  function back(){
    const last=path().at(-1);
    if(!last){trigger.close();trigger.anchor().focus();return}
    active.set("");firstResponder.set("");hot.set("");path.update(a=>a.slice(0,-1));settle(last);
  }
  function press(item?:MenuRow){
    if(!item||!enabled(item))return;
    if(item.children){
      path.update(a=>[...a,{row:item,offset}]);
      hot.set("");active.set("");firstResponder.set("");list?.scrollTo({y:0,animated:false});settle();return;
    }
    if(!item.stay){trigger.close();trigger.anchor().focus()}
    item.action?.();
  }
  function move(step:number){
    cancelAnimationFrame(frame);hot.set("");keyboard.set(true);
    const rows=choices();
    if(!rows.length)return;
    const i=rows.findIndex(v=>active()?v.id===active():v.selected);
    focus(rows[i<0?(step>0?0:rows.length-1):(i+step+rows.length)%rows.length]);
  }
  // AppKit can focus the first row as the overlay opens. Its initial focus
  // must not consume a Down press or move the explicit selection by one.
  const cursor=()=>choices().find(v=>firstResponder()?v.id===firstResponder():active()?v.id===active():v.selected);
  const entry=requestAnimationFrame(()=>shown.set(true));
  settle();
  cleanup(()=>{cancelAnimationFrame(frame);cancelAnimationFrame(entry)});
  keymap.bind({
    up:()=>move(-1),down:()=>move(1),left:back,
    right:()=>{if(cursor()?.children)press(cursor())},
    enter:()=>press(cursor()),space:()=>press(cursor())
  },{when:"always",forFocus:true});

  // One moving surface per scroll area. A divider or a long jump starts a new highlight.
  const frames=computed(()=>{
    let y=0,section=0;
    return items().map(item=>{
      if(item.divider){section++;y+=11}
      const box={id:item.id,y,section,h:rowHeight(item)};
      y+=box.h;return box;
    });
  });
  const hovered=()=>frames().find(v=>v.id===hot());
  function hover(item:MenuRow){
    keyboard.set(false);
    const from=hovered(),to=frames().find(v=>v.id===item.id);
    slide.set(!!from&&!!to&&from.section===to.section&&Math.abs(from.y-to.y)<120);
    hot.set(enabled(item)?item.id:"");
  }
  function Item(q:{item:MenuRow;fixed?:boolean}){
    const focused=()=>keyboard()&&active()===q.item.id;
    const full=()=>q.item.tooltip||q.item.label;
    return <Button variant="ghost" size="sm" role={enabled(q.item)?"menuitem":undefined} testID={q.item.id}
      ref={v=>refs.set(q.item.id,v)} disabled={!enabled(q.item)}
      accessibilityLabel={[q.item.label,q.item.detail,q.item.hint].filter(Boolean).join(" · ")}
      selected={q.item.selected} hasPopup={!!q.item.children}
      tooltip={q.item.tooltip||q.item.label.length>14?<Hint label={full()}/>:undefined}
      onFocus={()=>firstResponder.set(q.item.id)} onMouseEnter={()=>hover(q.item)} onPress={()=>press(q.item)}
      style={{...row,height:rowHeight(q.item),gap:8,paddingHorizontal:8,borderRadius:radii.small,
        backgroundColor:q.item.selected?t().primary+"0d":"transparent",opacity:q.item.disabled?0.52:1,
        outlineWidth:focused()?1.5:0,outlineColor:t().primary,outlineOffset:-1.5}}
      focusVisibleStyle={{outlineWidth:1.5,outlineColor:t().primary,outlineOffset:-1.5}}
      hoverStyle={{backgroundColor:q.fixed?t().hover:undefined}} activeStyle={{backgroundColor:t().pressed}}>
      <If when={q.item.icon}><View style={{...center,width:18}}>
        <Icon name={q.item.icon!} size={q.item.detail?18:16} color={q.item.selected?t().primary:t().muted}/>
      </View></If>
      <View style={{flex:1,minWidth:0,gap:3,overflow:"hidden"}}>
        <Text style={{...text(13,q.item.selected?560:460),numberOfLines:1}}>{singleLine(q.item.label)}</Text>
        <If when={q.item.detail}><Text style={{...muted(),numberOfLines:1}}>{singleLine(q.item.detail)}</Text></If>
      </View>
      <If when={q.item.hint}><Text style={{...muted(12),maxWidth:Math.min(100,width()*0.35),numberOfLines:1}}>{singleLine(q.item.hint)}</Text></If>
      <If when={q.item.selected}><Icon name="check" color={t().primary} size={16}/></If>
      <If when={q.item.children}><Icon name="chevron_right" size={14}/></If>
    </Button>;
  }
  function Divider(){return <Separator style={{marginVertical:5}}/>}
  return <>
    <Overlay testID="menu-shield" focusable={false} onPress={back}
      style={{position:"absolute",top:0,bottom:0,left:0,right:0}}/>
    <Overlay testID="menu-surface" role="menu" anchor={trigger.anchor()} align={p.align||"start"}
      placement={p.placement||"bottom"} offset={6} margin={12} onCancel={back}
      onPosition={e=>{above.set(e.placement==="top");available.set(e.available.height)}}
      style={{...flyout(width()),opacity:shown()||quiet()?1:0,transformOrigin:above()?"center bottom":"center top",
        transform:[{translateY:shown()||quiet()?0:above()?4:-4},{scale:shown()||quiet()?1:0.98}],...motion(180,"opacity, transform")}}>
      <If when={current()} else={<If when={p.title}><View style={{...row,paddingHorizontal:10,height:30}}>
        <Text style={{...muted(12,520),numberOfLines:1,flex:1}}>{p.title}</Text>
      </View></If>}>
        <ActionButton variant="ghost" size="sm" testID="menu-back" onPress={back} accessibilityLabel="返回上一级"
      style={[actionLayout.row, {...row,height:32,gap:6,paddingHorizontal:7}]}>
          <Icon name="chevron_left" size={14}/><Text style={{...text(13,540),flex:1,numberOfLines:1}}>{singleLine(current()?.label)}</Text>
        </ActionButton>
      </If>
      <If when={items().length} else={<View style={{padding:12}}><Text style={muted()}>暂无可选项</Text></View>}>
        <Scroll ref={v=>list=v} onScroll={e=>{offset=e.offset.y;hot.set("")}} style={{height:height()}}>
          <View onMouseLeave={()=>hot.set("")}>
            <View testID="menu-highlight" style={{position:"absolute",top:0,left:0,right:0,pointerEvents:"none",
              height:hovered()?.h??36,transform:[{translateY:hovered()?.y??0}],backgroundColor:t().hover,
              borderRadius:radii.field,opacity:hovered()?1:0,...motion(slide()?140:90,slide()?"transform, opacity":"opacity")}}/>
            <Each of={items()} key={item=>item.id}>{item=>
              <View><If when={item().divider}><Divider/></If><Item item={item()}/></View>
            }</Each>
          </View>
        </Scroll>
      </If>
      <If when={footer()}>{item=><View><Divider/><Item fixed item={item()}/></View>}</If>
    </Overlay>
  </>;
}

type Option={id?:string;label:string;hint?:string;checked?:boolean;onSelect:()=>void;tooltip?:string};
type SelectorProps={
  id:string;label:string;options:()=>Option[];icon?:string;title?:string;plain?:boolean;wide?:boolean;
  width?:number;align?:"start"|"end";empty?:()=>void;onOpenChange?:(open:boolean)=>void;
};
// Keep the visible selection and its action paired even if device state changes
// while the menu is open. Commands without a current value use DropdownMenu.
function FixedChoice(p:SelectorProps){
  const frozen=signal<Option[]|null>(null);
  const options=computed(()=>frozen()??p.options());
  const key=(item:Option,i:number)=>item.id??String(i);
  const selected=computed(()=>{
    const list=options();
    const idx=list.findIndex(item=>item.checked??(item.label===p.label));
    return idx<0?null:key(list[idx],idx);
  });
  return <Select triggerTestID={p.id} accessibilityLabel={p.title||p.label} size="sm"
    style={{flexShrink:1,minWidth:0,maxWidth:"100%",flex:p.wide?1:undefined}}
    variant={p.plain?"unstyled":"default"} value={selected()} placeholder={p.label}
    items={options().map((item,i)=>({value:key(item,i),title:singleLine(item.label)}))}
    renderValue={()=><View style={{...row,gap:6,minWidth:0}}>
      <If when={p.icon}><Icon name={p.icon!} size={14}/></If>
      <Text style={{flexShrink:1,numberOfLines:1}}>{singleLine(p.label)}</Text>
    </View>}
    onOpenChange={e=>{frozen.set(e.open?p.options():null);p.onOpenChange?.(e.open)}}
    onChange={e=>options().find((item,i)=>key(item,i)===e.value)?.onSelect()}/>;
}
export function Selector(p:SelectorProps & {choice?:boolean}){
  if(p.choice)return <FixedChoice {...p}/>;

  const open=signal(false), options=signal<Option[]>([]);
  // Freeze the list for the lifetime of an open menu. Background updates
  // must not move an action underneath the pointer.
  function change(next:boolean){
    if(next){
      const list=p.options();
      if(!list.length){p.empty?.();return}
      options.set(list);
    }
    open.set(next);
    p.onOpenChange?.(next);
  }
  return <DropdownMenu open={open()} onOpenChange={e=>change(e.open)} align={p.align??"start"}
    contentStyle={{width:Math.min(p.width||258,windowSize().width-24)}}
    trigger={<Button testID={p.id} variant={p.plain?"ghost":"outline"} size="sm"
      style={{flexShrink:1,flex:p.wide?1:undefined}} accessibilityLabel={p.label} iconEnd="chevron-down">
      <If when={p.icon}><Icon name={p.icon!} size={14}/></If>
      <Text style={{flexShrink:1,numberOfLines:1}}>{singleLine(p.label)}</Text>
    </Button>}>
    <If when={p.title}><DropdownMenuLabel><Text>{p.title}</Text></DropdownMenuLabel></If>
    <Each of={options()} key="index">{(item,i)=>
      <DropdownMenuItem testID={item().id??p.id+"-option-"+i()} onSelect={()=>item().onSelect()}
        tooltip={item().tooltip} icon={item().checked?"check":undefined}>
        <Text style={{flexShrink:1,numberOfLines:1}}>{singleLine(item().label)}</Text>
        <If when={item().hint}><DropdownMenuShortcut><Text>{item().hint}</Text></DropdownMenuShortcut></If>
      </DropdownMenuItem>
    }</Each>
  </DropdownMenu>;
}
export function projectOptions(paths:string[],selected:string,choose:(p:string)=>void):Option[]{
  const name=(path:string)=>path.split("/").filter(Boolean).at(-1)||path;
  return paths.map(path=>({label:name(path),tooltip:path,checked:path===selected,
    hint:paths.some(p=>p!==path&&name(p)===name(path))?name(path.slice(0,-name(path).length)):undefined,
    onSelect:()=>choose(path)}));
}

// Use the same keyboard path for menus whose entries arrive after a file or IDE lookup.
export function commandMenu(id:string,top=false){
  const trigger=menuTrigger(),entries=signal<MenuRow[]>([]);
  function choose(labels:string[],run:(index:number)=>void){
    if(!labels.length)return;
    entries.set(labels.map((label,i)=>({id:id+"-"+i,label,action:()=>run(i)})));
    trigger.open.set(true);
  }
  function Layer(){
    return <If when={trigger.open()}>
      <NavigationMenu trigger={trigger} width={274} items={entries()} placement={top?"top":"bottom"} align="end"/>
    </If>;
  }
  return {choose,Layer,ref:trigger.ref};
}
