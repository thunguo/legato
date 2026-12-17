import { radii, actionLayout } from "./design";
import { Button as ActionButton, Input, type InputRef } from "nsh-longbridge";

import { batch, linkedSignal, View, Text, Scroll, signal, computed, effect, cleanup, keymap, windowSize, type ViewRef, type Signal } from "nsh";

import { Icon, IconButton, Button, Hint, theme as t, row, center, text, muted, motion, singleLine } from "./common";
import {Selector} from "./navigationMenu";

export type SearchItem={
  id:string;title:string;kind:string;run:()=>void;path?:string;detail?:string;
};
const symbols:Record<string,string>={项目:"folder",会话:"clock_3",消息:"corner_down_right",文件:"files",工作流:"workflow",提交:"git_branch",设置:"settings",终端:"terminal"};
const kinds=["项目","会话","消息","文件","工作流","提交"];
const group=(kind:string)=>kinds.includes(kind)?kind:"命令";

// Keep results through retries of the same query. Stale requests own neither results nor errors.
export function lookup<T>(query:()=>string,load:(q:string)=>Promise<T[]>,delay=180){
  const term=computed(()=>query().trim()),attempt=signal(0);
  const values=linkedSignal<T[]>(()=>{term();return []});
  const busy=linkedSignal(()=>{attempt();return !!term()});
  const failed=linkedSignal(()=>{term();attempt();return false});
  effect(()=>{
    const q=term();attempt();
    if(!q)return;
    let live=true;
    const timer=setTimeout(async()=>{
      try{const response=await load(q);if(live)values.set(response)}
      catch{if(live)failed.set(true)}
      finally{if(live)busy.set(false)}
    },delay);
    return ()=>{live=false;clearTimeout(timer)};
  });
  return {values,busy,failed,retry:()=>attempt.update(n=>n+1)};
}

type Props={
  id:string;placeholder:string;query:Signal<string>;items:SearchItem[];close:()=>void;nested?:(busy:boolean)=>void;
  empty?:string;busy?:boolean;error?:string;retry?:()=>void;scopes?:string[];maxHeight?:number;
};

