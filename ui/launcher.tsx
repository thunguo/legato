import { signal, computed, windowSize } from "nsh";
import { Dialog, DialogContent } from "nsh-longbridge";
import {type Client,request,folderName} from "./client";
import {toggleLocale,tr} from "./i18n/index.ts";
import {v2ProbeAgents} from "./v2Bridge";
import {SearchPanel,lookup,type SearchItem} from "./searchPanel";

type Hit={turn:number|null;matches:number[];session:number;title:string;text:string|null};
export function Launcher(p:{c:Client}){
 const {c}=p,query=signal("");
 const root=c.cwd(),space=c.desk().id,session=c.sid(),only=computed(()=>c.launcher()==="files");
 const search=computed(()=>c.launcher()==="search");
 const args={root,cwd:root,_space:space,session};
 const close=()=>c.launcher.set("");
 const nested=signal(false);
 const repo=(name:string,oid="")=>{c.go("chat");c.repoPage.set(name);c.commitJump.set(oid);c.show("git")};
 const files=lookup<string>(()=>!search()&&root?root:"",async()=>{
   try{return await request<string[]>("git",{...args,action:"files"})}
   catch{
     const list=await request<{path:string;folder:boolean}[]>("files",{...args,path:"."});
     return list.filter(f=>!f.folder).map(f=>f.path);
   }
 },0);
 const history=lookup<string>(()=>!only()&&!search()&&root?root:"",async()=>{
   const log=await request<string>("git",{...args,action:"log"});
   return log.split("\n").filter(Boolean);
 },0);
 const messages=lookup<Hit>(()=>only()?"":query(),
   q=>request<Hit[]>("desk",{action:"search",query:q,_space:space}));
 const hits=messages.values;
 const items=computed(()=>{
  const q=query().trim().toLowerCase(),list:SearchItem[]=[];
  const add=(title:string,kind:string,run:()=>void,id=kind+":"+title)=>{
    if(!(title+" "+kind).toLowerCase().includes(q))return;
    if(kind==="文件")list.push({id,title:folderName(title),kind,path:title,detail:title,run});
    else list.push({id,title,kind,run});
  };
  if(!only()&&!search()){
   add("新会话","⌘N",()=>c.switchTo(0,null));
   if(root)add("在当前项目新建会话","项目",()=>c.switchTo(0,root));
   if(session){
    add("任务与进度","当前会话",()=>{c.go("chat");c.organizer.set("goals")});
    add("查看步骤与接管设置","当前会话",()=>{c.go("chat");c.organizer.set("tasks")});
    add("消息队列","当前会话",()=>{c.go("chat");c.organizer.set("queue")});
    add("分支与检查点","恢复",()=>c.manage("检查点"));
    add("关联项目","当前会话",()=>c.manage());
   }
   add(c.focusMode()?tr("切换到工程模式","Switch to Engineering Mode"):tr("切换到专注模式","Switch to Focus Mode"),tr("视图","View"),()=>c.setFocusMode(!c.focusMode()));
   add(tr("切换语言 (English / 简体中文)","Switch Language (中文 / English)"),tr("偏好","Preferences"),toggleLocale);
   add(tr("重新检测执行者","Re-probe Agents"),tr("执行者","Agents"),()=>void v2ProbeAgents().then(()=>c.refresh(true)));
   add("本轮上下文","⇧⌘I",()=>{c.go("chat");c.inspector()});
   add("收件箱","⌘I",()=>c.go("inbox"));
   add("新建工作流","画布",()=>c.planWith(0));
   if(root){
    add("快速打开文件","⌘P",()=>c.launcher.set("files"));
    for(const name of ["变更","历史","分支","协作","权限"])add("Git · "+name,name==="协作"?"GitHub / GitLab":"工作面板",()=>repo(name));
    add(c.consoleOpen()?"隐藏终端":"打开终端","终端",()=>{c.go("chat");c.consoleOpen.update(v=>!v)});
    add("工作面板移至"+(c.dockLeft()?"右侧":"左侧"),"布局",()=>{c.go("chat");c.show(c.tab());c.dockLeft.update(v=>!v)})
   }
   add("规则与记忆","⇧⌘M",()=>c.openSettings("记忆"));add("执行者与工具","设置",()=>c.openSettings("执行者"));
   for(const f of c.wf.items())add(f.title,"工作流",()=>c.openFlow(f.id),"workflow:"+f.id);
  }
  if(!only()){
   const sessions=search()?c.sessions():c.data().sessions.filter(s=>!s.hidden&&!s.archived);
   const visible=new Set(sessions.map(s=>s.session));
   for(const path of c.projects())if(q&&path.toLowerCase().includes(q))
    list.push({id:"project:"+path,title:folderName(path),kind:"项目",path,run:()=>c.openProject(path)});
   for(const s of sessions){
    if(q&&!(s.title+" "+(s.cwd||"")).toLowerCase().includes(q))continue;
    list.push({id:"session:"+s.session,title:s.title,kind:"会话",path:s.cwd||undefined,run:()=>c.switchTo(s.session)});
   }
   if(!q&&search())for(const path of c.projects())
    list.push({id:"project:"+path,title:folderName(path),kind:"项目",path,run:()=>c.openProject(path)});
   for(const h of hits()){
    const turn=h.turn;
    if(!turn||!visible.has(h.session))continue;
    list.push({id:"message:"+h.session+":"+turn,title:h.title,detail:h.text?.slice(0,110),kind:"消息",
      run:()=>c.jumpTurn(h.session,turn,h.matches,query())});
   }
   for(const line of history.values()){const oid=line.match(/\b[0-9a-f]{6,40}\b/)?.[0];if(oid)add(line,"提交",()=>repo("历史",oid))}
  }
  if(root&&!search())for(const path of files.values()){add(path,"文件",()=>{c.go("chat");c.locate(root,path)});if(list.length>150)break}
  return list
 });
 const error=()=>messages.failed()?"消息搜索失败":files.failed()?"无法读取项目文件":history.failed()?"提交记录不可用":"";
 function retry(){
   for(const source of [messages,files,history])if(source.failed())source.retry();
 }
 // Dialog traps Tab and restores the previous focus. The search field owns Escape during IME.
 return <Dialog accessibilityLabel={search()?"搜索":"命令面板"} closeOnEscape={!nested()}
   open onOpenChange={e=>{if(!e.open)close()}}>
   <DialogContent placement="top" showCloseButton={false} style={{width:Math.min(554,windowSize().width-24),padding:0}}>
   <SearchPanel id={search()?"query":"palette-query"} query={query} items={items()} close={close} nested={nested.set}
     placeholder={only()?"搜索项目文件":search()?"搜索会话、项目或消息":"搜索命令、会话、文件或提交"}
     scopes={only()?[]:search()?["会话","项目","消息"]:["命令","会话","项目","消息","工作流",...(root?["文件","提交"]:[])]}
     empty={only()?root?"暂无可打开的文件":"请先选择项目":undefined}
     busy={messages.busy()||files.busy()||history.busy()} error={error()} retry={retry}/>
   </DialogContent>
 </Dialog>;
}
