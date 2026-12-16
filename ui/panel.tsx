import {barHeight,controlsInset} from "./windowBar";
import {FlowPanel} from "./workflow";
import {Inspector} from "./memory";
import {tools} from "./workbench";
import {Overlay,type ViewRef} from "nsh";
import { View, Text, Scroll, signal, computed, untracked, PanResponder, windowSize } from "nsh";
import { ComparisonPanel } from "./team";
import { Files } from "./editor";
import { DiffView } from "nsh/base";
import { Window } from "nsh/desktop";
import { type Client, type Activity, type Tab, request, nameOf, folderName } from "./client";
import { Button, Icon, IconButton, Empty, row, theme as t, text, muted } from "./common";

type Props={c:Client};
const patchOf=(a:Activity)=>a.data.body.slice(a.data.body.indexOf("\n")+1);
const stats=(s:string)=>{
  const lines=s.split("\n").slice(2);
  return "+"+lines.filter(l=>l.startsWith("+")).length+"  −"+lines.filter(l=>l.startsWith("-")).length;
};
function Changes(props:Props){
  const {c}=props;
  const focus=c.focusEvent,checked=signal<number[]>([]),split=signal(false);
  const current=computed(()=>c.changes().find(a=>a.id===focus())??c.changes().at(-1));
  const chosen=computed(()=>checked().length?c.changes().filter(a=>checked().includes(a.id)):current()?[current()!]:[]);
  const other=computed(()=>c.stream().find(x=>x.turn===current()?.turn)?.harness==="codex"?"claude":"codex");
  function review(){
    if(c.draft().trim()||c.materials().length){c.error.set("请先处理输入框中的草稿和附件");return;}
    if(chosen().reduce((sum,a)=>sum+patchOf(a).length,0)>260000){c.error.set("补丁总长度超限，请减少选择");return;}
    c.select(other());c.permission("read");
    c.pin(chosen().map(a=>({kind:"diff",session:c.sid(),id:a.id})));
    c.draft.set("Review 刚才的实现，重点审查所选变更。请按严重程度列出问题、位置和修复建议。");
    c.floating.set(false);
  }
  return <If when={current()} else={<Empty icon="file_diff" title="暂无变更" detail="这里会保留本会话每次工具写入的实际补丁。"/>}>{file=>
    <View style={{flex:1,minHeight:0}}>
      <View style={{...row,paddingHorizontal:17,paddingVertical:10}}>
        <Text style={{...muted(12,500),flex:1}}>本会话 · {c.changes().length} 次修改</Text>
        <View role="button" onPress={()=>split.update(v=>!v)} style={{padding:4}}>
          <Text style={muted(12)}>{split()?"切换到单栏":"并排查看"}</Text>
        </View>
      </View>
      <Scroll style={{maxHeight:142,flexShrink:0}} contentStyle={{paddingHorizontal:9,paddingBottom:10}}>
        <Each of={c.changes()} key={a=>a.id}>{a=>
          <View style={{...row,height:34,gap:6,borderRadius:8,paddingHorizontal:7,backgroundColor:a().id===file().id?t().faint:"transparent"}}>
            <View role="button" accessibilityLabel={"选择 "+a().data.path} onPress={()=>{
              checked.update(items=>items.includes(a().id)?items.filter(x=>x!==a().id):[...items,a().id]);
            }} style={{width:15,height:15,borderRadius:4,borderWidth:1,borderColor:t().border,backgroundColor:checked().includes(a().id)?"#345ddd":t().raised}}>
              <If when={checked().includes(a().id)}><Icon name="check" color="#ffffff" size={13}/></If>
            </View>
            <View role="button" onPress={()=>focus.set(a().id)} tooltip={a().data.path} style={{...row,gap:6,flex:1,height:32}}>
              <Text style={{...text(12,500),flex:1,numberOfLines:1}}>{a().data.path}</Text>
              <Text style={muted(11)}>#{a().turn}</Text><Text style={text(11,550,t().green)}>{stats(patchOf(a()))}</Text>
            </View>
          </View>
        }</Each>
      </Scroll>
      <View style={{height:1,backgroundColor:t().line}}/>
      <DiffView testID="patch" patch={patchOf(file())} language={file().data.path} layout={split()?"split":"unified"} lineNumbers
        fontFamily="Menlo" fontSize={12} lineHeight={21} softWrap style={{flex:1}}/>
      <View style={{...row,padding:14,borderTopWidth:1,borderColor:t().line,gap:8}}>
        <Text style={{...muted(),flex:1}}>{chosen().length} 份补丁 · 只读</Text>
        <IconButton label="打开对应文件" icon="square_pen" action={()=>c.locate(file().data.root||c.cwd()!,file().data.path)}/>
        <Button icon={other()} label={"交给 "+nameOf(other())+" 审查"} id="review" action={review} disabled={c.busy()||c.pending()}/>
      </View>
    </View>
  }</If>;
}

