import {View,Text,signal,computed,effect,keymap,windowSize,type ViewRef} from "nsh";
import {HoverCard} from "nsh/base";
import {Icon,row,center,theme as t,text,muted,motion,quiet,ring,flyout,dark} from "./common";
import {Selector} from "./navigationMenu";

type SegmentProps={
  id:string;label:string;options:string[];selected:number;change:(index:number)=>void;
  testId?:(i:number)=>string;hint?:(i:number)=>string;preview?:(i:number)=>void;tabs?:boolean;compact?:boolean;empty?:string;
};

export function Segments(p:SegmentProps){
  const width=signal(0),cursor=signal(-1);
  const compact=()=>!!p.compact;
  // Reserve the same intrinsic widths in all states. The strip only changes at a width breakpoint.
  const min=computed(()=>p.options.reduce((w,name)=>w+Math.max(42,
    Array.from(name).reduce((n,c)=>n+(c.charCodeAt(0)>255?13:8),0)+(compact()?14:22)),6));
  const collapsed=()=>p.options.length>5||!!width()&&width()<min();
  const selected=()=>p.options[p.selected]??"各自设置";
  const slots=new Map<number,ViewRef>();
  function change(i:number){
    if(i<0||i>=p.options.length)return;
    if(cursor()>=0)cursor.set(i);
    if(p.selected!==i)p.change(i);
  }
  function step(d:number){
    const i=(cursor()+d+p.options.length)%p.options.length;
    cursor.set(i);p.preview?.(i);
    if(p.tabs)change(i);
  }
  effect(()=>{
    if(cursor()<0||collapsed()||!p.options.length)return;
    return keymap.bind({left:()=>step(-1),right:()=>step(1),enter:()=>change(cursor()),space:()=>change(cursor())},
      {when:"always",forFocus:true});
  });
  return <View style={{width:"100%"}} onLayout={e=>width.set(Math.floor(e.bounds.size.width))}>
    <If when={p.options.length} else={<Text style={muted()}>{p.empty||"暂无可用选项"}</Text>}>
      <If when={collapsed()} else={
        <View testID={p.id} role={p.tabs?"tablist":"radiogroup"} focusable
          accessibilityLabel={p.label+" · "+selected()} accessibilityActiveDescendant={slots.get(cursor())}
          onFocus={()=>cursor.set(p.selected<0?0:p.selected)} onBlur={()=>{cursor.set(-1);p.preview?.(-1)}}
          style={{...row,padding:3,borderRadius:10,backgroundColor:dark()?"#15161a":t().fill,gap:2}}>
          <Each of={p.options} key="index">{(label,i)=>{
            const on=()=>p.selected===i();
            return <View ref={v=>slots.set(i(),v)} role={p.tabs?"tab":"radio"} testID={p.testId?.(i())??p.id+"-"+i()}
              accessibilityHint={p.hint?.(i())} onMouseEnter={()=>p.preview?.(i())} onMouseLeave={()=>p.preview?.(-1)} focusable={false}
              onPress={()=>change(i())} accessibilityLabel={label()}
              accessibilityState={p.tabs?{selected:on()}:{checked:on()}}
              style={{...center,flexGrow:1,minWidth:34,paddingHorizontal:compact()?5:9,height:compact()?26:29,borderRadius:7,
                outlineWidth:cursor()===i()?2:0,outlineColor:t().blue,outlineOffset:-1}}
              hoverStyle={{backgroundColor:on()?"transparent":t().hover}}>
              <If when={on()}>
                <View sharedElement={quiet()?undefined:"segment-"+p.id}
                  sharedTransition={{type:"bezier",bezier:[.4,0,.2,1],duration:160}}
                  style={{position:"absolute",top:0,bottom:0,left:0,right:0,pointerEvents:"none",borderRadius:7,
                    backgroundColor:dark()?"#37383f":t().raised,borderWidth:1,borderColor:t().line,boxShadow:"0 1px 3px #00000014"}}/>
              </If>
              <Text style={{...text(compact()?12:13,500,on()?t().ink:t().muted),numberOfLines:1}}>{label()}</Text>
            </View>;
          }}</Each>
        </View>
      }>
        <Selector id={p.id+"-menu"} title={p.label} label={selected()} wide
          options={()=>p.options.map((label,i)=>({id:p.testId?.(i),label,hint:p.hint?.(i),checked:i===p.selected,onSelect:()=>change(i)}))}/>
      </If>
    </If>
  </View>;
}

