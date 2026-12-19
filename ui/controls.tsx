import { actionLayout } from "./design";
import { Button as ActionButton, HoverCard, Tabs, TabsList, TabsTrigger, ToggleGroup, ToggleGroupItem } from "nsh-longbridge";
import { View, Text, signal, computed, windowSize, type ViewRef } from "nsh";

import { Icon, row, theme as t, text, muted } from "./common";
import {Selector} from "./navigationMenu";

type SegmentProps={
  id:string;label:string;options:string[];selected:number;change:(index:number)=>void;
  testId?:(i:number)=>string;hint?:(i:number)=>string;preview?:(i:number)=>void;tabs?:boolean;compact?:boolean;empty?:string;
};

export function Segments(p:SegmentProps){
  const width=signal(0);
  const compact=()=>!!p.compact;
  // Reserve the same intrinsic widths in all states. The strip only changes at a width breakpoint.
  const min=computed(()=>p.options.reduce((w,name)=>w+Math.max(42,
    Array.from(name).reduce((n,c)=>n+(c.charCodeAt(0)>255?13:8),0)+(compact()?14:22)),6));
  const collapsed=()=>p.options.length>5||!!width()&&width()<min();
  const selected=()=>p.options[p.selected]??"各自设置";
  function change(i:number){
    if(i>=0&&i<p.options.length&&i!==p.selected)p.change(i);
  }
  return <View style={{width:"100%"}} onLayout={e=>width.set(Math.floor(e.bounds.size.width))}>
    <If when={p.options.length} else={<Text style={muted()}>{p.empty||"暂无可用选项"}</Text>}>
      <If when={collapsed()} else={
        <If when={p.tabs} else={
          <ToggleGroup testID={p.id} size={compact()?"xs":"sm"} accessibilityLabel={p.label} variant="outline"
            value={p.selected<0?[]:[String(p.selected)]} onChange={e=>{if(e.value.length)change(Number(e.value[0]))}}>
            <Each of={p.options} key="index">{(label,i)=>
              <ToggleGroupItem value={String(i())} testID={p.testId?.(i())??p.id+"-"+i()} style={{flex:1}}
                accessibilityLabel={label()} tooltip={p.hint?.(i())}><Text>{label()}</Text></ToggleGroupItem>
            }</Each>
          </ToggleGroup>
        }>
          <Tabs value={String(p.selected)} onChange={e=>change(Number(e.value))}>
            <TabsList testID={p.id} size={compact()?"sm":"md"} accessibilityLabel={p.label} style={{width:"100%"}}>
              <Each of={p.options} key="index">{(label,i)=>
                <TabsTrigger testID={p.testId?.(i())??p.id+"-"+i()} value={String(i())} style={{flex:1}}
                  accessibilityLabel={label()} tooltip={p.hint?.(i())}><Text>{label()}</Text></TabsTrigger>
              }</Each>
            </TabsList>
          </Tabs>
        </If>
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
  const open=signal(false),pinned=signal(false);
  let anchor:ViewRef|undefined,action:ViewRef|undefined;
  function close(restore:boolean){
    open.set(false);pinned.set(false);
    if(restore)anchor?.focus();
  }
  function show(){
    pinned.set(true);open.set(true);
    action?.focus();
  }
  return <HoverCard placement={p.placement||"bottom"} openDelay={450} closeDelay={300}
    open={open()} onOpenChange={e=>{
      if(e.reason==="hover"&&pinned())return;
      if(e.open)open.set(true);else close(e.reason==="cancel");
    }}
    onOpen={()=>{if(pinned())action?.focus()}}
    style={{width:Math.min(326,windowSize().width-24),gap:12}}
    trigger={<ActionButton variant="ghost" size="sm" testID={p.id} ref={v=>anchor=v} onPress={show} accessibilityLabel={"预览 "+p.title+" · "+p.version} expanded={open()} hasPopup={true}
      style={[actionLayout.row, {...row,maxWidth:"100%",paddingHorizontal:10,gap:7,height:32,
        backgroundColor:open()?t().faint:t().fill}]}>
      <Icon name="files" size={15} color={t().primary}/>
      <Text style={{...text(13,500),numberOfLines:1,flexShrink:1}}>{p.title}</Text>
      <If when={!p.excerpt}><Text style={text(12,500,t().danger)}>原版本不可用</Text></If>
    </ActionButton>}>
    <View testID={p.id+"-card"} style={{gap:5}}>
      <Text style={{...text(14,590),numberOfLines:2}}>{p.title}</Text>
      <Text style={{...muted(),numberOfLines:2}}>{p.source+" · "+p.version}</Text>
    </View>
    <Text style={{...text(13,420,p.excerpt?t().copy:t().danger),lineHeight:20,numberOfLines:4}}>{p.excerpt||"原版本不可用"}</Text>
    <View style={{...row,justifyContent:"flex-end",borderTopWidth:1,borderColor:t().line,paddingTop:9}}>
      <ActionButton variant="ghost" size="sm" ref={v=>action=v} focusable testID={p.id+"-open"} onPress={()=>{close(true);p.action()}}
      style={[actionLayout.row, {...row,gap:5,paddingHorizontal:8,height:28}]}>
        <Text style={text(13,500,t().primary)}>{p.actionLabel||(p.excerpt?"查看原文":"查看来源")}</Text>
        <Icon name="arrow_right" size={14} color={t().primary}/>
      </ActionButton>
    </View>
  </HoverCard>;
}
