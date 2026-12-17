import {PageHeading,StateLine} from "./surfaces";
import {View,Scroll,Text,signal,computed} from "nsh";
import {Input,DiffView} from "nsh/base";
import {Selector} from "./navigationMenu";
import {type Client,folderName,request} from "./client";
import {ring,Button,Icon,muted,row,text,theme as t} from "./common";
type Props={c:Client};
type Change={root:string;path:string;diff:string;conflict:boolean;kind:string};
const wrap={...row,flexWrap:"wrap",gap:7} as const;
const line=()=>({gap:8,borderBottomWidth:1,borderColor:t().line,paddingVertical:13});
const time=(s:number)=>{const d=new Date(s*1000);return (d.getMonth()+1)+" 月 "+d.getDate()+" 日   "+d.getHours()+":"+String(d.getMinutes()).padStart(2,"0")};
const tabs=["项目","分支","检查点","搜索","空间"];
const kinds:Record<string,string>={dialog:"对话分支",work:"工作分支",history:"历史分支"};
function Field(p:{id:string;hint:string;value:string;set:(x:string)=>void;submit:()=>void}){
 return <Input testID={p.id} value={p.value} placeholder={p.hint} onChange={e=>p.set(e.value)} onSubmit={()=>p.submit()}
  style={{...text(14),flex:1,height:34,paddingHorizontal:11,borderRadius:9,borderWidth:1,borderColor:t().border,backgroundColor:t().raised,placeholderColor:t().muted}}/>;
}
export function Spaces(p:Props&{embedded?:boolean}){const c=p.c;
 const name=signal(""),renaming=signal(false);
 function save(){if(!name().trim())return;c.deskAction(renaming()?"renameSpace":"createSpace",{name:name()},()=>{name.set("");renaming.set(false)})}
 return <View style={{gap:9}}>
  <PageHeading title="工作空间"/>
  <Text style={{...muted(13),lineHeight:20}}>每个空间单独保留会话、记忆、执行者设置和权限。切换时，后台任务仍在原目录运行。</Text>
  <Each of={c.desk().places} key={item=>item.id}>{item=>
   <View style={{...line(),...row,gap:12}}>
    <Icon name="layers" color={item().id===c.desk().id?t().blue:t().muted}/>
    <View style={{flex:1,gap:4}}>
      <Text style={text(15,570)}>{item().name}</Text>
      <Text style={muted(12)}>{item().id===c.desk().id?"当前空间  ·  本机":"本机"}{item().waiting?"  ·  "+item().waiting+" 项待处理":""}</Text>
    </View>
    <If when={item().id===c.desk().id} else={<Button id={"enter-"+item().id} label="切换" action={()=>void c.switchSpace(item().id)}/>}>
      <Button label="重命名" action={()=>{name.set(c.here());renaming.set(true)}}/>
    </If>
   </View>
  }</Each>
  <View style={{...row,gap:8,marginTop:10}}>
    <Field id="space-name" value={name()} hint="例如，设计团队" set={name.set} submit={save}/>
    <If when={renaming()}><Button label="取消" action={()=>{name.set("");renaming.set(false)}}/></If>
    <Button primary id="space-create" label={renaming()?"保存名称":"新建工作空间"} action={save} disabled={!name().trim()}/>
  </View>
  <If when={!p.embedded}>
    <View style={{...wrap,marginTop:12}}><Button label="个人与空间记忆" action={()=>c.go("personal")}/><Button label="执行者与扩展" action={()=>c.go("hub")}/></View>
  </If>
 </View>;
}
function Projects(p:Props){const c=p.c;
 async function link(path?:string){
   try{
     const dir=path||await request<string|null>("pickFolder");
     if(!dir)return;
     if(c.sid())c.deskAction("link",{path:dir});
     else c.deskAction("newSession",{name:folderName(dir),path:c.project()||dir},(r:{session:number})=>{
       const open=()=>{const draft=c.draft();c.switchTo(r.session);c.draft.set(draft);c.manage()};
       if(c.project()&&c.project()!==dir)c.deskAction("link",{session:r.session,path:dir},open);else open();
     });
   }catch(e){c.error.set((e as Error).message)}
 }
 const branch=computed(()=>c.desk().branches.find(b=>b.session===c.sid()));
 const available=computed(()=>c.projects().filter(p=>!c.desk().projects.includes(p)));
 return <View style={{gap:9}}>
  <View style={wrap}><View style={{flex:1,minWidth:115}}><PageHeading title="关联项目"/></View><Button primary id="link-project" icon="plus" label="添加目录" action={()=>void link()}/></View>
  <Text style={{...muted(13),lineHeight:20}}>主会话可参考所有关联项目。直接对话在主要项目中执行，工作流按节点选择目录。每个项目保留自己的权限。</Text>
  <If when={branch()}>{b=>
    <View style={wrap}>
     <Icon name="git_branch" color={t().blue}/><Text style={{...text(13,550,t().blue),flex:1}}>{kinds[b().kind]} · {b().kind==="dialog"?"共享原目录":"分支起点使用独立副本"}</Text>
     <Button label="返回原会话" action={()=>c.switchTo(b().parent)}/>
    </View>
  }</If>
  <Each of={c.desk().projects} key={x=>x}>{(path,i)=>
   <View style={{...line(),...row,gap:11}}>
    <Icon name="folder" color={i()?t().muted:t().blue} size={19}/>
    <View style={{flex:1,gap:4}}>
     <Text style={text(15,550)}>{folderName(path())}</Text><Text style={muted(12)}>{path()}</Text>
    </View>
    <If when={i()===0} else={<View style={wrap}>
      <Button id={"primary-"+i()} label="设为主要" action={()=>c.deskAction("primary",{path:path()})}/>
      <Button label="解除关联" action={()=>c.deskAction("unlink",{path:path()})}/>
    </View>}><Text style={text(12,550,t().blue)}>主要项目</Text></If>
    <Button label="项目主页" action={()=>c.openProject(path())}/>
   </View>
  }</Each>
  <If when={available().length>0}>
    <Text style={{...muted(12,550),marginTop:18}}>从当前空间关联</Text>
    <Each of={available()} key={x=>x}>{path=>
     <View focusVisibleStyle={ring(true)} role="button" accessibilityLabel={path()} onPress={()=>void link(path())} style={{...row,gap:10,padding:10,borderRadius:9}} hoverStyle={{backgroundColor:t().hover}}>
       <Icon name="plus"/><Text style={{...text(13),flex:1}}>{path()}</Text>
     </View>
    }</Each>
  </If>
 </View>;
}
function Branch(p:Props){const c=p.c;
 const name=signal("");
 const messages=computed(()=>(c.current()?.messages||[]).filter(m=>m.role==="assistant"||m.role==="user"));
 const seq=()=>c.point()?c.cut():c.cut()||messages().at(-1)?.seq||0;
 const points=computed(()=>c.desk().points.filter(x=>x.seq===seq()));
 const chosen=computed(()=>points().find(x=>x.id===c.point())||points()[0]);
 const recommendation=()=>c.point()||points().length&&seq()!==messages().at(-1)?.seq?"history":c.cwd()&&(c.changes().length||c.access()!=="read")?"work":"dialog";
 const manual=signal("");
 const mode=()=>manual()||recommendation();
 const missing=()=>c.desk().projects.filter(path=>!chosen()?.roots.includes(path));
 const disabled=()=>!c.sid()||mode()!=="dialog"&&!c.cwd()||mode()==="history"&&(!chosen()||!!missing().length||chosen()?.roots.length!==c.desk().projects.length);
 function create(){
   if(!disabled())c.deskAction("branch",{kind:mode(),name:name(),seq:seq(),point:chosen()?.id},r=>c.switchTo(r.session));
 }
 const branch=computed(()=>c.desk().branches.find(x=>x.session===c.sid()));
 const related=computed(()=>c.desk().branches.filter(x=>x.parent===c.sid()));
 return <View style={{gap:10}}>
  <View style={wrap}><View style={{flex:1,minWidth:115}}><PageHeading title="从这里继续"/></View>
    <Selector id="branch-cut" label={seq()?"消息 #"+seq():"会话起点"} width={320} options={()=>messages().map(m=>({label:"#"+m.seq+"   "+m.body.slice(0,46),checked:m.seq===seq(),onSelect:()=>{c.cut.set(m.seq);c.point.set(0);manual.set("")}}))}/>
  </View>
  <Text style={{...muted(13),lineHeight:20,numberOfLines:3}}>{messages().find(m=>m.seq===seq())?.body||"仅带入当前项目，不重放任务和审批。"}</Text>
  <Each of={Object.keys(kinds)}>{k=>
    <View focusVisibleStyle={ring(true)} role="button" testID={"kind-"+k()} onPress={()=>manual.set(k())} style={{...row,gap:12,padding:14,borderRadius:12,backgroundColor:k()===mode()?t().faint:t().fill}}>
      <Icon name={k()==="dialog"?"square_pen":k()==="work"?"git_branch":"rotate_ccw"} color={k()===mode()?t().blue:t().muted}/>
      <View style={{flex:1,gap:4}}>
       <Text style={text(14,570)}>{kinds[k()]}{k()===recommendation()?"  ·  推荐":""}</Text>
       <Text style={muted(12)}>{k()==="dialog"?"继承对话，共享当前目录。":k()==="work"?"复制当前项目，包含可复制的未提交文件，跳过隐藏项和依赖。":"从同一时点的检查点还原受管文本，原目录保持不变。"}</Text>
      </View>
      <If when={k()===mode()}><Icon name="check" color={t().blue}/></If>
    </View>
  }</Each>
  <If when={mode()==="history"}>
    <If when={chosen()} else={<Text style={text(13,500,t().orange)}>此处没有对应的检查点。可从「检查点」选择其他时刻。</Text>}>{pt=>
      <View style={{gap:6}}>
        <Selector id="branch-snapshot" label={pt().title+" · "+time(pt().at)} options={()=>points().map(x=>({label:x.title+" · "+time(x.at),checked:x.id===pt().id,onSelect:()=>c.point.set(x.id)}))}/>
        <Text style={muted(12)}>记录 {pt().files} 个文本文件，跳过 {pt().skipped} 项 · {pt().roots.map(folderName).join("、")}</Text>
        <If when={disabled()}><Text style={text(12,500,t().orange)}>项目不一致，缺少 {missing().join("、")||"对应的关联目录"}。未引入当前文件。</Text></If>
      </View>
    }</If>
  </If>
  <View style={{...row,gap:9,marginTop:4}}>
    <Field id="branch-name" hint="分支名称（可选）" value={name()} set={name.set} submit={create}/>
    <Button primary id="branch-create" label="创建分支" disabled={disabled()||c.pending()} action={create}/>
  </View>
  <If when={branch()}>{b=><Button label={"返回原会话  ·  "+kinds[b().kind]+"  #"+b().seq} action={()=>c.switchTo(b().parent)}/>}</If>
  <Each of={related()} key={x=>x.session}>{b=>
    <Button label={kinds[b().kind]+"   ·   "+(c.data().sessions.find(x=>x.session===b().session)?.title||"打开")} action={()=>c.switchTo(b().session)}/>
  }</Each>
 </View>;
}


