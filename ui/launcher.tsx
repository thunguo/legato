import {View,Text,signal,computed,effect,untracked,cleanup,windowSize} from "nsh";
import {Input} from "nsh/base";
import {type Client,request} from "./client";
import {Icon,text,muted,theme as t,row} from "./common";
import {Option} from "./deliveryControls";

type Item={title:string;kind:string;run:()=>void};
type Hit={session:number;title:string;text:string};
export function Launcher(p:{c:Client}){
 const {c}=p,query=signal(""),current=signal(0),files=signal<string[]>([]),history=signal<string[]>([]),hits=signal<Hit[]>([]);
 const root=c.cwd(),space=c.desk().id,session=c.sid(),only=computed(()=>c.launcher()==="files");
 const args={root,cwd:root,_space:space,session};
 const close=()=>c.launcher.set("");
 const repo=(name:string,oid="")=>{c.go("chat");c.wf.open.set(false);c.repoPage.set(name);c.commitJump.set(oid);c.show("git")};
 let timer=0,serial=0;
 untracked(()=>{
  if(!root)return;
  void request<string[]>("git",{...args,action:"files"}).then(list=>files.set(list)).catch(async()=>{
   const list=await request<{path:string;folder:boolean}[]>("files",{...args,path:"."});
   files.set(list.filter(f=>!f.folder).map(f=>f.path))
  }).catch(()=>{});
  void request<string>("git",{...args,action:"log"}).then(v=>history.set(v.split("\n").filter(Boolean))).catch(()=>{})
 });
 effect(()=>{
  const q=query().trim(),n=++serial;clearTimeout(timer);hits.set([]);current.set(0);
  if(!q||only())return;
  timer=setTimeout(()=>{void request<Hit[]>("desk",{action:"search",query:q,_space:space}).then(h=>{if(n===serial)hits.set(h)}).catch(()=>{})},180)
 });
 cleanup(()=>{clearTimeout(timer);serial++});
 const items=computed(()=>{
  const q=query().trim().toLowerCase(),list:Item[]=[];
  const add=(title:string,kind:string,run:()=>void)=>{if((title+" "+kind).toLowerCase().includes(q))list.push({title,kind,run})};
  if(!only()){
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
   for(const s of c.data().sessions)if(!s.hidden&&!s.archived)add(s.title,"会话",()=>c.switchTo(s.session));
   for(const h of hits())if(!list.some(i=>i.kind==="会话"&&i.title===h.title))list.push({title:h.title+" · "+h.text.slice(0,50),kind:"消息",run:()=>c.switchTo(h.session)});
   for(const line of history()){const oid=line.match(/\b[0-9a-f]{6,40}\b/)?.[0];if(oid)add(line,"提交",()=>repo("历史",oid))}
  }
  if(root)for(const path of files()){add(path,"文件",()=>{c.go("chat");c.wf.open.set(false);c.locate(root,path)});if(list.length>150)break}
  return list
 });
 const limit=computed(()=>Math.min(9,Math.max(4,Math.floor((windowSize().height-260)/46))));
 const offset=computed(()=>Math.max(0,current()-limit()+1));
 const run=(i:number)=>{const item=items()[i];if(item){close();item.run()}};
 return <View style={{position:"absolute",top:0,bottom:0,left:0,right:0,alignItems:"center",paddingTop:78}}>
  <View onPress={close} style={{position:"absolute",top:0,bottom:0,left:0,right:0,backgroundColor:"#00000035"}}/>
  <View captureKeys={["Escape","ArrowUp","ArrowDown"]} onKeyDown={e=>{
   if(e.key==="Escape")close();
   if(e.key==="ArrowUp"||e.key==="ArrowDown")current.update(i=>Math.max(0,Math.min(items().length-1,i+(e.key==="ArrowUp"?-1:1))))
  }} style={{width:564,padding:9,borderRadius:18,borderWidth:1,borderColor:t().border,backgroundColor:t().raised,boxShadow:"0 16px 55px #00000024"}}>
   <View style={{...row,paddingHorizontal:10,gap:9,borderBottomWidth:1,borderColor:t().line,marginBottom:6}}>
    <Icon name="search" size={17} color={t().muted}/>
    <Input testID="palette-query" autoFocus autoCorrect={false} value={query()} onChange={e=>query.set(e.value)} onSubmit={()=>run(current())}
     placeholder={only()?"搜索项目文件":"搜索命令、会话、文件或提交"} style={{...text(16),height:46,flex:1}}/>
    <View role="button" onPress={close}><Text style={muted(12)}>Esc</Text></View>
   </View>
   <Each of={items().slice(offset(),offset()+limit())}>{(v,i)=>
    <Option label={v().title} hint={v().kind} id={"palette-"+i()} active={current()===i()+offset()} action={()=>run(i()+offset())}/>
   }</Each>
   <View style={{...row,padding:9}}><Text style={muted(11)}>{items().length?"↑ ↓ 选择    ↵ 打开    ·    "+(current()+1)+" / "+items().length:only()&&!root?"请先选择项目":"没有匹配结果"}</Text></View>
  </View>
 </View>
}