function Log(props:Props){
  const {c}=props;
  const opened=c.focusEvent;
  return <View style={{flex:1}}>
    <View style={{...row,padding:14}}>
      <Text style={{...muted(12,550),flex:1}}>执行记录</Text>
      <Button icon="terminal" label="打开系统终端" action={()=>void c.act("terminal",{session:c.sid(),cwd:c.cwd()})}/>
    </View>
    <Scroll style={{flex:1}} contentStyle={{padding:12,gap:8}}>
      <Each of={c.events().slice().reverse()} key={e=>e.id}>{e=>
        <View style={{backgroundColor:t().fill,borderRadius:10,padding:12,gap:10}}>
          <View role="button" onPress={()=>opened.set(opened()===e().id?0:e().id)} style={{...row,gap:8}}>
            <Icon name={e().kind==="action"?"activity":e().data.ok?"check":"circle_alert"} color={e().data.ok?t().green:t().orange} size={14}/>
            <Text style={{...text(12,500),flex:1}}>{e().data.label}</Text><Text style={muted(11)}>#{e().turn}</Text>
            <Icon name={opened()===e().id?"chevron_down":"chevron_right"} size={13}/>
          </View>
          <If when={opened()===e().id&&e().data.body}>
            <View selectable><Text style={{...text(12,400,t().copy),fontFamily:"Menlo",lineHeight:19}}>{e().data.body}</Text></View>
          </If>
        </View>
      }</Each>
    </Scroll>
  </View>;
}
import {Git} from "./repository";
function Contents(props:Props){
  const {c}=props;
  const menu=signal(false);
  let anchor!:ViewRef;
  const last=computed(()=>c.trail().at(-1)?.tab);
  const active=()=>tools[c.tab()];
  const previous=()=>last()==="flow"?"画布":tools[last()!]?.label||"";
  return <View style={{flex:1,minWidth:0,backgroundColor:t().paper}}>
    <View desktop={{windowDrag:true}} style={{...row,height:c.floating()?44:barHeight,
      paddingLeft:!c.floating()&&!c.visibleSide()&&(c.compactPanel()||c.dockLeft())?controlsInset(88):10,paddingRight:9,gap:2,borderBottomWidth:1,borderColor:t().line}}>
      <If when={last()}><View testID="tool-back" role="button" accessibilityLabel={"返回"+previous()} onPress={c.returnTool} style={{...row,padding:5,gap:4,borderRadius:8}} hoverStyle={{backgroundColor:t().hover}}>
        <Icon name="chevron_left" size={15}/><Text style={muted(12,500)}>返回{previous()}</Text>
      </View></If>
      <View role="button" testID="tool-switch" ref={v=>anchor=v} onPress={()=>menu.set(!menu())} accessibilityLabel="切换工具" style={{...row,height:32,gap:6,paddingHorizontal:8,borderRadius:9}} hoverStyle={{backgroundColor:t().hover}}>
        <Icon name={active().icon} color={t().ink}/><Text style={text(13,550)}>{active().label}</Text><Icon name="chevron_down" size={12}/>
      </View>
      <If when={menu()}>
        <Overlay anchor={anchor} placement="bottom" align="start" offset={6} margin={10} onCancel={()=>menu.set(false)} onPressOutside={()=>menu.set(false)} style={{padding:6,width:228,borderRadius:15,backgroundColor:t().raised,borderWidth:1,borderColor:t().border,boxShadow:t().shadow}}>
          <Each of={Object.keys(tools) as Tab[]}>{k=>
            <View role="button" testID={"tab-"+k()} disabled={!c.cwd()&&["files","git"].includes(k())} onPress={()=>{menu.set(false);c.show(k())}} style={{...row,gap:10,padding:9,borderRadius:8,opacity:(!c.cwd()&&["files","git"].includes(k()))?.45:1,backgroundColor:k()===c.tab()?t().fill:"transparent"}} hoverStyle={{backgroundColor:t().hover}}>
              <Icon name={tools[k()].icon}/><Text style={{...text(13),flex:1}}>{tools[k()].label}</Text>
              <If when={k()===c.tab()}><Icon name="check" color={t().blue}/></If>
            </View>
          }</Each>
          <View style={{height:1,backgroundColor:t().line,margin:5}}/>
          <If when={!c.floating()}><Button id="move-panel" label={c.dockLeft()?"停靠到右侧":"停靠到左侧"} action={()=>{menu.set(false);c.dockLeft.update(v=>!v)}}/></If>
          <Button id="detach" icon="external_link" label={c.floating()?"放回主窗口":"移至独立窗口"} action={()=>{menu.set(false);c.maximized.set(false);c.floating.update(v=>!v)}}/>
        </Overlay>
      </If>
      <View style={{flex:1}}/>
      <If when={!c.floating()}><IconButton id="expand-panel" icon={c.maximized()?"shrink":"expand"} label={c.maximized()?"还原工作面板":"放大工作面板"} action={()=>c.maximized.update(v=>!v)}/></If>
      <IconButton id="close-panel" icon="x" label="收起工作面板" action={c.closePanel}/>
    </View>
    <If when={c.tab()==="flow"}><FlowPanel c={c}/></If>
    <If when={c.tab()==="context"}><Inspector c={c}/></If>
    <If when={c.tab()==="diff"}>
      <If when={c.nodeChange()} else={<If when={c.compareGroup()} else={<Changes c={c}/>}>{g=><ComparisonPanel c={c} g={g()}/>}</If>}>
        <If when={c.nodePatch()} else={<Empty title="无法读取这份差异" icon="file_diff" detail="请返回画布核对运行记录。"/>}>{change=>
          <View style={{flex:1}}>
            <View style={{...row,gap:9,padding:12}}>
              <Text style={{...text(13,540),flex:1,numberOfLines:1}}>{change().title} · {change().path}</Text>
              <If when={change().path&&change().root}><Button id="patch-file" label="打开文件" action={()=>c.locate(change().root!,change().path)}/></If>
            </View>
            <DiffView testID="node-patch" patch={change().patch} language={change().path} layout="unified" lineNumbers fontFamily="Menlo" fontSize={12} lineHeight={21} softWrap style={{flex:1}}/>
          </View>
        }</If>
      </If>
    </If>
    <If when={c.tab()==="log"}><Log c={c}/></If>
    <If when={c.tab()==="files"}><Files c={c}/></If>
    <If when={c.tab()==="git"}><Git c={c}/></If>
  </View>;
}
export function Panel(props:Props){
  const {c}=props;
  const width=c.panelWidth;
  const actual=c.paneSize;
  let start=412;
  const pan=PanResponder.create({onStartShouldSetPanResponder:()=>true,onPanResponderGrant:()=>{start=actual()},
    onPanResponderMove:(_,s)=>width.set(Math.max(328,start+(c.dockLeft()?s.dx:-s.dx)))});
  return <View style={{display:c.visiblePanel()?"flex":"none",width:actual(),flexDirection:c.dockLeft()?"row-reverse":"row"}}>
    <If when={c.visiblePanel()}>
      <If when={!c.compactPanel()}><View {...pan.panHandlers} style={{width:6,cursor:"col-resize",alignItems:"center",backgroundColor:t().paper}} hoverStyle={{backgroundColor:t().faint}}>
        <View style={{width:1,flex:1,backgroundColor:t().border}}/>
      </View></If>
      <Contents c={c}/>
    </If>
    <If when={c.floating()}>
      <Window id="workspace" title={"Legato · "+folderName(c.cwd()||"")} defaultSize={{width:700,height:690}} minSize={{width:412,height:450}}
        onClosePress={()=>c.floating.set(false)}>{()=><Contents c={c}/>}</Window>
    </If>
  </View>;
}