export function SearchPanel(p:Props){
  const choosing=signal(false);
  const scope=signal("全部"),composing=signal(false),narrow=signal(false);
  function nesting(ime:boolean,menu:boolean){
    composing.set(ime);choosing.set(menu);p.nested?.(ime||menu);
  }
  const refs=new Map<string,ViewRef>();
  let input:InputRef|undefined,frame=0;
  const rows=computed(()=>{
    const groups=new Map<string,SearchItem[]>();
    for(const v of p.items){
      const name=group(v.kind);
      if(scope()!=="全部"&&scope()!==name)continue;
      if(!groups.has(name))groups.set(name,[]);
      groups.get(name)!.push(v);
    }
    return [...groups].flatMap(([name,items])=>items.map((v,i)=>({v,header:i===0?name:""})));
  });
  const chosen=linkedSignal(()=>{scope();p.query();return ""});
  const index=computed(()=>Math.max(0,rows().findIndex(item=>item.v.id===chosen())));
  const current=()=>rows()[index()]?.v;
  const height=computed(()=>Math.min(p.maxHeight??Math.max(80,Math.min(388,windowSize().height-(p.error?295:250))),
    rows().reduce((sum,item)=>sum+(item.header?25:0)+(item.v.detail?52:38),0)));
  effect(()=>{
    const match=current();
    cancelAnimationFrame(frame);
    if(match)frame=requestAnimationFrame(()=>refs.get(match.id)?.reveal({vertical:"nearest",animated:false}));
  });
  cleanup(()=>cancelAnimationFrame(frame));
  function move(d:number){
    const hit=rows()[Math.max(0,Math.min(rows().length-1,index()+d))];
    if(hit)chosen.set(hit.v.id);
  }
  function run(item?:SearchItem){
    if(!item||composing())return;
    p.close();item.run();
  }
  function clear(){
    batch(()=>{p.query.set("");scope.set("全部");chosen.set("")});input?.focus();
  }
  effect(()=>{
    if(composing()||choosing())return;
    return keymap.bind({escape:()=>p.close(),up:()=>move(-1),down:()=>move(1)},{when:"always",forFocus:true});
  });
  function Result(q:{item:SearchItem;i:number}){
    const v=()=>q.item;
    const selected=()=>current()?.id===v().id;
    return <View role="option" testID={"palette-"+q.i} focusable={false}
      ref={node=>{const id=v().id;refs.set(id,node);cleanup(()=>refs.delete(id))}}
      accessibilityLabel={[v().title,v().detail,v().kind].filter(Boolean).join(" · ")} accessibilityState={{selected:selected()}}
      tooltip={<Hint label={v().path||v().title}/>} onPress={()=>run(v())}
      style={{...row,height:v().detail?52:38,gap:10,paddingHorizontal:11,borderRadius:radii.field,overflow:"hidden",
        backgroundColor:selected()?t().faint:"transparent",...motion(90)}}
      hoverStyle={{backgroundColor:selected()?t().faint:t().hover}}>
      <Icon name={symbols[v().kind]||"arrow_right"} size={16} color={selected()?t().primary:t().muted}/>
      <View style={{flex:1,minWidth:0,gap:3}}>
        <Text style={{...text(14,selected()?530:430),numberOfLines:1}}>{singleLine(v().title)}</Text>
        <If when={v().detail}><Text style={{...muted(),numberOfLines:1}}>{singleLine(v().detail)}</Text></If>
      </View>
      <If when={group(v().kind)==="命令"||v().path&&v().kind==="会话"}>
        <Text style={{...muted(),maxWidth:narrow()?74:145,numberOfLines:1}}>{v().path?.split("/").filter(Boolean).at(-1)||v().kind}</Text>
      </If>
      <Text style={{...text(13,500,t().primary),display:selected()?"flex":"none"}}>↵</Text>
    </View>;
  }
  return <View testID="search-panel" role="region" accessibilityLabel={p.placeholder}
    onLayout={e=>narrow.set(e.bounds.size.width<414)}
    style={{width:"100%",maxWidth:554,padding:4}}>
    <View style={{...row,gap:7,height:48,paddingHorizontal:9,borderBottomWidth:1,borderColor:t().line,marginBottom:4}}>
      <Icon name="search" size={17} color={t().muted}/>
      <Input cleanable={false} variant="unstyled" ref={v=>input=v} testID={p.id} accessibilityLabel={p.placeholder}
        accessibilityActiveDescendant={refs.get(current()?.id||"")}
        autoFocus autoCorrect={false} value={p.query()} onCompositionChange={e=>nesting(e.composing,choosing())}
        onChange={e=>p.query.set(e.value)} onSubmit={()=>run(current())} placeholder={narrow()?"搜索":p.placeholder}
        style={{...text(narrow()?14:16),height:38,flex:1,minWidth:0,backgroundColor:"transparent",borderWidth:0,
          padding:0,}}/>
      <If when={p.query()}><IconButton id="clear-search" icon="x" size={14} label="清空搜索" action={clear}/></If>
      <If when={p.scopes?.length}>
        <Selector id="search-scope" onOpenChange={v=>nesting(composing(),v)} plain title="搜索范围" width={168} label={scope()}
          options={()=>["全部",...p.scopes!].map(name=>({label:name,checked:name===scope(),onSelect:()=>{scope.set(name);input?.focus()}}))}/>
      </If>
      <ActionButton variant="ghost" size="sm" testID="close-search" accessibilityLabel="结束搜索" onPress={()=>p.close()}
      style={[actionLayout.square, {...center,paddingHorizontal:7,height:24,backgroundColor:t().fill}]}><Text style={muted()}>Esc</Text></ActionButton>
    </View>
    {/* Keep the scroll host stable when async results pass through an empty state. */}
    <View style={{...center,height:106,gap:10,display:rows().length?"none":"flex"}}>
      <Text style={muted(13)}>{p.busy?"正在搜索…":p.error?"部分内容暂时不可用":p.query()||scope()!=="全部"?"没有匹配结果":p.empty||"暂无会话或项目"}</Text>
      <View style={{display:!p.busy&&(!!p.query()||scope()!=="全部")?"flex":"none"}}>
        <Button id="reset-search" label="清除搜索条件" action={clear}/>
      </View>
    </View>
    <Scroll role="listbox" style={{height:height()}}>
      <Each of={rows()} key={item=>item.v.id+"/"+scope()}>{(item,i)=>
        <View>
          <If when={item().header}><View style={{...row,height:25,paddingLeft:11}}>
            <Text style={muted(12,510)}>{item().header}</Text>
          </View></If>
          <Result item={item().v} i={i()}/>
        </View>
      }</Each>
    </Scroll>
    <If when={p.error}><View role="alert" style={{...row,gap:8,paddingHorizontal:10,paddingVertical:6}}>
      <Icon name="circle_alert" size={15} color={t().warning}/>
      <Text style={{...text(13,450,t().warning),flex:1}}>{p.error}</Text>
      <Button id="retry-search" label="重试" action={()=>p.retry?.()}/>
    </View></If>
    <View style={{...row,paddingHorizontal:10,height:33,gap:7,borderTopWidth:1,borderColor:t().line,marginTop:5}}>
      <Text style={{...muted(12),flex:1}}>{p.busy?"正在搜索…":"↑ ↓ 选择　 ↵ 打开"}</Text>
      <Text testID="search-position" style={muted(12)}>{rows().length?(index()+1)+" / "+rows().length:"0 项"}</Text>
    </View>
  </View>;
}
