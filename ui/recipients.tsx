import {Sheet} from "./surfaces";
import { View, Text, Scroll, signal, computed, effect, keymap, windowSize, type ViewRef } from "nsh";
import { type Client, type Harness, type Instance, letter, nameOf, accessName } from "./client";
import { fadeOut, Icon, IconButton, Button, motion, ring, row, center, text, muted, theme as t } from "./common";
import { levelName, modelFor } from "./workbench";

function description(h:Harness){
  switch(h){
    case "auto":return "按规则推荐，发送前可改选";
    case "codex":return "支持计划模式";
    case "claude":return "支持对话中提问";
    case "pi":return "只读对话";
    default:return "原文转交";
  }
}

export function Target(p:{c:Client;focus:()=>void}){
  const {c}=p;
  const open=signal(false),multiple=signal(false),picked=signal<Instance[]>([]);
  let anchor!:ViewRef;
  let origin="";
  function dismiss(){fadeOut();open.set(false);p.focus()}
  function toggle(){
    if(open()){dismiss();return}
    origin=c.importScope();
    picked.set(c.recipients());multiple.set(c.multi());open.set(true);
    void c.choicesForProject();
  }
  effect(()=>{if(open()&&origin!==c.importScope())open.set(false)});
  const selected=(h:Harness)=>picked().some(m=>m.harness===h);
  const available=computed(()=>c.agents().filter(h=>!selected(h)));
  const full=()=>picked().length>=4;
  const refs=new Map<string,ViewRef>();
  let cursor="";
  function step(direction:number){
    const ids=multiple()?[...picked().map((_,i)=>"recipient-"+i),...available().filter(h=>!full()&&!c.unavailable(h)).map(h=>"add-"+h)]:
      [...c.choices().map(h=>"pick-"+h),...c.profiles().map(v=>"profile-"+v.name)];
    if(!ids.length)return;
    const index=ids.indexOf(cursor);
    cursor=ids[index<0?(direction>0?0:ids.length-1):(index+direction+ids.length)%ids.length];
    const ref=refs.get(cursor);
    ref?.focus();ref?.reveal({vertical:"nearest",animated:false});
  }
  effect(()=>{
    if(!open()){refs.clear();return}
    cursor=multiple()?"recipient-0":c.profile()?"profile-"+c.profile():"pick-"+c.target();
    return keymap.bind({down:()=>step(1),up:()=>step(-1)},{when:"always",forFocus:true});
  });
  function change(i:number,copy=false){
    const list=picked(),member=list[i];
    if(!member)return;
    if(copy){if(!full())picked.set([...list,{...member}]);return}
    picked.set(list.filter((_,j)=>j!==i));
  }
  function apply(){
    if(c.pending()||!picked().length||origin!==c.importScope())return;
    c.applyRecipients(picked());dismiss();
  }
  function choose(h:Harness){
    if(c.pending()||origin!==c.importScope())return;
    const first=picked().find(m=>m.harness===h);
    if(c.multi()&&first)c.applyRecipients([first]);else c.select(h);
    dismiss();
  }
  const summary=(m:Instance)=>{
    const name=modelFor(m,c.catalog())?.title||m.model||"默认模型";
    return [m.profile,name,m.effort?levelName(m.effort):"",c.cwd()?(c.mode()==="talk"?"只读":accessName[m.access]):""].filter(Boolean).join(" · ");
  };
  const height=computed(()=>{
    const rows=multiple()?picked().length+available().length:c.choices().length;
    return Math.min(360,windowSize().height-136,rows*52+(multiple()?0:c.profiles().length*36));
  });
  function Participant(q:{h:Harness;at?:number}){
    const on=()=>q.at!==undefined;
    const disabled=()=>!on()&&(full()||!!c.unavailable(q.h));
    const title=()=>nameOf(q.h)+(on()&&q.at===0&&c.mode()==="talk"?" · 主持":"");
    const detail=()=>c.unavailable(q.h)||(on()&&picked()[q.at!]?summary(picked()[q.at!]):description(q.h));
    return <View style={{...row,height:52,gap:3}}>
      <View role="button" ref={v=>refs.set(on()?"recipient-"+q.at:"add-"+q.h,v)} focusVisibleStyle={ring(true)} testID={on()?"recipient-"+q.at:"add-"+q.h}
        accessibilityLabel={(on()?"移除 "+letter(q.at!)+" · ":"选择 ")+title()} accessibilityState={{selected:on()}}
        disabled={disabled()} tooltip={disabled()&&full()?"最多选择四个实例":detail()}
        onPress={()=>{if(on())change(q.at!);else if(!disabled())picked.set([...picked(),c.newRecipient(q.h)])}}
        style={{...row,gap:9,flex:1,height:50,paddingHorizontal:10,borderRadius:9,opacity:disabled()?0.5:1,backgroundColor:on()?t().faint:"transparent",...motion(90)}}
        hoverStyle={{backgroundColor:t().hover}}>
        <Text style={{...muted(12,550),width:11}}>{on()?letter(q.at!):""}</Text>
        <Icon name={q.h} size={19}/>
        <View style={{flex:1,gap:3}}>
          <Text style={{...text(13,550),numberOfLines:1}}>{title()}</Text>
          <Text style={{...muted(11),numberOfLines:1}}>{detail()}</Text>
        </View>
        <If when={on()}><Icon name="check" size={16} color={t().blue}/></If>
      </View>
      <If when={on()&&!full()}>
        <IconButton id={"duplicate-"+q.at} label={"复制 "+letter(q.at!)+" · "+title()+" 实例"} icon="copy" size={15} action={()=>change(q.at!,true)}/>
      </If>
    </View>;
  }
  return <View>
    <View role="button" testID="target" accessibilityLabel="切换 Harness" ref={v=>anchor=v}
      onPress={toggle} accessibilityState={{expanded:open()}} focusVisibleStyle={ring()}
      style={{...row,gap:4,borderRadius:9,paddingHorizontal:4,height:32,maxWidth:c.chatWidth()<493?110:196}} hoverStyle={{backgroundColor:t().hover}}>
      <If when={c.multi()} else={<View style={{...row,gap:5,flexShrink:1}}><Icon name={c.target()} size={18}/><Text style={{...text(13,510),flexShrink:1,numberOfLines:1}}>{c.profile()||nameOf(c.target())}{c.choice().plan?" · 计划":""}</Text></View>}>
        <If when={c.chatWidth()>=527}><View style={{...row,paddingLeft:4}}>
          <Each of={c.team()} key="index">{m=><View style={{marginLeft:-4,borderRadius:4,backgroundColor:t().raised}}><Icon name={m().harness} size={16}/></View>}</Each>
        </View></If>
        <Text style={text(12,540)}>{c.inDiscussion()?"插话":(c.chatWidth()<465?"":"发给 ")+c.team().map((_,j)=>letter(j)).join("、")}</Text>
      </If>
      <Icon name="chevron_down" size={12}/>
    </View>
    <If when={open()}>
      <Sheet anchor={anchor} width={322} top={!!c.sid()} close={dismiss}>
        <View style={{...row,height:32,paddingLeft:10,paddingRight:3}}>
          <Text style={{...muted(12,520),flex:1}}>{multiple()?"选择接收者":"下一条消息发给"}</Text>
          <View focusVisibleStyle={ring(true)} role="button" testID="toggle-multi" accessibilityLabel={multiple()?"单选":"多选"}
            onPress={()=>multiple.update(v=>!v)} style={{paddingVertical:6,paddingHorizontal:8,borderRadius:7}} hoverStyle={{backgroundColor:t().hover}}>
            <Text style={text(13,540,t().blue)}>{multiple()?"单选":"多选"}</Text>
          </View>
        </View>
        <If when={multiple()} else={
          <Scroll style={{height:height()}}>
            <Each of={c.choices()} key={h=>h}>{h=>
              <View role="button" ref={v=>refs.set("pick-"+h(),v)} focusVisibleStyle={ring(true)} testID={"pick-"+h()} accessibilityLabel={nameOf(h())}
                accessibilityState={{selected:!c.multi()&&c.target()===h()&&!c.profile()}} onPress={()=>choose(h())}
                style={{...row,height:52,paddingHorizontal:10,borderRadius:10,gap:10,borderTopWidth:h()==="auto"?1:0,borderColor:t().line,backgroundColor:!c.multi()&&c.target()===h()&&!c.profile()?t().faint:"transparent",...motion(90)}}
                hoverStyle={{backgroundColor:t().hover}}>
                <Icon name={h()} size={22}/>
                <View style={{flex:1,gap:3}}>
                  <Text style={{...text(13,550),numberOfLines:1}}>{nameOf(h())}</Text>
                  <Text style={{...muted(11),numberOfLines:1}}>{(h()!=="auto"&&c.unavailable(h()))||description(h())}</Text>
                </View>
                <If when={!c.multi()&&c.target()===h()&&!c.profile()} else={<Text style={muted(11)}>{h()==="codex"?"⌘1":h()==="claude"?"⌘2":""}</Text>}>
                  <Icon name="check" size={16} color={t().blue}/>
                </If>
              </View>
            }</Each>
            <Each of={c.profiles()} key={v=>v.name}>{v=>
              <View role="button" ref={node=>refs.set("profile-"+v().name,node)} focusVisibleStyle={ring(true)} testID={"profile-"+v().name} onPress={()=>{c.useProfile(v());dismiss()}} hoverStyle={{backgroundColor:t().hover}} style={{...row,gap:9,paddingHorizontal:10,height:36,borderRadius:9}}>
                <Icon name={v().target}/><Text style={{...text(13,500),flex:1,numberOfLines:1}}>{v().name}</Text><Text style={muted(11)}>{nameOf(v().target)}</Text>
                <If when={!c.multi()&&c.profile()===v().name}><Icon name="check" size={15} color={t().blue}/></If>
              </View>
            }</Each>
          </Scroll>
        }>
          <Scroll style={{height:height()}}>
            <Each of={picked()} key="index">{(m,i)=><Participant h={m().harness} at={i()}/>}</Each>
            <Each of={available()} key={h=>h}>{h=><Participant h={h()}/>}</Each>
          </Scroll>
        </If>
        <View style={{height:1,backgroundColor:t().line,marginTop:5,marginHorizontal:6}}/>
        <If when={multiple()} else={
          <View style={{...row,gap:4,paddingTop:4}}>
            <View focusVisibleStyle={ring(true)} role="button" testID="target-settings" onPress={()=>{open.set(false);c.go("hub")}}
              hoverStyle={{backgroundColor:t().hover}} style={{...row,gap:9,paddingHorizontal:10,height:34,borderRadius:8,flex:1}}>
              <Icon name="sliders_horizontal" size={16}/><Text style={text(13,480)}>管理执行者</Text>
            </View>
            <If when={c.target()==="codex"&&!c.multi()}>
              <View focusVisibleStyle={ring(true)} role="button" testID="plan" accessibilityState={{selected:c.choice().plan}}
                onPress={()=>{c.select("codex",!c.choice().plan);dismiss()}} hoverStyle={{backgroundColor:t().hover}}
                style={{...row,gap:5,height:34,paddingHorizontal:10,borderRadius:8}}>
                <If when={c.choice().plan}><Icon name="check" size={14} color={t().blue}/></If>
                <Text style={text(12,500,c.choice().plan?t().blue:t().muted)}>计划模式</Text>
              </View>
            </If>
          </View>
        }>
          <View style={{...row,gap:6,height:41,paddingLeft:10,paddingRight:4,paddingTop:4}}>
            <Text style={{...muted(12),flex:1}}>已选 {picked().length} / 4</Text>
            <Button id="cancel-team" label="取消" action={dismiss}/>
            <View role="button" focusVisibleStyle={ring(true)} testID="apply-team" accessibilityLabel="完成" disabled={!picked().length||c.pending()}
              style={{...center,borderRadius:14,height:28,paddingHorizontal:15,backgroundColor:t().ink,opacity:picked().length&&!c.pending()?1:.35}}
              hoverStyle={{opacity:.86}} onPress={apply}>
              <Text style={text(13,540,t().paper)}>完成</Text>
            </View>
          </View>
        </If>
      </Sheet>
    </If>
  </View>;
}
