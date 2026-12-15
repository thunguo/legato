import { View, Text, Scroll, signal, computed, untracked, PanResponder, windowSize } from "nsh";
import { ComparisonPanel } from "./team";
import { Editor, DiffView } from "nsh/base";
import { Window } from "nsh/desktop";
import { type Client, type Activity, type Tab, request, nameOf, folderName } from "./client";
import { Button, Icon, IconButton, Empty, row, theme as t, text, muted } from "./common";

type Props={c:Client};
const tabs:Record<Tab,string>={diff:"变更",files:"文件",log:"执行",git:"Git"};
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
    for(const a of chosen())c.attach("Diff "+a.id+" · "+a.data.path,patchOf(a));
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
        <Button icon={other()} label={"交给 "+nameOf(other())+" 审查"} id="review" action={review} disabled={c.busy()||c.pending()}/>
      </View>
    </View>
  }</If>;
}

type Item={path:string;folder:boolean};
type Buffer={path:string;original:string;value:string};
function Files(props:Props){
  const {c}=props;
  const dir=signal("."),items=signal<Item[]>([]),error=signal("");
  const path=computed(()=>c.cwd()??"");
  const editor=computed(()=>c.editors()[path()]);
  const put=(v:Buffer|undefined)=>c.editors.set({...c.editors(),[path()]:v});
  const dirty=()=>editor()?.original!==editor()?.value;
  const args=()=>({session:c.sid(),cwd:c.cwd()});
  let token=0;
  async function list(name:string){
    const n=++token;error.set("");
    try{
      const rows=await request<Item[]>("files",{...args(),path:name});
      if(n===token){dir.set(name);items.set(rows);}
    }catch(e){error.set((e as Error).message)}
  }
  function open(entry:Item){
    if(entry.folder){void list(entry.path);return;}
    void c.act("read",{...args(),path:entry.path},(value:string)=>put({value,path:entry.path,original:value}));
  }
  function save(){
    const f=editor();if(!f||!dirty())return;
    void c.act("save",{...args(),path:f.path,before:f.original,text:f.value},()=>{
      put({...f,original:f.value});
    });
  }
  untracked(()=>void list("."));
  return <View style={{flex:1}}>
    <If when={editor()} else={
      <View style={{flex:1}}>
        <View style={{...row,padding:10,gap:6}}>
          <If when={dir()!=="."}><IconButton label="上一级" icon="chevron_left" action={()=>void list(dir().split("/").slice(0,-1).join("/")||".")}/></If>
          <Text style={{...muted(12,500),flex:1,marginLeft:6,numberOfLines:1}}>{dir()==="."?folderName(path()):dir()}</Text>
          <IconButton label="刷新文件" icon="rotate_ccw" size={14} action={()=>void list(dir())}/>
        </View>
        <If when={error()}><Text style={{...muted(),padding:14}}>{error()}</Text></If>
        <Scroll style={{flex:1}} contentStyle={{paddingHorizontal:10,paddingBottom:12}}>
          <Each of={items()} key={f=>f.path}>{f=>
            <View role="button" onPress={()=>open(f())} hoverStyle={{backgroundColor:t().hover}} style={{...row,height:32,gap:8,paddingHorizontal:9,borderRadius:8}}>
              <Icon name={f().folder?"folder":"file_diff"} size={15}/>
              <Text style={{...text(13),flex:1,numberOfLines:1}}>{folderName(f().path)}</Text>
              <If when={c.editors()[path()]?.path===f().path}><Text style={muted()}>已打开</Text></If>
            </View>
          }</Each>
        </Scroll>
      </View>
    }>{f=>
      <View style={{flex:1}}>
        <View style={{...row,gap:5,padding:10}}>
          <If when={!dirty()}><IconButton icon="chevron_left" label="返回文件列表" action={()=>put(undefined)}/></If>
          <Text style={{...text(12,500),flex:1,numberOfLines:1}}>{dirty()?"● ":""}{f().path}</Text>
          <If when={dirty()}>
            <Button label="撤销修改" action={()=>put({...f(),value:f().original})}/>
            <Button label="保存" primary disabled={c.pending()} action={save}/>
          </If>
          <If when={!dirty()}><Button icon="paperclip" label="引用" action={()=>{c.attach(f().path,f().value);c.floating.set(false);}}/></If>
        </View>
        <Editor value={f().value} language={f().path} fontFamily="Menlo" fontSize={12} lineHeight={20} readOnly={c.pending()}
          softWrap style={{flex:1}} onChange={e=>put({...f(),value:e.value})}/>
      </View>
    }</If>
  </View>;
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
function Git(props:Props){
  const {c}=props;
  const status=signal("正在读取…");
  async function load(){
    try{status.set(await request<string>("status",{session:c.sid(),cwd:c.cwd()})||"工作区干净");}
    catch(e){status.set((e as Error).message);}
  }
  untracked(()=>void load());
  return <View style={{flex:1,padding:16,gap:14}}>
    <View style={{...row,gap:7}}><Icon name="git_branch"/><Text style={{...text(13,550),flex:1}}>工作区状态</Text>
      <IconButton icon="rotate_ccw" label="刷新 Git 状态" size={14} action={()=>void load()}/></View>
    <Scroll style={{flex:1}}><View selectable><Text style={{...text(12),fontFamily:"Menlo",lineHeight:21}}>{status()}</Text></View></Scroll>
  </View>;
}

function Contents(props:Props){
  const {c}=props;
  return <View style={{flex:1,backgroundColor:t().paper}}>
    <View style={{...row,height:c.floating()?44:58,paddingHorizontal:10,gap:2,borderBottomWidth:1,borderColor:t().line}}>
      <Each of={Object.keys(tabs) as Tab[]}>{tab=>
        <View testID={"tab-"+tab()} role="button" onPress={()=>c.tab.set(tab())} hoverStyle={{backgroundColor:t().hover}}
          style={{paddingVertical:6,paddingHorizontal:10,borderRadius:8,backgroundColor:tab()===c.tab()?t().fill:"transparent"}}>
          <Text style={text(12,tab()===c.tab()?600:450,tab()===c.tab()?t().ink:t().muted)}>{tabs[tab()]}</Text>
        </View>
      }</Each>
      <View style={{flex:1}}/>
      <IconButton icon={c.floating()?"panel_right":"external_link"} label={c.floating()?"放回主窗口":"在独立窗口打开"} action={()=>c.floating.update(v=>!v)} size={15}/>
      <IconButton icon="x" label="关闭工作面板" action={()=>{c.floating.set(false);c.panel.set(false);}}/>
    </View>
    <If when={c.tab()==="diff"}><If when={c.compareGroup()} else={<Changes c={c}/>}>{g=><ComparisonPanel c={c} g={g()}/>}</If></If>
    <If when={c.tab()==="log"}><Log c={c}/></If>
    <If when={c.tab()==="files"}><Files c={c}/></If>
    <If when={c.tab()==="git"}><Git c={c}/></If>
  </View>;
}
export function Panel(props:Props){
  const {c}=props;
  const width=signal(412);
  const actual=computed(()=>Math.max(328,Math.min(width(),windowSize().width-(c.visibleSide()?244:0)-476)));
  let start=412;
  const pan=PanResponder.create({onStartShouldSetPanResponder:()=>true,onPanResponderGrant:()=>{start=actual()},
    onPanResponderMove:(_,s)=>width.set(Math.max(328,start-s.dx))});
  return <View style={{display:c.visiblePanel()?"flex":"none",width:actual(),flexDirection:"row"}}>
    <If when={c.visiblePanel()}>
      <View {...pan.panHandlers} style={{width:6,cursor:"col-resize",alignItems:"center",backgroundColor:t().paper}} hoverStyle={{backgroundColor:t().faint}}>
        <View style={{width:1,flex:1,backgroundColor:t().border}}/>
      </View>
      <Contents c={c}/>
    </If>
    <If when={c.floating()}>
      <Window id="workspace" title={"Legato · "+folderName(c.cwd()||"")} defaultSize={{width:700,height:690}} minSize={{width:358,height:380}}
        onClosePress={()=>c.floating.set(false)}>{()=><Contents c={c}/>}</Window>
    </If>
  </View>;
}