type PreviewProps={
  id:string;title:string;source:string;version:string;excerpt?:string;action:()=>void;
  actionLabel?:string;placement?:"top"|"bottom";
};

export function ObjectPreview(p:PreviewProps){
  const open=signal(false),pinned=signal(false),above=signal(p.placement==="top");
  let anchor:ViewRef|undefined,action:ViewRef|undefined;
  function close(restore:boolean){
    open.set(false);pinned.set(false);
    if(restore)anchor?.focus();
  }
  function show(){
    pinned.set(true);open.set(true);
    action?.focus();
  }
  return <HoverCard placement={p.placement||"bottom"} margin={12} offset={6} openDelay={450} closeDelay={300}
    open={open()} onOpenChange={e=>{
      if(e.reason==="hover"&&pinned())return;
      if(e.open)open.set(true);else close(e.reason==="cancel");
    }}
    onOpen={()=>{if(pinned())action?.focus()}}
    onPosition={e=>above.set(e.placement==="top")}
    popupStyle={{...flyout(Math.min(326,windowSize().width-24)),padding:16,gap:11,
      transformOrigin:above()?"center bottom":"center top",...motion(180,"opacity, transform")}}
    popupStartingStyle={{opacity:0,transform:[{translateY:quiet()?0:above()?4:-4},{scale:quiet()?1:0.98}]}}
    popupEndingStyle={{opacity:0,...motion(110,"opacity")}}
    trigger={<View testID={p.id} role="button" ref={v=>anchor=v} onPress={show}
      accessibilityLabel={"预览 "+p.title+" · "+p.version} accessibilityState={{expanded:open(),hasPopup:true}}
      style={{...row,maxWidth:"100%",paddingHorizontal:10,gap:7,height:32,borderRadius:9,
        backgroundColor:open()?t().faint:t().fill,...motion(90)}} focusVisibleStyle={ring()}
      hoverStyle={{backgroundColor:t().pressed}}>
      <Icon name="files" size={15} color={t().blue}/>
      <Text style={{...text(13,500),numberOfLines:1,flexShrink:1}}>{p.title}</Text>
      <If when={!p.excerpt}><Text style={text(12,500,t().danger)}>原版本不可用</Text></If>
    </View>}>
    <View testID={p.id+"-card"} style={{gap:5}}>
      <Text style={{...text(14,590),numberOfLines:2}}>{p.title}</Text>
      <Text style={{...muted(),numberOfLines:2}}>{p.source+" · "+p.version}</Text>
    </View>
    <Text style={{...text(13,420,p.excerpt?t().copy:t().danger),lineHeight:20,numberOfLines:4}}>{p.excerpt||"原版本不可用"}</Text>
    <View style={{...row,justifyContent:"flex-end",borderTopWidth:1,borderColor:t().line,paddingTop:9}}>
      <View ref={v=>action=v} focusable role="button" testID={p.id+"-open"}
        onPress={()=>{close(true);p.action()}} focusVisibleStyle={ring()}
        style={{...row,gap:5,paddingHorizontal:8,height:28,borderRadius:7}} hoverStyle={{backgroundColor:t().hover}}>
        <Text style={text(13,500,t().blue)}>{p.actionLabel||(p.excerpt?"查看原文":"查看来源")}</Text>
        <Icon name="arrow_right" size={14} color={t().blue}/>
      </View>
    </View>
  </HoverCard>;
}
