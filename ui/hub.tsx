import {radii} from "./design";
import {AlertDialog,AlertDialogAction,AlertDialogCancel,AlertDialogContent,AlertDialogDescription,AlertDialogFooter,AlertDialogHeader,AlertDialogTitle,Checkbox,Tabs,TabsContent,TabsList,TabsTrigger} from "nsh-longbridge";
import { FormEntry, QuietButton as Chip } from "./formControls";
import {PageHeading} from "./surfaces";
import {AgentChecks,AgentRow,Quiet} from "./agentChecks";
import { View, Text, Scroll, signal, computed, effect, cleanup } from "nsh";

import {type Client,type Profile,request,folderName,nameOf} from "./client";
import { Button, Icon, row, text, muted, theme as t } from "./common";

type Props={c:Client};
type Extension={name:string;kind:"skill"|"mcp";targets:string[];on:boolean;path:string;args:string[]};
type Source={enabled?:boolean;program?:string;name:string;kind:string;origin:string;path:string;scope?:string};
type Rule={name:string;keyword:string;target:string};
type Config={extensions:Extension[];profiles:Profile[];rules:Rule[];preferred:string;classifier:string;fallback:string};
type Settings={native:Source[];config:{doc:Config;rev:number;undo:number};effective:{doc:Config}};
type Change={op:string;name?:string;targets?:string[];target?:string;path?:string;args?:string[];model?:string;effort?:string;access?:string;prompt?:string;toggle?:boolean;remove?:boolean;preferred?:string;classifier?:string;fallback?:string;allowFallback?:boolean;only?:string[];place?:string;origin?:string;replace?:boolean};
type Preview={op:string;change:Change;rev:number;scope:string;skill?:string;on?:boolean;conflicts:string[];before?:Extension;restore?:Config;dest?:string};
const wrap={...row,gap:7,flexWrap:"wrap"} as const;
const line=()=>({gap:8,paddingVertical:13,borderBottomWidth:1,borderColor:t().line});
const names:Record<string,string>={rule:"路由规则",skill:"Skill",mcp:"MCP",profile:"执行者配置",routing:"自动路由",undo:"撤销上次修改","install-native":"安装到技能目录","remove-native":"卸载技能"};
const skillOrder=["codex","claude","opencode","antigravity","kimi","pi","dsh","共享"];
const originName=(id:string)=>id==="共享"?"共享":nameOf(id);
function SkillCatalog(p:{c:Client;root:string;settings:Settings;origin:string;setOrigin:(id:string)=>void;open:(op:string,v?:Partial<Change>)=>void;check:(v:Change)=>void;reset:()=>void}){
 const scope=()=>p.root?"project":"home";
 const native=()=>p.settings.native.filter(item=>(item.scope||"home")===scope());
 const copies=()=>p.settings.config.doc.extensions;
 const ids=computed(()=>{
  const found=new Set<string>();
  for(const item of native())found.add(item.origin);
  for(const item of copies())for(const target of item.targets||[])found.add(target);
  const ordered=skillOrder.filter(id=>found.has(id));
  for(const id of found)if(!ordered.includes(id))ordered.push(id);
  return ordered;
 });
 effect(()=>{const list=ids();if(!list.includes(p.origin))p.setOrigin(list[0]||"")});
 const drop=signal<Preview|null>(null);
 const current=()=>ids().includes(p.origin)?p.origin:ids()[0]||"";
 const skills=()=>native().filter(item=>item.origin===current()&&item.kind==="skill");
 const servers=()=>native().filter(item=>item.origin===current()&&item.kind==="mcp");
 const assigned=()=>copies().filter(item=>current()!=="共享"&&item.targets?.includes(current()));
 function askRemove(item:Source){
  void p.c.act("hub",{action:"preview",cwd:p.root,change:{op:"remove-native",name:item.name,origin:item.origin,path:item.path}},out=>drop.set(out));
 }
 function commitRemove(){
  const v=drop();if(!v)return;
  void p.c.act("hub",{action:"apply",change:v.change,preview:v,cwd:p.root,confirm:true},()=>{drop.set(null);p.reset()});
 }
 return <View style={{gap:12}}>
  <Help value="已启用的副本每次派发都会附带。输入 $技能名 只让这一轮使用该技能。卸载会在确认后删除本机技能目录。"/>
  <If when={!ids().length}><Help value={p.root?"这个项目目录里还没有技能或 MCP。":"还没有发现技能或 MCP。"}/></If>
  <If when={ids().length}>
   <Tabs value={current()} onChange={e=>p.setOrigin(e.value)}>
    <TabsList variant="line" size="sm" accessibilityLabel="按执行者查看技能" overflow="menu">
     <Each of={ids()}>{id=><TabsTrigger value={id()} textValue={originName(id())}>{originName(id())}</TabsTrigger>}</Each>
    </TabsList>
    <TabsContent value={current()}>
     <View style={{gap:4,paddingTop:8}}>
      <If when={assigned().length}>
       <Text style={text(13,600)}>已分配</Text>
       <Each of={assigned()}>{item=>
        <View style={line()}>
         <View style={wrap}>
          <Text style={{...text(14,560),flex:1,numberOfLines:1}}>{item().name}</Text>
          <Chip id={"toggle-"+item().kind+"-"+item().name} label={item().on?"已启用":"已停用"} on={item().on} action={()=>p.check({op:item().kind,name:item().name,toggle:true})}/>
          <Chip label="编辑" action={()=>p.open(item().kind,{...item(),place:"copy"})}/>
          <Chip label="移除" action={()=>p.check({op:item().kind,name:item().name,remove:true})}/>
         </View>
         <Help value={item().targets.map(originName).join("、")}/>
        </View>
       }</Each>
      </If>
      <If when={skills().length}>
       <Text style={{...text(13,600),marginTop:assigned().length?8:0}}>本机技能</Text>
       <Each of={skills()}>{item=>
        <View style={line()}>
         <View style={wrap}>
          <Text style={{...text(14,560),flex:1,numberOfLines:1}}>{item().name}</Text>
          <Chip id={"assign-native-"+item().name} label="分配" action={()=>p.open("skill",{name:item().name,path:item().path,place:"copy",origin:item().origin,targets:[item().origin==="共享"?p.c.target()==="auto"?"codex":p.c.target():item().origin]})}/>
          <Chip id={"remove-native-"+item().name} label="卸载" action={()=>askRemove(item())}/>
         </View>
         <Help value={item().path}/>
        </View>
       }</Each>
      </If>
      <If when={servers().length}>
       <Text style={{...text(13,600),marginTop:8}}>本机 MCP</Text>
       <Each of={servers()}>{item=>
        <View style={line()}>
         <View style={wrap}>
          <Text style={{...text(14,560),flex:1,numberOfLines:1}}>{item().name}</Text>
          <Text style={muted(12)}>{item().enabled===true?"已启用":item().enabled===false?"已停用":"状态未知"}</Text>
          <Chip label={item().program?"分配":"新建副本"} action={()=>p.open("mcp",{name:item().name,path:item().program||""})}/>
         </View>
         <Help value={item().path}/>
        </View>
       }</Each>
      </If>
     </View>
    </TabsContent>
   </Tabs>
  </If>
  <AlertDialog open={!!drop()} onOpenChange={e=>{if(!e.open&&e.reason!=="select")drop.set(null)}}>
   <AlertDialogContent size="sm">
    <AlertDialogHeader>
     <AlertDialogTitle>{"卸载 "+(drop()?.change.name||"技能")}</AlertDialogTitle>
     <AlertDialogDescription>{"确认后删除目录 "+(drop()?.dest||"")+"。技能文件会从这台电脑移除，不能撤销。"}</AlertDialogDescription>
    </AlertDialogHeader>
    <AlertDialogFooter>
     <AlertDialogCancel>取消</AlertDialogCancel>
     <AlertDialogAction variant="destructive" onPress={commitRemove}>删除目录</AlertDialogAction>
    </AlertDialogFooter>
   </AlertDialogContent>
  </AlertDialog>
 </View>;
}

