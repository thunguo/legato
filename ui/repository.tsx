import { actionLayout, codeMetrics, diffStyles } from "./design";
import { Button as ActionButton, Input } from "nsh-longbridge";

import { View, Text, Scroll, signal, computed, untracked, effect, type ScrollRef } from "nsh";
import { DiffView } from "nsh/base";
import {Selector,projectOptions} from "./navigationMenu";
import {type Client,request,folderName} from "./client";
import { IconButton, Button, Icon, row, text, muted, theme as t } from "./common";
import {Forge} from "./forge";

type File={state:string;path:string};
type Repo={head:string;branch:string;files:File[];log:string;trees:string;branches:string[];grants:Record<string,boolean>;links:{session:number;title:string;head:string}[]};
type Patch={patch:string;chunks:string[];conflict:string[]};
type Plan={stamp:string;title:string;detail:string;head:string;args:object;label:string;patch:string};
import {Option,field,Note} from "./deliveryControls";
export function Git(p:{c:Client}){
 const c=p.c,chosen=signal("");
 const roots=computed(()=>c.sid()?c.desk().projects:[c.cwd()||""]);
 const root=computed(()=>roots().includes(chosen())?chosen():c.cwd()||"");
 return <View style={{flex:1,minWidth:0}}>
 <If when={roots().length>1}><View style={{paddingHorizontal:7}}><Selector id="git-project" plain title="选择项目" label={folderName(root())} options={()=>projectOptions(roots(),root(),chosen.set)}/></View></If>
 <Each of={[root()]} key={r=>r}>{r=><Repository c={c} root={r()}/>}</Each>
 </View>
}
function Repository(p:{c:Client;root:string}){
 const {c,root}=p,sid=c.sid(),space=c.desk().id;
 const showLog=signal(false);
 const page=c.repoPage,data=signal<Repo|null>(null),problem=signal(""),note=signal(""),busy=signal(false);
 const active=signal<File|null>(null),staged=signal(false),patch=signal<Patch|null>(null),split=signal(false);
 const msg=signal(""),name=signal(""),plan=signal<Plan|null>(null),show=signal(""),selected=signal<string[]>([]);
 let scroll:ScrollRef|undefined,offset=0,beforePlan=0;
 function cancelPlan(){
  plan.set(null);
  requestAnimationFrame(()=>scroll?.scrollTo({y:beforePlan,animated:false}));
 }
 const ask=<T,>(args:object)=>request<T>("git",{session:sid,root,cwd:root,_space:space,...args});
 async function go(run:()=>Promise<void>){
  if(busy())return;busy.set(true);problem.set("");note.set("");
  try{await run()}catch(e){problem.set((e as Error).message)}finally{busy.set(false)}
 }
 async function load(){
  const r=await ask<Repo>({action:"view"});data.set(r);
  selected.set([]);active.set(null);patch.set(null);show.set("");
 }
 untracked(()=>void go(load));
 effect(()=>{
  const oid=c.commitJump();
  if(!oid||!data()||busy()||c.cwd()!==root)return;
  untracked(()=>{c.commitJump.set("");plan.set(null);void go(async()=>show.set(await ask<string>({action:"show",oid})))})
 });
 function preview(action:string,more:object={}){
  const args={action,branch:name().trim(),message:msg().trim(),...more};
  void go(async()=>{
   const result=await ask<Pick<Plan,"stamp"|"title"|"detail"|"head">>(args);
   const stage=action==="stage"||action==="unstage";
   const start=stage?result.detail.indexOf("diff --git "):-1;
   const path=active()?.path||"";
   const label=stage?(action==="stage"?"暂存 ":"取消暂存 ")+path:action==="commit"?"提交所选变更":action==="push"?"确认推送":"确认执行";
   beforePlan=offset;
   plan.set({...result,args,label,patch:start<0?"":result.detail.slice(start)});
   requestAnimationFrame(()=>scroll?.scrollTo({y:0,animated:false}));
  });
 }
 function confirm(){
  const prev=plan();if(!prev)return;
  void go(async()=>{
   plan.set(null);
   const result=await ask<{message:string}>({...prev.args,stamp:prev.stamp});
   note.set(result.message);msg.set("");name.set("");await load()
  })
 }
 function open(f:File,index:boolean){
  void go(async()=>{patch.set(null);active.set(f);staged.set(index);
    patch.set(await ask<Patch>({action:"diff",...f,staged:index}))})
 }
 function draft(value:string){if(c.draft().trim()||c.materials().length){c.error.set("请先处理会话草稿");return} c.compose(value,c.target());c.permission("read");}
 const grants=[["branch","创建分支"],["worktree","新建工作树"],["stage","暂存"],["commit","提交指定文件"]];
 const toggles=(f:File)=>selected.update(a=>a.includes(f.path)?a.filter(x=>x!==f.path):[...a,f.path]);
 const summary=()=>data()?.files||[];
 return <View style={{flex:1}}>
 <View style={{...row,gap:3,paddingHorizontal:10,height:42}}>
  <Scroll horizontal style={{flex:1,height:32}} contentStyle={{...row,gap:2}}>
   <Each of={["变更","历史","分支","协作","权限"]}>{item=>
    <ActionButton variant="ghost" size="sm" disabled={busy()} testID={"repo-"+item()} onPress={()=>{if(busy())return;page.set(item());plan.set(null);problem.set("");note.set("")}} selected={page()===item()}
      style={[actionLayout.stack, {paddingHorizontal:10,paddingVertical:6,backgroundColor:page()===item()?t().faint:"transparent"}]}>
     <Text style={text(13,500,page()===item()?t().primary:t().muted)}>{item()}</Text>
    </ActionButton>}
   </Each>
  </Scroll>
  <IconButton label="刷新仓库" icon="rotate_ccw" action={()=>{plan.set(null);void go(load)}}/>
 </View>
 <Scroll ref={v=>scroll=v} onScroll={e=>{offset=e.offset.y}} style={{flex:1}} contentStyle={{gap:12,paddingHorizontal:17,paddingBottom:22,paddingTop:8}}>
 <If when={busy()}><Text style={muted(12)}>正在核对仓库…</Text></If>
 <If when={problem()&&page()!=="协作"}>
  <Text style={text(13,500,t().warning)}>{/not a git repository|不是.*仓库|非 Git 仓库/i.test(problem())?"当前目录没有 Git 仓库。请选择已纳入 Git 的项目。":"无法读取仓库，请检查项目路径和 Git 配置。"}</Text>
  <View style={row}><Button label={showLog()?"收起详情":"查看原始错误"} action={()=>showLog.update(v=>!v)}/></View>
  <If when={showLog()}><Text style={muted(12)}>{problem()}</Text></If>
 </If>
 <If when={note()}><Note body={note()}/></If>
 <If when={page()==="协作"}><Forge c={c} root={root} branch={data()?.branch||""}/></If>
 <If when={page()!=="协作"?data():null}>{r=>
 <View style={{gap:12}}>
 <View style={{...row,gap:8}}>
  <Icon name="git_branch" size={16}/><Text style={{...text(15,600),flex:1}}>{r().branch||"分离 HEAD"}</Text>
  <Text style={muted(12)}>{r().head.slice(0,9)||"首次提交"}</Text>
 </View>
 <If when={plan()}>{v=>
  <View style={{gap:10}}>
   <Text style={text(14,600)}>{v().title}</Text><Text style={muted(12)}>{root}</Text>
   <If when={v().patch} else={<Note body={v().detail} mono/>}>
    <DiffView {...codeMetrics} styles={diffStyles()} testID="stage-preview" patch={v().patch} layout={split()?"split":"unified"} lineNumbers softWrap style={{height:Math.min(320,Math.max(130,v().patch.split("\n").length*20))}}/>
   </If>
   <View style={{...row,gap:8,justifyContent:"flex-end",flexWrap:"wrap"}}><Button id="git-cancel" label="取消" disabled={busy()} action={cancelPlan}/><Button id="git-confirm" label={v().label} disabled={busy()} primary action={confirm}/></View>
  </View>
 }</If>
 <If when={!plan()&&page()==="变更"}>
  <If when={!summary().length}><Text style={muted()}>工作区干净</Text></If>
  <Each of={[false,true]}>{index=>
   <If when={summary().some(f=>index()?!" ?".includes(f.state[0]):f.state[1]!==" ")}><View style={{gap:3}}>
    <Text style={{...muted(12,550),paddingVertical:5}}>{index()?"已暂存":"工作目录"}</Text>
    <Each of={summary().filter(f=>index()?!" ?".includes(f.state[0]):f.state[1]!==" ")} key={f=>f.path}>{f=>
     <View style={{...row,gap:5}}>
      <If when={!index()}><IconButton label="选入本次提交" icon={selected().includes(f().path)?"check":"plus"} action={()=>toggles(f())}/></If>
      <View style={{flex:1}}><Option label={f().path} hint={f().state} id={"change-"+(index()?"index-":"")+f().path} active={active()?.path===f().path&&staged()===index()} action={()=>open(f(),index())}/></View>
     </View>}
    </Each>
   </View></If>}
  </Each>
  <If when={active()}>{a=>
   <View style={{gap:8}}>
    <View style={{...row,flexWrap:"wrap",gap:6}}>
     <Button id="git-stage" label={staged()?"取消暂存":"暂存文件"} action={()=>preview(staged()?"unstage":"stage",{paths:a().path})}/>
     <Button label="编辑" action={()=>c.locate(root,a().path)}/>
     <Button label={split()?"单栏":"并排"} action={()=>split.update(x=>!x)}/>
     <Button label="请 AI 审查" action={()=>draft("请只读审查 "+a().path+" 的改动。\n"+(patch()?.patch||""))}/>
    </View>
    <If when={patch()}>{d=>
     <View style={{gap:10}}>
      <If when={d().conflict.length}>
       <Each of={d().conflict}>{(body,i)=><View style={{gap:4}}><Text style={text(12,600)}>{["共同基线","当前分支","合入分支"][i()]}</Text><Note body={body()||"文件不存在"} mono/></View>}</Each>
       <Button label="请求冲突解决建议" action={()=>draft("请根据基线、当前、合入三份内容给出合并建议。\n"+d().conflict.join("\n---\n"))}/>
      </If>
      <DiffView {...codeMetrics} styles={diffStyles()} patch={d().patch} layout={split()?"split":"unified"} lineNumbers softWrap style={{height:Math.min(282,Math.max(100,d().patch.split("\n").length*19))}}/>
      <Each of={d().chunks.length>1?d().chunks:[]}>{(chunk,i)=>
       <Option label={(staged()?"取消暂存":"暂存")+"变更块 "+(i()+1)} hint={chunk().split("\n@@ ")[1]?.split(" @@")[0]} action={()=>preview(staged()?"unstage":"stage",{paths:a().path,hunk:i()})}/>
      }</Each>
     </View>
    }</If>
   </View>
  }</If>
  <Input accessibilityLabel="提交信息" cleanable={false} testID="git-message" placeholder="提交信息" value={msg()} onChange={e=>msg.set(e.value)} style={field()}/>
  <View style={{...row,flexWrap:"wrap",gap:7}}>
   <Button label={selected().length?"提交选中 "+selected().length+" 项":"提交暂存区"} primary disabled={!msg().trim()} action={()=>selected().length?preview("commit",{paths:selected().join("\n")}):preview("commitIndex")}/>
   <Button label="拆分提交…" action={()=>{if(c.draft().trim())return c.error.set("请先处理会话草稿");c.compose("请通过 legato_git 核对本次修改，保护已有暂存内容，按职责拆分本地提交。推送前等我确认。",c.target());c.permission("ask")}}/>
  </View>
  <Button label="生成提交信息" action={()=>draft("查看 Git 差异，为当前项目拟写简洁、准确的提交信息。仅回复提交信息。")}/>
  <If when={c.stream().at(-1)?.messages.some(x=>x.role==="assistant")}><Button label="填入最近回答" action={()=>msg.set(c.stream().at(-1)?.messages.find(x=>x.role==="assistant")?.body||"")}/></If>
 </If>
 <If when={!plan()&&page()==="历史"}>
  <Each of={r().links}>{a=><Option label={a().title} hint={a().head.slice(0,7)} action={()=>a().session?c.switchTo(a().session):void 0}/>}</Each>
  <If when={show()}><Button label="返回提交列表" action={()=>show.set("")}/><Note mono body={show()}/></If>
  <If when={!show()}><Each of={r().log.trim().split("\n").filter(Boolean)}>{line=>
   <Option label={line()} action={()=>void go(async()=>{const oid=line().match(/\b[0-9a-f]{6,40}\b/)?.[0];if(oid)show.set(await ask<string>({action:"show",oid}))})}/>
  }</Each></If>
 </If>
 <If when={!plan()&&page()==="分支"}>
  <Each of={r().branches}>{(b,i)=><Selector id={"git-branch-"+i()} plain label={b()+(b()===r().branch?"  · 当前":"")} options={()=>[["switch","切换"],["merge","合并到当前分支"],["delete","删除本地分支…"]].map(([id,label])=>({label,onSelect:()=>preview(id,{branch:b()})}))}/>}</Each>
  <Input accessibilityLabel="新分支或远端目标分支" cleanable={false} placeholder="新分支或远端目标分支" value={name()} style={field()} onChange={e=>name.set(e.value)}/>
  <View style={{...row,gap:7,flexWrap:"wrap"}}>
   <Each of={[["branch","新建分支"],["worktree","新建工作树"],["fetch","获取"],["pull","快进拉取"],["push","推送…"]]}>{a=>
    <Button label={a()[1]} action={()=>preview(a()[0],{branch:name().trim()||r().branch})}/>
   }</Each>
  </View>
  <Selector id="git-advanced" plain label="高级操作" options={()=>[{label:"强制推送…",onSelect:()=>preview("force",{branch:name().trim()||r().branch})}]}/>
  <Text style={muted(12,550)}>工作树</Text><Note body={r().trees} mono/>
  <Input accessibilityLabel="改写最近提交的说明" cleanable={false} placeholder="改写最近提交的说明" value={msg()} style={field()} onChange={e=>msg.set(e.value)}/>
  <Button label="改写最近提交…" disabled={!msg().trim()} action={()=>preview("amend")}/>
 </If>
 <If when={!plan()&&page()==="权限"}>
  <Text style={{...muted(13),lineHeight:20}}>允许当前项目中的执行者自动完成已勾选的 Git 操作。读取状态、历史和差异无需确认。</Text>
  <Note body={root}/>
  <Each of={grants}>{pair=>
   <Option label={pair()[1]} hint={r().grants[pair()[0]]?"已授权":"需确认"} active={r().grants[pair()[0]]} action={()=>void go(async()=>{
    await ask({action:"grants",policy:{...r().grants,[pair()[0]]:!r().grants[pair()[0]]}});await load()
   })}/>
  }</Each>
  <Text style={{...muted(12),lineHeight:19}}>推送、创建 PR 或 MR 逐次确认。强制推送、删除分支、改写历史始终单独确认。只向可信项目授权，Git 钩子可能运行项目脚本。</Text>
 </If>
 </View>
 }</If>
 </Scroll>
 </View>
}
