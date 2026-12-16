import {View,Text,Scroll,signal,computed,effect,cleanup} from "nsh";
import {Input} from "nsh/base";
import {type Agent,type Client,type Profile,request,folderName,nameOf,stateNames} from "./client";
import {Button,Icon,row,text,muted,theme as t} from "./common";

type Props={c:Client};
type Extension={name:string;kind:"skill"|"mcp";targets:string[];on:boolean;path:string;args:string[]};
type Source={enabled?:boolean;program?:string;name:string;kind:string;origin:string;path:string};
type Rule={name:string;keyword:string;target:string};
type Config={extensions:Extension[];profiles:Profile[];rules:Rule[];preferred:string;classifier:string;fallback:string};
type Settings={native:Source[];config:{doc:Config;rev:number;undo:number};effective:{doc:Config}};
type Change={op:string;name?:string;targets?:string[];target?:string;path?:string;args?:string[];model?:string;effort?:string;access?:string;prompt?:string;toggle?:boolean;remove?:boolean;preferred?:string;classifier?:string;fallback?:string;allowFallback?:boolean;only?:string[]};
type Preview={op:string;change:Change;rev:number;scope:string;skill?:string;on?:boolean;conflicts:string[];before?:Extension;restore?:Config};
const wrap={...row,gap:7,flexWrap:"wrap"} as const;
const line=()=>({gap:8,paddingVertical:13,borderBottomWidth:1,borderColor:t().line});
const names:Record<string,string>={rule:"路由规则",skill:"Skill",mcp:"MCP",profile:"执行者配置",routing:"自动路由",undo:"撤销上次修改"};
const toggle=(a:string[],x:string)=>a.includes(x)?a.filter(i=>i!==x):[...a,x];
function Help(p:{value:string}){return <Text style={{...muted(12),lineHeight:18}}>{p.value}</Text>}
function Chip(p:{id?:string;label:string;active?:boolean;action:()=>void}){
 return <View role="button" testID={p.id} accessibilityLabel={p.label} onPress={()=>p.action()}
   style={{borderRadius:8,backgroundColor:p.active?t().faint:"transparent",paddingHorizontal:9,height:30,justifyContent:"center"}}
   hoverStyle={{backgroundColor:p.active?t().faint:t().hover}}>
    <Text style={text(13,p.active?570:450,p.active?t().blue:t().copy)}>{p.label}</Text>
 </View>;
}
function Field(p:{id:string;value:string;placeholder:string;set:(x:string)=>void;large?:boolean}){
 return <Input testID={p.id} value={p.value} placeholder={p.placeholder} multiline={!!p.large} submitBehavior={p.large?"newline":"submit"}
  style={{...text(14),lineHeight:20,height:p.large?78:36,borderWidth:1,borderColor:t().border,borderRadius:9,paddingHorizontal:10,paddingVertical:8,backgroundColor:t().raised,placeholderColor:t().muted}}
  focusStyle={{borderColor:t().blue}} onChange={e=>p.set(e.value)}/>;
}
function Agents(p:Props){
 const {c}=p,active=signal(""),inspect=signal(false),title=signal(""),path=signal(""),args=signal(""),remove=signal(""),working=signal("");
 function probe(id:string){
  working.set(id);
  void c.act("hub",{action:"probe",id},result=>{
   if(result.state==="ready") c.dismissHarnessCallout();
  }).finally(()=>working.set(""));
 }
 function add(){
  void c.act("hub",{action:"add",title:title(),path:path().trim(),args:args().split("\n").filter(Boolean)},v=>{active.set(v.id);inspect.set(false);title.set("");path.set("");args.set("");});
 }
 const detail=(a:Agent)=>a.limited?"最近遇到额度限制，自动推荐将跳过 15 分钟 · 可重新检查":a.path?(a.protocol==="native"?"原生接口":a.protocol==="rpc"?"Pi RPC":"ACP")+(a.cap?.version?" · "+a.cap.version:"")+(a.cap?.models?.length?" · "+a.cap.models.length+" 个模型":"")+(a.app?" · 含桌面端":""):a.app?"仅发现桌面应用，未找到可调度入口":"未发现本机入口";
 return <View style={{gap:5}}>
   <View style={{...row,gap:8,marginBottom:4}}>
    <Text style={{...text(16,600),flex:1}}>本机执行者</Text>
    <Button id="refresh-agents" label="重新检测" action={()=>void c.refresh(true)}/>
    <Button id="add-acp" icon="plus" label="添加 ACP" action={()=>inspect.set(!inspect())}/>
   </View>
   <If when={inspect()}>
    <View style={{...line(),gap:10}}>
     <Field id="acp-title" value={title()} set={v=>title.set(v)} placeholder="执行者名称"/>
     <Field id="acp-path" value={path()} set={v=>path.set(v)} placeholder="可执行程序的绝对路径"/>
     <Field id="acp-args" large value={args()} set={v=>args.set(v)} placeholder="启动参数，每行一个。无需参数时留空"/>
     <Help value="仅添加可信任的程序。连接时会在本机启动它，可使用本机登录和网络。参数保存在本地，请勿在此填写密钥。"/>
     <View style={wrap}><Button id="confirm-acp" primary label="添加入口" disabled={!title().trim()||!path().trim()||c.pending()} action={add}/><Chip label="取消" action={()=>inspect.set(false)}/></View>
    </View>
   </If>
   <Each of={c.data().hub} key={a=>a.id}>{a=>
    <View style={line()}>
     <View role="button" testID={"agent-"+a().id} style={{...row,gap:12,borderRadius:8,padding:4}} hoverStyle={{backgroundColor:t().hover}} onPress={()=>{active.set(active()===a().id?"":a().id);remove.set("")}}>
      <Icon name={a().id} size={22}/>
      <View style={{flex:1,gap:4}}><Text style={text(14,550)}>{a().title}</Text><Text style={muted(12)}>{detail(a())}</Text></View>
      <Text style={text(12,500,a().state==="ready"?t().green:a().state==="login"||a().state==="blocked"?t().orange:t().muted)}>{stateNames[a().state]}</Text>
      <Icon name={active()===a().id?"chevron_down":"chevron_right"} size={14}/>
     </View>
     <If when={active()===a().id}>
      <View style={{gap:8,paddingLeft:38}}>
       <Help value={[a().app,a().path,a().cap?.reason].filter(Boolean).join("\n")||"安装后可重新检测。兼容 ACP 的其他入口也可以手动添加。"} />
       <Help value={a().limited?"额度受限。可在原工具确认额度，或手动改选执行者。":
         a().state==="client"?"仅检测到客户端，尚未发现可调度入口。请在该工具中启用命令行入口，再重新检测。":
         a().state==="missing"?"请先安装该工具并启用命令行入口。安装后重新检测即可。":
         a().state==="login"?"请在原工具中登录，返回这里检查连接。":
         a().state==="blocked"?"检查程序路径、版本和原工具状态，再检查连接。":
         a().state==="found"?"尚未验证连接。检查连接不会发送推理请求。":
         "连接检查仅验证接口。若模型不可用，请在输入框选择其他模型或恢复本机默认。"} />
       <If when={a().path}>
        <Help value={a().protocol==="rpc"?"只读对话 · 按原文转交，Pi 工具与扩展关闭":a().protocol==="acp"?"原文转交 · 可按协议处理读取请求和受控文件编辑，终端执行关闭":"原生线程 · 项目工具与审批"} />
        <If when={a().cap?.models?.length}><Help value={a().cap!.models!.slice(0,8).map(m=>m.title||m.id).join(" · ")}/></If>
        <View style={wrap}>
         <Button id={"probe-"+a().id} label={working()===a().id?"正在检查…":"检查连接"} disabled={c.pending()} action={()=>probe(a().id)}/>
         <If when={a().usable}><Chip label="在会话中使用" action={()=>{c.select(a().id);c.go("chat")}}/></If>
        </View>
       </If>
       <If when={a().custom}><Chip label={remove()===a().id?"确认移除入口，保留对话":"移除入口"} action={()=>remove()===a().id?void c.act("hub",{action:"remove",id:a().id}):remove.set(a().id)}/></If>
      </View>
     </If>
    </View>
   }</Each>
   <Help value="重新检测只查找本机入口。检查连接会启动所选工具，读取它提供的模型或建立空会话。连接成功后，实际推理仍取决于登录和可用额度。"/>
 </View>;
}
function summary(v:Change){
 if(v.op==="routing")return "首选 "+(nameOf(v.preferred||"")||"无")+"　分类 "+(nameOf(v.classifier||"")||"关闭")+"　备用 "+(nameOf(v.fallback||"")||"关闭");
 return [v.name,v.op==="profile"||v.op==="rule"?nameOf(v.target||""):"",v.args?.join(" "),v.prompt,v.model,v.access==="ask"?"询问":"",v.only?.join("、")].filter(Boolean).join(" · ");
}
function Manage(p:Props&{tab:string;root:string}){
 const {c}=p,info=signal<Settings|null>(null),form=signal(""),change=signal<Change>({op:""}),preview=signal<Preview|null>(null);
 const data=()=>info()!.config.doc, scope=()=>p.root||"全局",working=()=>c.pending(),rev=signal(0);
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
 function check(v:Change){
   change.set(v);
   void c.act("hub",{action:"preview",change:v,cwd:p.root},out=>preview.set(out));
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
   <Button id={"new-"+newOp()} icon="plus" label={newOp()==="skill"?"安装技能":newOp()==="rule"?"添加规则":"新建配置"} action={()=>open(newOp())}/>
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
     <If when={v().skill}><Scroll style={{maxHeight:184,borderRadius:9,backgroundColor:t().fill}} contentStyle={{padding:12}}><Text style={{...text(13,400,t().copy),lineHeight:20}}>{v().skill}</Text></Scroll></If>
     <If when={v().restore}><Help value={"恢复到上次修改之前 · "+[...v().restore!.profiles,...(v().restore!.rules||[]),...v().restore!.extensions].map(x=>x.name).join("、")}/></If>
     <Each of={v().conflicts}>{x=><Text style={text(13,500,t().orange)}>{x()}</Text>}</Each>
     <Help value="仅更新 Legato 内的分配。不会覆盖或删除原生配置文件。"/>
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
        <View style={wrap}><Chip label="关闭" active={!change()[key()]} action={()=>patch({[key()]:""})}/>
         <Each of={c.agents()}>{h=><Chip id={key()+"-"+h()} label={nameOf(h())} active={change()[key()]===h()} action={()=>patch({[key()]:h()})}/>}</Each>
        </View>
       </View>
      }</Each>
      <Help value="分类由你手动发起，只发送当前正文和候选 ID。只读任务遇到明确额度限制或发送前入口失效，且未发生工具操作时，才会尝试一次备用派发。结果未知时停止。"/>
      <If when={change().fallback}><Chip label={change().allowFallback?"✓ 已单独授权备用派发":"允许在上述条件下调用备用执行者"} active={change().allowFallback} action={()=>patch({allowFallback:!change().allowFallback})}/></If>
     </View>
    }>
      <Field id="hub-name" value={change().name||""} placeholder={form()==="rule"?"消息关键词，如 审查":"名称"} set={name=>patch({name})}/>
      <If when={form()==="skill"||form()==="mcp"} else={
       <View style={wrap}><Each of={c.agents()}>{h=><Chip id={"choose-"+h()} label={nameOf(h())} active={change().target===h()} action={()=>patch({target:h(),model:"",effort:"",access:"read",only:undefined})}/>}</Each></View>
      }>
       <Field id="hub-path" value={change().path||""} placeholder={form()==="skill"?"SKILL.md 的绝对路径":"可信任的本地 MCP 程序绝对路径"} set={path=>patch({path})}/>
       <If when={form()==="mcp"}>
        <Field id="hub-args" large value={change().args?.join("\n")||""} placeholder="每行一个启动参数，不要填写密钥" set={value=>patch({args:value.split("\n")})}/>
        <Help value="仅用于询问权限。Codex 与 Claude Code 每次调用前询问，ACP 将服务交给所选原生工具。仅启用你信任的程序。"/>
       </If>
       <View style={wrap}><Each of={c.agents().filter(h=>form()!=="mcp"||h!=="pi")}>{h=>
        <Chip id={"assign-"+h()} label={nameOf(h())} active={change().targets?.includes(h())} action={()=>patch({targets:toggle(change().targets||[],h())})}/>
       }</Each></View>
      </If>
      <If when={form()==="profile"}>
       <Field id="profile-prompt" large placeholder="此配置的工作要求" value={change().prompt||""} set={prompt=>patch({prompt})}/>
       <Field id="profile-model" placeholder="可选模型 ID，留空使用原生默认值" value={change().model||""} set={model=>patch({model})}/>
       <If when={["codex","claude"].includes(change().target||"")}><View style={wrap}><Each of={["","low","medium","high","xhigh","max"]}>{e=><Chip label={e()||"默认强度"} active={(change().effort||"")===e()} action={()=>patch({effort:e()})}/>}</Each></View></If>
       <View style={wrap}><Each of={change().target==="pi"?["read"]:["read","ask"]}>{k=><Chip label={k()==="read"?"只读":"写入前询问"} active={change().access===k()} action={()=>patch({access:k()})}/>}</Each></View>
       <View style={wrap}><Chip label="全部已分配扩展" active={!change().only} action={()=>patch({only:undefined})}/>
        <Each of={info()?.effective.doc.extensions.filter(x=>x.targets.includes(change().target||""))||[]}>{e=><Chip label={e().name} active={change().only?.includes(e().name)} action={()=>patch({only:toggle(change().only||[],e().name)})}/>}</Each>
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
    <If when={!rows().length}><Help value={"当前范围没有"+p.tab+"。"+(p.root?"未配置的选项沿用全局设置。":"")}/></If>
    <Each of={rows() as (Profile|Extension|Rule)[]}>{x=>{
     const entry=()=>x() as Extension&Profile;
     const op=()=>entry().kind||newOp();
     return <View style={line()}>
      <View style={wrap}>
       <Text style={{...text(14,560),flex:1}}>{x().name}</Text>
       <If when={newOp()==="skill"}><Chip id={"toggle-"+entry().name} label={entry().on?"已启用":"已停用"} active={entry().on} action={()=>check({op:op(),name:x().name,toggle:true})}/></If>
       <Chip label="编辑" action={()=>open(op(),{...entry()})}/><Chip label="移除" action={()=>check({op:op(),name:x().name,remove:true})}/>
      </View>
      <Help value={[names[op()],entry().targets?.map(nameOf).join("、")||nameOf(entry().target),entry().model,entry().path].filter(Boolean).join(" · ")}/>
     </View>;
    }}</Each>
    <If when={newOp()==="skill"}>
     <Text style={{...text(15,600),marginTop:16}}>原生配置 · 只读</Text>
     <Help value="列出常见目录中的技能与服务名。原生启停状态由所属工具管理。分配技能仅导入 SKILL.md 文本。MCP 副本需核对本机程序，不会复制原生参数或密钥。"/>
     <Each of={settings().native}>{x=>
      <View style={line()}>
       <View style={wrap}><Text style={{...text(13,540),flex:1}}>{x().name}</Text><Text style={muted(12)}>{nameOf(x().origin)+" · "+names[x().kind]+(x().kind==="mcp"?x().enabled===true?" · 已启用":x().enabled===false?" · 已停用":" · 状态未知":"")}</Text>
       <If when={x().kind==="mcp"}><Chip label={x().program?"分配":"新建副本"} action={()=>open("mcp",{name:x().name,path:x().program||""})}/></If>
       <If when={x().kind==="skill"}><Chip label="分配" action={()=>open("skill",{name:x().name,path:x().path})}/></If></View>
       <Help value={x().path}/>
      </View>
     }</Each>
    </If>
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
       <If when={c.cwd()}><View style={wrap}><Chip label="全局" active={!local()} action={()=>local.set(false)}/><Chip label={"当前项目 · "+folderName(c.cwd()||"")} active={local()} action={()=>local.set(true)}/></View></If>
       <Each of={[tab()+"@"+folder()]} key={x=>x}>{_key=><Manage c={c} tab={tab()} root={folder()}/>}</Each>
     </View>
   }><Agents c={c}/></If>;
}
export function Hub(p:Props){
 const {c}=p,tab=signal(tabs[0]);
 return <Scroll style={{flex:1}} contentStyle={{padding:28,paddingTop:14,paddingBottom:64}}>
  <View style={{width:"100%",maxWidth:722,alignSelf:"center",gap:18}}>
   <View style={wrap}><Text style={{...text(24,620),flex:1}}>执行者与扩展</Text><Chip label="个人记忆" action={()=>c.go("personal")}/></View>
   <View style={{...wrap,paddingBottom:9,borderBottomWidth:1,borderColor:t().line}}>
    <Each of={tabs}>{v=><Chip id={"hub-"+v()} label={v()} active={tab()===v()} action={()=>tab.set(v())}/>}</Each>
   </View>
   <HubSection c={c} tab={tab()}/>
  </View>
 </Scroll>
}
