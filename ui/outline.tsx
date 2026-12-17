import {List, Text, View, computed, effect, keymap, signal, windowSize,type ListRef} from "nsh";
import {Input} from "nsh/base";
import {type Client,nameOf} from "./client";
import {motion,ring,flyout,Icon,muted,row,text,theme as t} from "./common";


export function Outline(p:{c:Client}){
 const {c}=p;
 return <View role="button" focusVisibleStyle={ring(true)} testID="outline" onPress={()=>c.launcher.set("outline")} tooltip="会话目录" accessibilityLabel="会话目录"
   style={{...row,...motion(90),height:26,gap:4,paddingHorizontal:6,borderRadius:7}} hoverStyle={{backgroundColor:t().hover}}>
   <Text style={muted(12)}>{c.stream().length} 轮</Text><Icon name="chevron_down" size={11}/>
 </View>
}

export function OutlinePanel(p:{c:Client}){
   const {c}=p,close=()=>c.launcher.set("");
   let list:ListRef|undefined;
   const query=signal(""),choice=signal(0),composing=signal(false);
   const turns=computed(()=>c.stream().map((v,i)=>({
     index:i+1,id:v.turn,label:(v.options.submitted||v.prompt).split("\n\n[Legato 附件 · ")[0].replace(/\s+/g," ").slice(0,140),
     by:nameOf(v.harness)
   })));
   const matches=computed(()=>{
     const q=query().toLowerCase().trim();
     if(!q)return turns();
     return turns().filter(v=>/^#?\d+$/.test(q)?String(v.index)===q.replace("#",""):(v.label+" "+v.by).toLowerCase().includes(q));
   });
   function move(i:number){
     const next=Math.max(0,Math.min(i,matches().length-1));choice.set(next);
     if(matches().length)list?.scrollToIndex({index:next,viewPosition:.45,animated:false});
   }
   function jump(i:number){
     const item=matches()[i];if(!item||composing())return;
     close();c.jumpTurn(c.sid(),item.id);
   }
   effect(()=>{
     if(composing())return;
     return keymap.bind({escape:close,up:()=>move(choice()-1),down:()=>move(choice()+1)},{when:"always",forFocus:true});
   });
   return <View style={{position:"absolute",top:0,bottom:0,left:0,right:0,alignItems:"center",paddingTop:Math.min(128,windowSize().height*0.13)}}>
    <View onPress={close} style={{position:"absolute",top:0,bottom:0,left:0,right:0,backgroundColor:"#00000025"}}/>
    <View style={flyout(Math.min(windowSize().width-30,510))}>
    <View style={{...row,height:38,gap:7,paddingHorizontal:9}}>
     <Icon name="search" size={15}/>
     <Input testID="outline-query" autoFocus autoCorrect={false} value={query()} placeholder="筛选问题或输入轮次"
      onCompositionChange={e=>composing.set(e.composing)} onChange={e=>{query.set(e.value);move(0)}} onSubmit={()=>jump(choice())}
      style={{...text(13),backgroundColor:"transparent",borderWidth:0,padding:0,flex:1,caretColor:t().blue}}/>
     <Text style={muted(12)}>{matches().length} 轮</Text>
    </View>
    <If when={matches().length} else={<Text style={{...muted(),margin:14}}>没有匹配的问题</Text>}>
     <List ref={v=>list=v} each={matches()} keyExtractor={v=>String(v.id)} estimatedItemSize={38}
       style={{height:Math.min(matches().length*38,380,windowSize().height-186)}}>
       {(v,i)=><View role="button" focusVisibleStyle={ring(true)} testID={"outline-turn-"+v().id} onPress={()=>jump(i())} accessibilityState={{selected:choice()===i()}}
        style={{...row,...motion(90),gap:9,height:38,paddingHorizontal:9,borderRadius:9,backgroundColor:choice()===i()?t().faint:"transparent"}} hoverStyle={{backgroundColor:t().hover}}>
        <Text style={muted(12)}>{v().index}</Text>
        <Text style={{...text(13),flex:1,numberOfLines:1}}>{v().label}</Text>
        <Text style={muted(11)}>{v().by}</Text>
       </View>}
     </List>
    </If>
    </View>
   </View>
}