function History(p:Props){const c=p.c;
 const name=signal(""),preview=signal<Change[]>([]),opened=signal(0),notice=signal("");
 const safe=computed(()=>preview().filter(x=>!x.conflict));
 function create(){if(name().trim())c.deskAction("checkpoint",{name:name()},()=>{name.set("");opened.set(0);notice.set("已保存检查点")})}
 function restore(changes:Change[]){
   if(c.pending()||!opened()||!changes.length||changes.some(x=>x.conflict||!preview().includes(x)))return;
   c.deskAction("restore",{point:opened(),changes},r=>{notice.set("已恢复 "+r.restored+" 个文件，恢复前的版本已保留。");opened.set(0);preview.set([])});
 }
 return <View style={{gap:12}}>
  <PageHeading title="检查点"/>
  <Text style={{...muted(13),lineHeight:20}}>自动记录受管写入前和关键节点完成时的文件。手动记录覆盖所有关联项目的 UTF-8 文本，每份不超过 192 KiB。隐藏项、依赖、链接与二进制文件等会跳过。</Text>
  <View style={{...row,gap:8}}>
    <Field id="point-name" hint="例如，接口定稿" value={name()} set={name.set} submit={create}/>
    <Button primary id="point-create" label="创建检查点" disabled={!name().trim()||!c.cwd()} action={create}/>
  </View>
  <If when={notice()}><Text style={text(13,500,t().green)}>{notice()}</Text></If>
  <Each of={c.desk().points} key={x=>x.id}>{pt=>
    <View style={line()}>
      <View style={wrap}>
       <View style={{flex:1,gap:5}}>
        <Text style={text(14,570)}>{pt().title}</Text>
        <Text style={muted(12)}>{time(pt().at)}  ·  {pt().files} 个文件  ·  跳过 {pt().skipped} 项</Text>
       </View>
       <Button id={"point-branch-"+pt().id} icon="git_branch" label="历史分支" action={()=>c.manage("分支",pt().seq,pt().id)}/>
       <Button id={"preview-"+pt().id} label={opened()===pt().id?"收起":"预览恢复"} action={()=>{
          if(opened()===pt().id){opened.set(0);return}
          c.deskAction("preview",{point:pt().id},v=>{notice.set("");preview.set(v);opened.set(pt().id)})
       }}/>
      </View>
      <If when={opened()===pt().id}>
       <Text style={muted(12)}>{pt().roots.map(folderName).join("、")}</Text>
       <If when={!preview().length}><Text style={muted()}>受管文件与检查点一致。</Text></If>
       <If when={preview().length>safe().length}><StateLine tone="waiting" icon="circle_alert"
         title={(preview().length-safe().length)+" 个文件有后续修改，已排除"}
         detail="可以恢复其余文件，或从检查点创建历史分支进行对照。"/></If>
       <Each of={preview()} key={x=>x.root+"/"+x.path}>{x=>
        <View style={{gap:6,paddingVertical:7}}>
          <Text style={text(13,550)}>{x().kind}   {folderName(x().root)} / {x().path}</Text>
          <Text style={muted(11)}>{x().root}</Text>
          <If when={x().diff.startsWith("---")} else={<Text style={muted()}>{x().diff}</Text>}>
           <DiffView patch={x().diff} fontFamily="Menlo" lineNumbers layout="unified" fontSize={12} lineHeight={20} softWrap style={{height:Math.max(110,Math.min(330,x().diff.split("\n").length*21)),borderRadius:9}}/>
          </If>
          <View style={wrap}><If when={x().conflict} else={<Button label="仅恢复此文件" action={()=>restore([x()])}/>}>
             <Text style={text(12,550,t().orange)}>有未记录的修改，保留当前内容。可在历史分支中对照。</Text>
          </If></View>
        </View>
       }</Each>
       <If when={safe().length>0}>
         <View style={{...row,justifyContent:"flex-end",gap:8}}>
           <Button label="取消" action={()=>opened.set(0)}/>
           <Button primary id="restore-safe" label={safe().length===preview().length?"确认恢复全部":"保留冲突，恢复其余 "+safe().length+" 个"} action={()=>restore(safe())}/>
         </View>
       </If>
      </If>
    </View>
  }</Each>
 </View>;
}
function Search(p:Props){const c=p.c;
 const query=signal(""),hits=signal<{title:string;session:number;text:string;turn?:number;matches:number[]}[]>([]),searched=signal(false);
 function find(){c.deskAction("search",{query:query()},r=>{hits.set(r);searched.set(true)})}
 return <View style={{gap:12}}>
  <Text style={text(22,620)}>搜索「{c.here()}」</Text>
  <View style={{...row,gap:8}}>
   <Field id="desk-query" hint="会话标题、项目路径或消息内容" value={query()} set={query.set} submit={find}/>
   <Button icon="search" label="搜索" action={find}/>
  </View>
  <If when={searched()&&!hits().length}><Text style={muted()}>没有匹配的会话</Text></If>
  <Each of={hits()} key={x=>x.session}>{h=>
   <View focusVisibleStyle={ring(true)} style={line()} role="button" onPress={()=>h().turn?c.jumpTurn(h().session,h().turn!,h().matches,query()):c.switchTo(h().session)}>
    <Text style={text(14,550)}>{h().title}</Text><Text style={{...muted(13),numberOfLines:3}}>{h().text}</Text>
   </View>
  }</Each>
 </View>;
}
export function Desk(p:Props){const c=p.c;
 const tab=c.deskTab;
 return <Scroll style={{flex:1}} contentStyle={{paddingHorizontal:36,paddingVertical:22}}>
  <View style={{alignSelf:"center",width:"100%",maxWidth:720,gap:24}}>
    <View style={{...wrap,gap:3,borderBottomWidth:1,borderColor:t().line,paddingBottom:11}}>
      <Each of={tabs}>{label=>
       <View focusVisibleStyle={ring(true)} role="button" testID={"desk-"+tabs.indexOf(label())} accessibilityLabel={label()} onPress={()=>c.manage(label())}
         style={{height:31,borderRadius:8,paddingHorizontal:13,justifyContent:"center",backgroundColor:tab()===label()?t().faint:"transparent"}} hoverStyle={{backgroundColor:t().hover}}>
        <Text style={text(13,tab()===label()?600:450,tab()===label()?t().blue:t().copy)}>{label()}</Text>
       </View>
      }</Each>
    </View>
    <If when={tab()==="空间"}><Spaces c={c}/></If>
    <If when={tab()==="项目"}><Projects c={c}/></If>
    <If when={tab()==="搜索"}><Search c={c}/></If>
    <If when={tab()==="分支"||tab()==="检查点"}>
     <If when={!!c.sid()} else={<Button label="先创建会话" action={()=>c.deskAction("newSession",{name:"新会话",path:c.project()},r=>c.switchTo(r.session))}/>}>
      <If when={tab()==="分支"}><Branch c={c}/></If>
      <If when={tab()==="检查点"}><History c={c}/></If>
     </If>
    </If>
  </View>
 </Scroll>;
}
