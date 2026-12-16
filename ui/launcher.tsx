import {View,Text,signal,computed,effect,untracked,cleanup,windowSize,keymap,Scroll,type ScrollRef,type InputRef} from "nsh";
import {Input} from "nsh/base";
import {type Client,request,folderName} from "./client";
import {Icon,text,muted,theme as t,row} from "./common";
import type {IconName} from "./icons";

type Item={title:string;kind:string;run:()=>void;path?:string};
const symbols:Record<string,IconName>={项目:"folder",会话:"clock_3",消息:"corner_down_right",文件:"files",工作流:"workflow",提交:"git_branch",设置:"settings",终端:"terminal"};
const rowHeight=39;
type Hit={turn?:number;matches:number[];session:number;title:string;text:string};
export function Launcher(p:{c:Client}){
 const {c}=p,query=signal(""),current=signal(0),files=signal<string[]>([]),history=signal<string[]>([]),hits=signal<Hit[]>([]);
 const root=c.cwd(),space=c.desk().id,session=c.sid(),only=computed(()=>c.launcher()==="files");
 const search=computed(()=>c.launcher()==="search");
 let results:ScrollRef|undefined,input:InputRef|undefined;
 const args={root,cwd:root,_space:space,session};
 const close=()=>c.launcher.set("");
 const composing=signal(false);
 const repo=(name:string,oid="")=>{c.go("chat");c.repoPage.set(name);c.commitJump.set(oid);c.show("git")};
 let timer=0,serial=0;
 untracked(()=>{
  if(!root||search())return;
  void request<string[]>("git",{...args,action:"files"}).then(list=>files.set(list)).catch(async()=>{
   const list=await request<{path:string;folder:boolean}[]>("files",{...args,path:"."});
   files.set(list.filter(f=>!f.folder).map(f=>f.path))
  }).catch(()=>{});
  void request<string>("git",{...args,action:"log"}).then(v=>history.set(v.split("\n").filter(Boolean))).catch(()=>{})
 });
 effect(()=>{
  const q=query().trim(),n=++serial;results?.scrollTo({y:0,animated:false});clearTimeout(timer);hits.set([]);current.set(0);
  if(!q||only())return;
  timer=setTimeout(()=>{void request<Hit[]>("desk",{action:"search",query:q,_space:space}).then(h=>{if(n===serial)hits.set(h)}).catch(()=>{})},180)
 });
 cleanup(()=>{clearTimeout(timer);serial++});
 const items=computed(()=>{
  const q=query().trim().toLowerCase(),list:Item[]=[];
  const add=(title:string,kind:string,run:()=>void)=>{if((title+" "+kind).toLowerCase().includes(q))list.push({title,kind,run})};
  if(!only()&&!search()){
   add("新会话","⌘N",()=>c.switchTo(0,root));
   add("收件箱","⌘I",()=>c.go("inbox"));
   add("新建工作流","画布",()=>c.planWith(0));
   if(root){
    add("快速打开文件","⌘P",()=>c.launcher.set("files"));
    for(const name of ["变更","历史","分支","协作","权限"])add("Git · "+name,name==="协作"?"GitHub / GitLab":"工作面板",()=>repo(name));
    add(c.consoleOpen()?"隐藏终端":"打开终端","终端",()=>{c.go("chat");c.consoleOpen.update(v=>!v)});
    add("工作面板移至"+(c.dockLeft()?"右侧":"左侧"),"布局",()=>{c.go("chat");c.show(c.tab());c.dockLeft.update(v=>!v)})
   }
   add("自动化","规则",()=>c.go("automation"));add("执行者与工具","设置",()=>c.go("hub"));add("个人记忆","设置",()=>c.go("personal"));
   for(const f of c.wf.items())add(f.title,"工作流",()=>c.openFlow(f.id));
  }
  if(!only()){
   const sessions=search()?c.sessions():c.data().sessions.filter(s=>!s.hidden&&!s.archived);
   const shown=new Set<number>();
   for(const path of c.projects())if(q&&path.toLowerCase().includes(q))
    list.push({title:folderName(path),kind:"项目",path,run:()=>c.openProject(path)});
   for(const s of sessions){
    if(q&&!(s.title+" "+(s.cwd||"")).toLowerCase().includes(q))continue;
    if(q&&hits().some(h=>h.session===s.session&&h.turn))continue;
    shown.add(s.session);
    list.push({title:s.title,kind:"会话",path:s.cwd||undefined,run:()=>c.switchTo(s.session)});
   }
   if(!q&&search())for(const path of c.projects())
    list.push({title:folderName(path),kind:"项目",path,run:()=>c.openProject(path)});
   for(const h of hits())if(!shown.has(h.session)&&sessions.some(s=>s.session===h.session)){
    shown.add(h.session);
    list.push({title:h.title+" · "+h.text.slice(0,50),kind:"消息",run:()=>h.turn?c.jumpTurn(h.session,h.turn,h.matches,query()):c.switchTo(h.session)});
   }
   for(const line of history()){const oid=line.match(/\b[0-9a-f]{6,40}\b/)?.[0];if(oid)add(line,"提交",()=>repo("历史",oid))}
  }
  if(root&&!search())for(const path of files()){add(path,"文件",()=>{c.go("chat");c.locate(root,path)});if(list.length>150)break}
  return list
 });
 const limit=computed(()=>Math.min(9,Math.max(4,Math.floor((windowSize().height-218)/rowHeight))));
 const run=(i:number)=>{const item=items()[i];if(item){close();item.run()}};
 function move(step:number){
   const n=Math.max(0,Math.min(items().length-1,current()+step));
   current.set(n);
   results?.scrollTo({y:Math.max(0,n-Math.floor(limit()/2))*rowHeight,animated:false});
 }
 function clear(){query.set("");input?.focus()}
 // The native text input handles its own key events. Scope list navigation to this panel.
 effect(()=>{
   if(composing())return;
   return keymap.bind({escape:close,up:()=>move(-1),down:()=>move(1)},{when:"always",forFocus:true});
 });
 return <View style={{position:"absolute",top:0,bottom:0,left:0,right:0,alignItems:"center",paddingTop:Math.min(128,windowSize().height*0.13)}}>
  <View onPress={close} style={{position:"absolute",top:0,bottom:0,left:0,right:0,backgroundColor:"#00000025"}}/>
  <View testID="search-panel" style={{width:554,padding:7,borderRadius:18,borderWidth:1,borderColor:t().border,backgroundColor:t().raised,boxShadow:"0 16px 55px #00000024"}}>
   <View style={{...row,paddingHorizontal:11,gap:11,height:50,borderBottomWidth:1,borderColor:t().line,marginBottom:6}}>
    <Icon name="search" size={18} color={t().muted}/>
    <Input ref={v=>input=v} testID={search()?"query":"palette-query"} autoFocus autoCorrect={false} onCompositionChange={e=>composing.set(e.composing)} value={query()} onChange={e=>query.set(e.value)} onSubmit={()=>run(current())}
     placeholder={only()?"搜索项目文件":search()?"搜索会话、项目或消息":"搜索命令、会话、文件或提交"}
     style={{...text(16),height:40,flex:1,backgroundColor:"transparent",borderWidth:0,padding:0,placeholderColor:t().muted,caretColor:t().blue}}/>
    <View role="button" accessibilityLabel="结束搜索" onPress={close} style={{padding:5,borderRadius:6}} hoverStyle={{backgroundColor:t().hover}}><Text style={muted(12)}>Esc</Text></View>
   </View>
   <If when={items().length} else={
    <View style={{height:114,alignItems:"center",justifyContent:"center",gap:9}}>
     <Text style={muted(14)}>{only()&&!root?"请先选择项目":query().trim()?"没有匹配结果":"暂无会话或项目"}</Text>
     <If when={query()}><View role="button" testID="clear-search" onPress={clear}><Text style={text(13,500,t().blue)}>清空搜索</Text></View></If>
    </View>
   }>
    <Scroll ref={v=>results=v} style={{height:Math.min(limit(),items().length)*rowHeight}}>
     <Each of={items()}>{(v,i)=>
      <View role="button" accessibilityLabel={v().title} accessibilityState={{selected:current()===i()}} testID={"palette-"+i()}
        tooltip={v().path||v().title} onPress={()=>run(i())} hoverStyle={{backgroundColor:t().hover}}
        style={{...row,paddingHorizontal:11,height:rowHeight,borderRadius:10,gap:11,backgroundColor:current()===i()?t().faint:"transparent"}}>
       <Icon name={symbols[v().kind]||"arrow_right"} size={16} color={current()===i()?t().blue:t().muted}/>
       <Text style={{...text(14,current()===i()?530:430),flex:1,numberOfLines:1}}>{v().title}</Text>
       <Text style={{...muted(12),maxWidth:155,numberOfLines:1}}>{v().path&&v().kind==="会话"?folderName(v().path!):v().kind}</Text>
      </View>
     }</Each>
    </Scroll>
    <View style={{...row,paddingHorizontal:11,paddingTop:10,paddingBottom:5}}>
     <Text style={{...muted(11),flex:1}}>↑ ↓ 选择　 ↵ 打开</Text>
     <Text style={muted(11)}>{current()+1} / {items().length}</Text>
    </View>
   </If>
  </View>
 </View>
}
