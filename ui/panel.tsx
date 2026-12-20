import { radii, actionLayout, codeMetrics, diffStyles } from "./design";
import { Button as ActionButton, Checkbox } from "nsh-longbridge";

import {ExecutionLog} from "./executionView";
import {reveal} from "./surfaces";
import { Button, Icon, IconButton, Empty, row, theme as t, text, muted } from "./common";
import {Results} from "./results";
import {barHeight,controlsInset} from "./windowBar";
import {FlowPanel} from "./workflow";
import {DiscussionRoomPanel} from "./discussionRoom";
import {CompareDetailPanel} from "./compareView";
import {WorkflowStepPanel} from "./livingPlan";
import {Inspector} from "./memory";
import {toolLabel,tools} from "./workbench";
import {tr} from "./i18n/index.ts";
import {menuTrigger,NavigationMenu,type MenuRow} from "./navigationMenu";
import { View, Text, Scroll, signal, computed, PanResponder } from "nsh";
import { ComparisonPanel } from "./team";
import { Files } from "./editor";
import { DiffView } from "nsh/base";
import { Window } from "nsh/desktop";
import { type Client, type Activity, type Tab, nameOf, folderName } from "./client";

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
        <ActionButton variant="ghost" size="sm" onPress={()=>split.update(v=>!v)}
      style={[actionLayout.stack, {padding:4}]}>
          <Text style={muted(12)}>{split()?"切换到单栏":"并排查看"}</Text>
        </ActionButton>
      </View>
      <Scroll style={{maxHeight:142,flexShrink:0}} contentStyle={{paddingHorizontal:9,paddingBottom:10}}>
        <Each of={c.changes()} key={a=>a.id}>{a=>
          <View style={{...row,height:34,gap:6,borderRadius:radii.field,paddingHorizontal:7,backgroundColor:a().id===file().id?t().faint:"transparent"}}>
            <Checkbox checked={checked().includes(a().id)} accessibilityLabel={"选择 "+a().data.path}
              onChange={({checked:on})=>checked.update(items=>on?[...items,a().id]:items.filter(x=>x!==a().id))}/>
            <ActionButton variant="ghost" size="sm" onPress={()=>focus.set(a().id)} tooltip={a().data.path}
      style={[actionLayout.row, {...row,gap:6,flex:1,height:32}]}>
              <Text style={{...text(12,500),flex:1,numberOfLines:1}}>{a().data.path}</Text>
              <Text style={muted(11)}>#{a().turn}</Text><Text style={text(11,550,t().success)}>{stats(patchOf(a()))}</Text>
            </ActionButton>
          </View>
        }</Each>
      </Scroll>
      <View style={{height:1,backgroundColor:t().line}}/>
      <DiffView {...codeMetrics} styles={diffStyles()} testID="patch" patch={patchOf(file())} language={file().data.path} layout={split()?"split":"unified"} lineNumbers softWrap style={{flex:1}}/>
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
  return <View style={{flex:1}}>
    <View style={{...row,padding:14}}>
      <Text style={{...muted(12,500),flex:1}}>本会话 · {c.events().length} 条记录</Text>
      <Button icon="terminal" label="打开系统终端" action={()=>void c.act("terminal",{session:c.sid(),cwd:c.cwd()})}/>
    </View>
    <ExecutionLog c={c}/>
  </View>;
}
import {Git} from "./repository";
function Contents(props:Props){
  const {c}=props;
  const menu=menuTrigger(),appear=reveal(220);
  function toolsMenu():MenuRow[]{
    const items:MenuRow[]=(Object.keys(tools) as Tab[]).map(k=>({
      id:"tab-"+k,label:toolLabel(k),icon:tools[k].icon,selected:c.tab()===k,
      disabled:!c.cwd()&&["files","git"].includes(k),hint:!c.cwd()&&["files","git"].includes(k)?tr("先关联项目","Link a project first"):undefined,action:()=>c.show(k)
    }));
    if(!c.floating())items.push({id:"move-panel",label:c.dockLeft()?tr("停靠到右侧","Dock Right"):tr("停靠到左侧","Dock Left"),divider:true,icon:"panel_left",action:()=>c.dockLeft.update(v=>!v)});
    items.push({id:"detach",label:c.floating()?tr("放回主窗口","Dock to Window"):tr("移至独立窗口","Pop Out Window"),icon:"external_link",divider:c.floating(),action:()=>{c.maximized.set(false);c.floating.update(v=>!v)}});
    return items;
  }
  const last=computed(()=>c.trail().at(-1)?.tab);
  const active=()=>tools[c.tab()];
  const previous=()=>last()==="flow"?tr("画布","Canvas"):last()?toolLabel(last()!):"";
  return <View style={{...appear(),flex:1,minWidth:0,backgroundColor:t().paper}}>
    <View desktop={{windowDrag:true}} style={{...row,height:c.floating()?44:barHeight,
      paddingLeft:!c.floating()&&!c.visibleSide()&&(c.compactPanel()||c.dockLeft())?controlsInset(88):10,paddingRight:9,gap:2,borderBottomWidth:1,borderColor:t().line}}>
      <If when={last()}><ActionButton variant="ghost" size="sm" testID="tool-back" accessibilityLabel={tr("返回","Back to ")+previous()} onPress={c.returnTool}
      style={[actionLayout.row, {...row,padding:5,gap:4}]}>
        <Icon name="chevron_left" size={15}/><Text style={muted(12,500)}>{tr("返回","Back ")}{previous()}</Text>
      </ActionButton></If>
      <ActionButton variant="ghost" size="sm" testID="tool-switch" ref={menu.ref} onPress={menu.toggle} accessibilityLabel={tr("切换工具","Switch Tool")} expanded={menu.open()}
      style={[actionLayout.row, {...row,height:32,gap:6,paddingHorizontal:8,backgroundColor:menu.open()?t().faint:"transparent"}]}>
        <Icon name={active().icon} color={t().ink}/><Text style={text(13,550)}>{c.tab()==="diff"&&!c.nodePatch()&&c.resultPlace().turn?tr("任务结果","Result"):toolLabel(c.tab())}</Text><Icon name="chevron_down" size={12}/>
      </ActionButton>
      <If when={menu.open()}><NavigationMenu trigger={menu} items={toolsMenu()} width={224}/></If>
      <View style={{flex:1}}/>
      <If when={!c.floating()}><IconButton id="expand-panel" icon={c.maximized()?"shrink":"expand"} label={c.maximized()?tr("还原工作面板","Restore Panel"):tr("放大工作面板","Maximize Panel")} action={()=>c.maximized.update(v=>!v)}/></If>
      <IconButton id="close-panel" icon="x" label={tr("收起工作面板","Close Panel")} action={c.closePanel}/>
    </View>
    <If when={c.tab()==="room"}><DiscussionRoomPanel c={c}/></If>
    <If when={c.tab()==="flow"}>
      <If when={c.activeWorkflowRunId()} else={<FlowPanel c={c}/>}>
        {rid=>
          <View style={{flex:1,minHeight:0}}>
            <View style={{...row,paddingHorizontal:12,paddingVertical:6,borderBottomWidth:1,borderColor:t().line,gap:8}}>
              <Text style={{...muted(11.5,520),flex:1}}>{tr("工作流步骤产物与断点续跑","Workflow Step Artifacts & Resume")}</Text>
              <ActionButton variant="ghost" size="xs" testID="wf-switch-canvas" onPress={()=>c.activeWorkflowRunId.set("")}>
                {tr("切换画布","Open Canvas")}
              </ActionButton>
            </View>
            <WorkflowStepPanel c={c} runId={rid()}/>
          </View>
        }
      </If>
    </If>
    <If when={c.tab()==="context"}><Inspector c={c}/></If>
    <If when={c.tab()==="diff"}>
      <If when={c.activeCompareRunId()} else={
        <If when={c.nodeChange()} else={<If when={c.compareGroup()} else={<Results c={c}><Changes c={c}/></Results>}>{g=><ComparisonPanel c={c} g={g()}/>}</If>}>
          <If when={c.nodePatch()} else={<Empty title="无法读取这份差异" icon="file_diff" detail="请返回画布核对运行记录。"/>}>{change=>
            <View style={{flex:1}}>
              <View style={{...row,gap:9,padding:12}}>
                <Text style={{...text(13,540),flex:1,numberOfLines:1}}>{change().title} · {change().path}</Text>
                <If when={change().path&&change().root}><Button id="patch-file" label="打开文件" action={()=>c.locate(change().root!,change().path)}/></If>
              </View>
              <DiffView {...codeMetrics} styles={diffStyles()} testID="node-patch" patch={change().patch} language={change().path} layout="unified" lineNumbers softWrap style={{flex:1}}/>
            </View>
          }</If>
        </If>
      }>{rid=><CompareDetailPanel c={c} runId={rid()}/>}</If>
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
    onPanResponderMove:(_,s)=>{
      const {minPanel,maxPanel}=c.splitRoom();
      width.set(Math.min(maxPanel,Math.max(minPanel,start+(c.dockLeft()?s.dx:-s.dx))));
    }});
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