const toggle=(a:string[],x:string)=>a.includes(x)?a.filter(i=>i!==x):[...a,x];
function Help(p:{value:string}){return <Text style={{...muted(12),lineHeight:18}}>{p.value}</Text>}
function Agents(p:Props){
 const selected=signal("");
 const agent=computed(()=>p.c.data().hub.find(a=>a.id===selected()));
 return <If when={agent()} else={<AgentList c={p.c} open={id=>selected.set(id)}/>}>
   {a=><AgentChecks c={p.c} agent={a()} back={()=>selected.set("")}/>}
 </If>;
}
function AgentList(p:Props&{open:(id:string)=>void}){
 const {c}=p,inspect=signal(false),title=signal(""),path=signal(""),args=signal(""),width=signal(640);
 function add(){
  void c.act("hub",{action:"add",title:title(),path:path().trim(),args:args().split("\n").filter(Boolean)},()=>{
    inspect.set(false);title.set("");path.set("");args.set("");
  });
 }
 return <View style={{gap:5}} onLayout={e=>width.set(e.bounds.size.width)}>
   <View style={{...row,gap:8,marginBottom:10,flexWrap:"wrap"}}>
    <View style={{flex:1,minWidth:115}}><PageHeading title="本机执行者"/></View>
    <Quiet id="refresh-agents" label="重新检测" icon="rotate_ccw" action={()=>void c.refresh(true)}/>
    <Quiet id="add-acp" label="添加 ACP" icon="plus" action={()=>inspect.set(!inspect())}/>
   </View>
   <If when={inspect()}>
    <View style={{...line(),gap:10}}>
     <FormEntry id="acp-title" value={title()} change={v=>title.set(v)} placeholder="执行者名称"/>
     <FormEntry id="acp-path" value={path()} change={v=>path.set(v)} placeholder="可执行程序的绝对路径"/>
     <FormEntry id="acp-args" height={78} value={args()} change={v=>args.set(v)} placeholder="启动参数，每行一个。无需参数时留空"/>
     <Help value="仅添加可信任的程序。连接时会在本机启动它，可使用本机登录和网络。参数保存在本地，请勿在此填写密钥。"/>
     <View style={wrap}><Button id="confirm-acp" primary label="添加入口" disabled={!title().trim()||!path().trim()||c.pending()} action={add}/><Chip label="取消" action={()=>inspect.set(false)}/></View>
    </View>
   </If>
   <View style={{height:1,backgroundColor:t().line,marginBottom:2}}/>
   <Each of={c.data().hub} key={a=>a.id}>{a=>
    <AgentRow agent={a()} width={width()} open={()=>p.open(a().id)}/>
   }</Each>
 </View>;
}
function summary(v:Change){
 if(v.op==="routing")return "首选 "+(nameOf(v.preferred||"")||"无")+"　分类 "+(nameOf(v.classifier||"")||"关闭")+"　备用 "+(nameOf(v.fallback||"")||"关闭");
 return [v.name,v.op==="profile"||v.op==="rule"?nameOf(v.target||""):"",v.args?.join(" "),v.prompt,v.model,v.access==="ask"?"询问":"",v.only?.join("、")].filter(Boolean).join(" · ");
}
function Manage(p:Props&{tab:string;root:string}){
 const {c}=p,info=signal<Settings|null>(null),form=signal(""),change=signal<Change>({op:""}),preview=signal<Preview|null>(null);
 const data=()=>info()!.config.doc,working=()=>c.pending(),rev=signal(0);
 let alive=true;
 cleanup(()=>{alive=false});
 effect(()=>{
  rev();const root=p.root;
  void request<Settings>("hub",{action:"settings",cwd:root}).then(v=>{if(alive)info.set(v)}).catch(e=>c.error.set(e.message));
 });
 function patch(d:Partial<Change>){change.set({...change(),...d});preview.set(null)}
 function open(op:string,v:Partial<Change>={}){
  const doc=info()?.effective.doc;
  const current=c.target()==="auto"||op==="mcp"&&c.target()==="pi"?"codex":c.target();
  change.set({op,targets:op==="skill"||op==="mcp"?[current]:undefined,target:op==="profile"||op==="rule"?current:undefined,access:"read",args:[],preferred:doc?.preferred,classifier:doc?.classifier,fallback:doc?.fallback,...v});
  form.set(op);preview.set(null);
 }
 const origin=signal("");
 function check(v:Change){
   const install=v.op==="skill"&&!v.toggle&&!v.remove&&v.place!=="copy";
   const next=install?{...v,op:"install-native",origin:v.origin||origin()||"codex"}:v;
   change.set(next);
   void c.act("hub",{action:"preview",change:next,cwd:p.root},out=>preview.set(out));
 }
 function reset(){preview.set(null);form.set("");rev.update(n=>n+1)}
 function apply(){
  const v=preview();if(!v)return;
  void c.act("hub",{action:"apply",change:v.change,preview:v,cwd:p.root,confirm:true},reset)
 }
 const newOp=()=>p.tab==="执行者配置"?"profile":p.tab==="自动路由"?"rule":"skill";
 const rows=()=>newOp()==="rule"?data().rules:newOp()==="profile"?data().profiles:data().extensions;
 return <View style={{gap:14}}>
  <View style={wrap}>
   <Text style={{...text(16,600),flex:1}}>{p.tab}</Text>
   <If when={info()?.config.undo}><Chip id="hub-undo" label="撤销上次修改" action={()=>check({op:"undo"})}/></If>
   <If when={newOp()==="skill"}><Button id="new-mcp" label="添加 MCP" action={()=>open("mcp")}/></If>
   <If when={newOp()==="rule"}><Button id="route-settings" label="路由偏好" action={()=>open("routing")}/></If>
   <Button id={"new-"+newOp()} icon="plus" label={newOp()==="skill"?"安装技能":newOp()==="rule"?"添加规则":"新建配置"} action={()=>open(newOp(),newOp()==="skill"?{place:"native",origin:origin()||"codex"}:{})}/>
  </View>
  <If when={preview()}>{v=>
    <View style={{...line(),gap:10}}>
     <Text style={text(16,580)}>{(v().change.remove?"移除":v().change.toggle?v().on?"启用":"停用":v().before?"更新":"")+names[v().op]+" · "+(p.root?folderName(p.root):"全局")}</Text>
     <Text style={text(14,530)}>{summary(v().change)}</Text>
     <If when={v().change.path}><Help value={v().change.path||""}/></If>
     <Each of={v().change.targets||[]}>{id=>
      <View style={{...row,gap:10,paddingVertical:6}}>
       <Icon name={id()} size={18}/><Text style={{...text(13,520),flex:1}}>{nameOf(id())}</Text>
       <Help value={v().op==="skill"?"下次派发时加入上下文":id()==="codex"||id()==="claude"?"每次调用需审批":"询问模式 · 交由原生工具调用"}/>
      </View>
     }</Each>
     <If when={v().before}><Help value={"原配置 · "+(v().before?.targets?.map(nameOf).join("、")||"仅替换本条")}/></If>
     <If when={v().skill}><Scroll style={{maxHeight:184,borderRadius:radii.field,backgroundColor:t().fill}} contentStyle={{padding:12}}><Text style={{...text(13,400,t().copy),lineHeight:20}}>{v().skill}</Text></Scroll></If>
     <If when={v().restore}><Help value={"恢复到上次修改之前 · "+[...v().restore!.profiles,...(v().restore!.rules||[]),...v().restore!.extensions].map(x=>x.name).join("、")}/></If>
     <Each of={v().conflicts}>{x=><Text style={text(13,500,t().warning)}>{x()}</Text>}</Each>
     <Help value={v().op==="remove-native"?"将删除上面的技能目录，不能撤销。":v().op==="install-native"?"写入该执行者自己的技能目录。":"仅更新 Legato 内的分配。不会覆盖或删除原生配置文件。"}/>
     <If when={v().dest}><Help value={v().dest||""}/></If>
     <View style={wrap}><Button id="hub-apply" label={v().conflicts.length?"确认冲突并应用":"确认应用"} primary disabled={working()} action={apply}/><Chip label="返回" action={()=>preview.set(null)}/></View>
    </View>
  }</If>
  <If when={form()&&!preview()}>
   <View style={{...line(),gap:10}}>
    <If when={form()!=="routing"} else={
     <View style={{gap:10}}>
      <Each of={["preferred","classifier","fallback"] as const}>{key=>
       <View style={{gap:3}}>
        <Text style={text(13,570)}>{key()==="preferred"?"默认首选":key()==="classifier"?"可选分类执行者":"只读任务的备用执行者"}</Text>
        <View style={wrap}><Chip label="关闭" on={!change()[key()]} action={()=>patch({[key()]:""})}/>
         <Each of={c.agents()}>{h=><Chip id={key()+"-"+h()} label={nameOf(h())} on={change()[key()]===h()} action={()=>patch({[key()]:h()})}/>}</Each>
        </View>
       </View>
      }</Each>
      <Help value="分类由你手动发起，只发送当前正文和候选 ID。只读任务遇到明确额度限制或发送前入口失效，且未发生工具操作时，才会尝试一次备用派发。结果未知时停止。"/>
      <If when={change().fallback}><Checkbox testID="allow-fallback" checked={!!change().allowFallback} onChange={e=>patch({allowFallback:e.checked})}>允许在上述条件下调用备用执行者</Checkbox></If>
     </View>
    }>
      <FormEntry id="hub-name" value={change().name||""} placeholder={form()==="rule"?"消息关键词，如 审查":"名称"} change={name=>patch({name})}/>
      <If when={form()==="skill"||form()==="mcp"} else={
       <View style={wrap}><Each of={c.agents()}>{h=><Chip id={"choose-"+h()} label={nameOf(h())} on={change().target===h()} action={()=>patch({target:h(),model:"",effort:"",access:"read",only:undefined})}/>}</Each></View>
      }>
       <If when={form()==="skill"}>
        <View style={wrap}>
         <Chip id="hub-dest-native" label="装到技能目录" on={change().place!=="copy"} action={()=>patch({place:"native"})}/>
         <Chip id="hub-dest-copy" label="导入为副本" on={change().place==="copy"} action={()=>patch({place:"copy"})}/>
        </View>
        <If when={change().place!=="copy"}>
         <View style={wrap}><Each of={skillOrder}>{id=><Chip id={"hub-origin-"+id()} label={originName(id())} on={(change().origin||"codex")===id()} action={()=>patch({origin:id()})}/>}</Each></View>
         <Help value={change().origin==="pi"?"Pi 启动时不读取技能目录。文件写好后，只有输入 $技能名 的这一轮会附带正文；要每次附带，请导入为副本并启用。":"确认后写入所选目录的 skills/技能名/SKILL.md。替换已有目录前会再次说明。"}/>
        </If>
       </If>
       <FormEntry id="hub-path" value={change().path||""} placeholder={form()==="skill"?"SKILL.md 的绝对路径":"可信任的本地 MCP 程序绝对路径"} change={path=>patch({path})}/>
       <If when={form()==="mcp"}>
        <FormEntry id="hub-args" height={78} value={change().args?.join("\n")||""} placeholder="每行一个启动参数，不要填写密钥" change={value=>patch({args:value.split("\n")})}/>
        <Help value="仅用于询问权限。Codex 与 Claude Code 每次调用前询问，ACP 将服务交给所选原生工具。仅启用你信任的程序。"/>
       </If>
       <If when={form()!=="skill"||change().place==="copy"}>
        <View style={wrap}><Each of={c.agents().filter(h=>form()!=="mcp"||h!=="pi")}>{h=>
         <Chip id={"assign-"+h()} label={nameOf(h())} on={change().targets?.includes(h())} action={()=>patch({targets:toggle(change().targets||[],h())})}/>
        }</Each></View>
       </If>
      </If>
      <If when={form()==="profile"}>
       <FormEntry id="profile-prompt" height={78} placeholder="此配置的工作要求" value={change().prompt||""} change={prompt=>patch({prompt})}/>
       <FormEntry id="profile-model" placeholder="可选模型 ID，留空使用原生默认值" value={change().model||""} change={model=>patch({model})}/>
       <If when={["codex","claude"].includes(change().target||"")}><View style={wrap}><Each of={["","low","medium","high","xhigh","max"]}>{e=><Chip label={e()||"默认强度"} on={(change().effort||"")===e()} action={()=>patch({effort:e()})}/>}</Each></View></If>
       <View style={wrap}><Each of={change().target==="pi"?["read"]:["read","ask"]}>{k=><Chip label={k()==="read"?"只读":"写入前询问"} on={change().access===k()} action={()=>patch({access:k()})}/>}</Each></View>
       <View style={wrap}><Chip label="全部已分配扩展" on={!change().only} action={()=>patch({only:undefined})}/>
        <Each of={info()?.effective.doc.extensions.filter(x=>x.targets.includes(change().target||""))||[]}>{e=><Chip label={e().name} on={change().only?.includes(e().name)} action={()=>patch({only:toggle(change().only||[],e().name)})}/>}</Each>
       </View>
      </If>
    </If>
    <View style={wrap}><Button id="hub-preview" label="预览变更" primary disabled={working()} action={()=>check(change())}/><Chip label="取消" action={reset}/></View>
   </View>
  </If>
  <If when={preview()||form()?null:info()}>{settings=>
   <View style={{gap:5}}>
    <If when={newOp()==="rule"}>
     <Help value={summary({op:"routing",...settings().effective.doc})}/>
     <Help value="手动指定优先。自动模式先核对权限和连接，再依次匹配关键词、首选与项目使用记录。新规则优先。"/>
    </If>
    <If when={newOp()!=="skill"&&!rows().length}><Help value={"当前范围没有"+p.tab+"。"+(p.root?"未配置的选项沿用全局设置。":"")}/></If>
    <If when={newOp()!=="skill"}>
    <Each of={rows() as (Profile|Extension|Rule)[]}>{x=>{
     const entry=()=>x() as Extension&Profile;
     const op=()=>entry().kind||newOp();
     return <View style={line()}>
      <View style={wrap}>
       <Text style={{...text(14,560),flex:1}}>{x().name}</Text>
       <Chip label="编辑" action={()=>open(op(),{...entry()})}/><Chip label="移除" action={()=>check({op:op(),name:x().name,remove:true})}/>
      </View>
      <Help value={[names[op()],entry().targets?.map(nameOf).join("、")||nameOf(entry().target),entry().model,entry().path].filter(Boolean).join(" · ")}/>
     </View>;
    }}</Each>
    </If>
    <If when={newOp()==="skill"}><SkillCatalog c={c} root={p.root} settings={settings()} origin={origin()} setOrigin={origin.set} open={open} check={check} reset={reset}/></If>
   </View>
  }</If>
 </View>
}
const tabs=["执行者","执行者配置","Skills 与 MCP","自动路由"];
export function HubSection(p:Props&{tab:string}){
 const {c}=p,tab=()=>p.tab,local=signal(false);
 const folder=computed(()=>local()&&c.cwd()||"");
 return <If when={tab()==="执行者"} else={
     <View style={{gap:10}}>
       <If when={c.cwd()}><View style={wrap}><Chip label="全局" on={!local()} action={()=>local.set(false)}/><Chip label={"当前项目 · "+folderName(c.cwd()||"")} on={local()} action={()=>local.set(true)}/></View></If>
       <Each of={[tab()+"@"+folder()]} key={x=>x}>{_key=><Manage c={c} tab={tab()} root={folder()}/>}</Each>
     </View>
   }><Agents c={c}/></If>;
}
export function Hub(p:Props){
 const {c}=p,tab=signal(tabs[0]);
 return <Scroll style={{flex:1}} contentStyle={{padding:28,paddingTop:14,paddingBottom:64}}>
  <View style={{width:"100%",maxWidth:722,alignSelf:"center",gap:18}}>
   <View style={wrap}><View style={{flex:1,minWidth:115}}><PageHeading title="执行者与扩展"/></View><Chip label="个人记忆" action={()=>c.go("personal")}/></View>
   <View style={{...wrap,paddingBottom:9,borderBottomWidth:1,borderColor:t().line}}>
    <Each of={tabs}>{v=><Chip id={"hub-"+v()} label={v()} on={tab()===v()} action={()=>tab.set(v())}/>}</Each>
   </View>
   <HubSection c={c} tab={tab()}/>
  </View>
 </Scroll>
}
