import {design} from "./design";
import {commandMenu} from "./navigationMenu";
import {maskExcerpt,terminalReply} from "./workbench";
import {View,Text,Scroll,signal,computed,cleanup,untracked,effect,PanResponder,windowSize} from "nsh";
import {Terminal,type TerminalRef,Input} from "nsh/base";
import {Window} from "nsh/desktop";
import {fieldFocus,Icon,IconButton,Button,ring,motion,text,muted,row,theme as t} from "./common";
import {type Client,request,folderName,nameOf} from "./client";
import {field} from "./deliveryControls";

type Tab={id:string;n:number;hold?:Hold|null};
type Hold={sid:number;turn:number;agent:string};
type Proc={pid:number;ready:boolean;private:boolean;dir:string};
type Slice=Proc&{cursor:number;text:string;done:boolean;held:boolean};
const pools=new Map<string,{tabs:Tab[];index:number;split:boolean;count:number}>();
export function Dock(p:{c:Client}){
 const {c}=p;
 return <If when={c.page()==="chat"&&c.cwd()&&c.consoleOpen()}>
  <Each of={[c.cwd()!]} key={r=>JSON.stringify([c.desk().id,r])}>{r=>
   <If when={c.terminalWindow()} else={<ProjectConsole root={r()} c={c}/>}>
    <Window id="terminal" title={"Legato · 终端 · "+folderName(r())} defaultSize={{width:810,height:440}} minSize={{width:520,height:268}} onClosePress={()=>c.terminalWindow.set(false)}>
     {()=><ProjectConsole root={r()} c={c}/>}
    </Window>
   </If>
  }</Each>
 </If>
}
function ProjectConsole(p:{c:Client;root:string}){
 const {c,root}=p,space=c.desk().id;
 const key=JSON.stringify([space,root]),pool=pools.get(key)||{tabs:[],index:0,split:false,count:0};
 pools.set(key,pool);
 const tabs=signal<Tab[]>(pool.tabs),index=signal(pool.index),split=signal(pool.split),busy=signal(false);
 const height=c.dockHeight,warn=(e:Error)=>c.error.set(e.message);
 let start=0;
 const pan=PanResponder.create({onStartShouldSetPanResponder:()=>true,onPanResponderGrant:()=>{start=height()},onPanResponderMove:(_,e)=>height.set(Math.max(172,Math.min(start-e.dy,windowSize().height-285)))});
 function choose(i:number){index.set(i);pool.index=i}
 async function add(pair=false){
  if(busy())return;busy.set(true);
  try{
   const id=await request<string>("pty",{session:c.sid(),root,_space:space,action:"new"});
   const v={id,n:++pool.count};
   pool.tabs=[...tabs(),v];tabs.set(pool.tabs);choose(pool.tabs.length-1);
   pool.split=pair;split.set(pair)
  }catch(e){warn(e as Error)}finally{busy.set(false)}
 }
 const {choose:confirmClose,Layer:CloseMenu,ref:closeAnchor}=commandMenu("close-terminal",true);
 function close(){
  const item=tabs()[index()];if(!item)return;
  confirmClose(["保留终端","关闭终端 "+item.n+" 并结束进程"],i=>{
   if(i!==1||!tabs().some(t=>t.id===item.id))return;
   void request("pty",{root,_space:space,action:"close",id:item.id}).then(()=>{
    pool.tabs=tabs().filter(t=>t.id!==item.id);tabs.set(pool.tabs);choose(Math.max(0,pool.tabs.length-1));
    if(pool.tabs.length<2){pool.split=false;split.set(false)}
   }).catch(warn)
  })
 }
 const visible=computed(()=>tabs().filter((_,i)=>i===index()||split()&&i===(index()>0?index()-1:1)));
 return <View style={{height:c.terminalWindow()?"100%":Math.min(height(),windowSize().height-280),backgroundColor:t().paper}}>
  <View {...pan.panHandlers} style={{height:6,cursor:"row-resize",borderTopWidth:1,borderColor:t().line}} hoverStyle={{backgroundColor:t().faint}}/>
  <View style={{...row,gap:5,paddingHorizontal:12,height:36}}>
   <Text style={{...muted(12,550),maxWidth:110,numberOfLines:1}} tooltip={root}>{folderName(root)}</Text>
   <Scroll horizontal style={{height:30,flex:1}} contentStyle={{...row,gap:5}}>
    <Each of={tabs()} key={v=>v.id}>{(tab,i)=>
     <View role="button" focusVisibleStyle={ring(true)} accessibilityState={{selected:index()===i()}} testID={"pty-tab-"+tab().n} onPress={()=>choose(i())} style={{...row,gap:5,borderRadius:design.radius.tag,...motion(90),backgroundColor:index()===i()?t().faint:"transparent",paddingHorizontal:9,paddingVertical:5}} hoverStyle={{backgroundColor:t().hover}}>
      <Icon name="terminal" size={12} color={index()===i()?t().blue:t().muted}/>
      <Text style={text(12,500,index()===i()?t().ink:t().muted)}>终端 {tab().n}</Text>
     </View>}
    </Each>
   </Scroll>
   <IconButton id="pty-new" label="新建终端" icon="plus" action={()=>void add()}/>
   <IconButton id="pty-split" label={split()?"收起分屏":"分屏"} icon="panel_right" color={split()?t().blue:t().muted} action={()=>{if(tabs().length<2)void add(!!tabs().length);else{pool.split=!split();split.set(pool.split)}}}/>
   <If when={tabs().length}><View ref={closeAnchor}><IconButton label="关闭当前终端…" icon="x" action={close}/><CloseMenu/></View></If>
   <IconButton id="detach-terminal" label={c.terminalWindow()?"重新停靠":"移至独立窗口"} icon={c.terminalWindow()?"panel_right":"external_link"} action={()=>c.terminalWindow.update(v=>!v)}/>
   <Button label="收起" action={()=>{c.terminalWindow.set(false);c.consoleOpen.set(false)}}/>
  </View>
  <If when={!tabs().length}><View style={{alignItems:"center",justifyContent:"center",gap:9,flex:1}}>
   <Text style={muted(13)}>本地 zsh · 输出仅在手动选取后分享</Text>
   <Button id="start-pty" label="启动终端" primary action={()=>void add()}/>
  </View></If>
  <View style={{...row,alignItems:"stretch",flex:1}}>
   <Each of={visible()} key={tab=>tab.id}>{tab=><Console c={c} root={root} item={tab()}/>}</Each>
  </View>
 </View>
}
function Console(p:{c:Client;root:string;item:Tab}){
 const {c,root,item}=p,space=c.desk().id,id=item.id;
 const cmd=<T,>(action:string,x:object={})=>request<T>("pty",{action,root,id,_space:space,...x});
 const proc=signal<Proc|null>(null),input=signal(""),ask=signal(""),problem=signal(""),lease=signal<Hold|null>(item.hold||null);
 const range=signal({start:0,end:0}),disconnected=signal(false),approving=signal(false);
 const ready=signal(false),done=signal(false),hidden=signal(false);
 const height=computed(()=>Math.max(68,(c.terminalWindow()?windowSize().height:Math.min(c.dockHeight(),windowSize().height-280))-(lease()?proposal()?154:121:91)));
 let term:TerminalRef|undefined,cursor=0,closed=false,timer=0,gen=0;
 function error(e:Error){if(!closed)problem.set(e.message)}
 function reclaim(){
  gen++;lease.set(null);void cmd("reclaim").catch(error)
 }
 async function poll(){
  if(closed)return;
  try{
   const hold=lease(),v=await cmd<Slice>("poll",{cursor});if(closed)return;
   if(term&&v.text){term.write(v.text);cursor=v.cursor}
   if(hold&&hold===lease()&&!v.held)lease.set(null);
   done.set(v.done);ready.set(v.ready);hidden.set(v.private);
   if(v.private&&proc()){input.set("");ask.set("");proc.set(null);problem.set("终端已进入私密输入，分享已取消")}
   if(v.done)return
  }catch(e){
   if(closed)return;
   disconnected.set(true);ready.set(false);proc.set(null);ask.set("");input.set("");
   if(lease())reclaim();
   error(e as Error);return;
  }
  timer=setTimeout(()=>void poll(),90)
 }
 untracked(()=>{timer=setTimeout(()=>void poll(),90)});
 effect(()=>{item.hold=lease()});
 cleanup(()=>{closed=true;clearTimeout(timer);if(item.hold&&item.hold.sid!==c.sid()){item.hold=null;reclaim()}});
 effect(()=>{const l=lease();if(l&&(l.sid!==c.sid()||l.agent!==c.target()))untracked(reclaim)});
 const turn=computed(()=>c.stream().find(t=>t.turn===lease()?.turn));
 const proposal=computed(()=>{
  const r=turn();if(r?.state!=="done")return "";
  return terminalReply(r.messages.find(m=>m.role==="assistant")?.body||"")?.command||"";
 });
 async function offer(){
  problem.set("");
  const state=await cmd<Proc>("info");if(closed||disconnected())return;if(state.private||hidden()){problem.set("前台正在交互，请先完成敏感输入");return}
  proc.set(state);input.set("");ask.set("");
 }
 function share(){
  const state=proc();if(!state||closed||hidden()||disconnected()||c.pending())return;
  const body="终端 "+item.n+" · "+state.dir+" · 进程组 "+state.pid+"\n"+input().trim();
  if(!c.sid()||c.multi()||c.target()==="auto"||c.busy()||!state.ready||state.dir!==root){
   if(!input().trim()){problem.set("请先选取要分享的输出");return}
   if(c.attach("终端 "+item.n,body)){proc.set(null);input.set("")}return
  }
  const sid=c.sid(),agent=c.target(),token=++gen;
  const prompt="请分析以下用户选中的终端材料。不要自行执行，只回复 JSON 对象，包含 reason 和 command。command 为一条项目命令及简单参数，例如 nsh check、cargo test -p app 或 pnpm run test。不要拼接 Shell，Git 仅支持 git status --short 和 git diff。没有建议时返回空字符串，由用户批准后执行。\n要求："+ask().trim()+"\n"+body;
  void c.act("send",{session:sid,harness:agent,terminal:id,text:prompt,access:"read",exclude:c.excluded(),profile:c.profile(),...c.config()},(v:{turn:number})=>{
   if(closed||token!==gen||agent!==c.target()||sid!==c.sid())return;
   input.set("");ask.set("");proc.set(null);
   void cmd("bind",{session:sid,turn:v.turn}).then(()=>{
    if(closed||disconnected()||hidden()||token!==gen||sid!==c.sid()||agent!==c.target()){void cmd("reclaim");return}
    lease.set({turn:v.turn,sid,agent})
   }).catch(error)
  })
 }
 const hand=computed(()=>!!c.sid()&&!c.multi()&&c.target()!=="auto"&&!c.busy()&&proc()?.ready&&proc()?.dir===root);
 return <View style={{flex:1,minWidth:0,paddingHorizontal:10,paddingBottom:6,borderLeftWidth:1,borderColor:t().line}}>
  <If when={proc()}>{st=>
   <Scroll style={{flex:1}} contentStyle={{gap:7}}>
    <Text style={muted(12)}>仅分享下列内容、目录和进程组 · {st().dir} · {st().pid}</Text>
    <Input focusStyle={fieldFocus()} testID="pty-share-text" placeholder="粘贴已选输出，移除令牌和个人信息…" value={input()} onChange={e=>input.set(e.value)} onSelectionChange={e=>range.set({start:e.start,end:e.end})} multiline style={field(56)}/>
    <If when={hand()}><Input focusStyle={fieldFocus()} placeholder="希望执行者检查什么？" value={ask()} onChange={e=>ask.set(e.value)} style={field()}/></If>
    <View style={{...row,gap:6,flexWrap:"wrap"}}>
     <Button id="pty-mask" label="遮盖选中内容" disabled={range().start===range().end} action={()=>{
       input.set(maskExcerpt(input(),range().start,range().end));range.set({start:0,end:0});
     }}/>
     <Button label="取消" action={()=>{input.set("");ask.set("");proc.set(null)}}/>
     <Button label={hand()?"发送给 "+nameOf(c.target())+" 并交接":"引用到草稿"} primary disabled={c.pending()||!input().trim()&&!ask().trim()} action={share}/>
    </View>
   </Scroll>
  }</If>
  <View style={{flex:1,flexDirection:"column",display:proc()?"none":"flex"}}>
   <View style={{width:"100%",height:height()}}>
    <Terminal ref={v=>term=v} testID={"terminal-"+item.n} accessibilityLabel={"本机终端 "+item.n} style={{width:"100%",height:height(),backgroundColor:t().paper}} fontFamily="Menlo" lineHeight={18} fontSize={12}
    onData={e=>{if(!lease()&&!disconnected()&&!done()&&!closed)void cmd("input",{text:e.data}).catch(error)}}
    onResize={e=>{if(!closed&&e.rows>1&&e.cols>5)void cmd("size",e).catch(error)}}/>
   </View>
   <If when={lease()&&proposal()}>
    <Scroll testID="pty-command" style={{height:56,flexShrink:1,minHeight:28,borderRadius:8,backgroundColor:t().fill}} contentStyle={{padding:7}}>
      <View selectable><Text style={{...text(12,460,t().copy),fontFamily:"Menlo",lineHeight:18}}>{proposal()}</Text></View>
    </Scroll>
   </If>
   <View style={{...row,gap:5,flexWrap:"wrap",paddingVertical:3}}>
    <Text style={{...text(11,500,lease()?t().blue:t().muted),flex:1,numberOfLines:1}}>{item.n} · {disconnected()?"连接中断":done()?"已退出":lease()?nameOf(lease()!.agent)+" 申请执行":hidden()?"本人输入 · 已暂停分享":ready()?"我在操作":"手动控制"}</Text>
    <If when={disconnected()}><Button id="pty-retry" label="重新连接" action={()=>{problem.set("");disconnected.set(false);void poll()}}/></If>
    <If when={lease()} else={<Button id={"pty-share-"+item.n} disabled={done()||hidden()||disconnected()} label="分享与接管…" action={()=>void offer().catch(error)}/>}>{l=>
     <View style={{...row,gap:5}}><If when={proposal()} else={<Text style={muted(11)}>{turn()?.state==="done"?"无可执行命令":"等待提案"}</Text>}>
      <Button id="pty-approve" label="批准本次" primary busy={approving()} disabled={hidden()||done()||disconnected()} action={()=>{
       if(approving()||lease()!==l()||!proposal())return;
       const hold=l();approving.set(true);
       void cmd("accept",{turn:hold.turn,session:hold.sid,command:proposal()}).catch(error).finally(()=>{approving.set(false);if(lease()===hold)reclaim()})
      }}/>
     </If>
     <Button label="收回控制" action={reclaim}/></View>
    }</If>
    <Button label="中断" disabled={done()||disconnected()} action={()=>{reclaim();void cmd("interrupt").catch(error)}}/>
   </View>
  </View>
  <If when={problem()}><View role="button" focusVisibleStyle={ring(true)} accessibilityLabel={"关闭错误提示 "+problem()} onPress={()=>problem.set("")}><Text style={text(12,500,t().orange)}>{problem()}</Text></View></If>
 </View>
}
