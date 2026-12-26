import { radii, actionLayout, codeMetrics, diffStyles } from "./design";
import { Button as ActionButton, Textarea } from "nsh-longbridge";

import {diffSelection} from "./workbench";
import { linkedSignal, View, Text, Scroll, List, type ListRef, signal, computed, untracked, cleanup, effect, type JSX } from "nsh";
import { DiffView, type DiffViewRef } from "nsh/base";
import {Selector} from "./navigationMenu";
import { Icon, Button, IconButton, text, muted, row, theme as t } from "./common";
import { tr } from "./i18n/index.ts";
import {type Client,type Turn,nameOf,request} from "./client";
import {field,Note} from "./deliveryControls";
import {Summary} from "./dispatch";
import {Assessment} from "./assessment";

type Props={c:Client};
type Entry={turn:number;written:number;path:string;harness:string;seen:number;prior?:number;after?:number};
type Block={part:number;key:string;conflict:boolean;kept:boolean;diff:string};
type Detail={cumulative?:{before:string;turn:number};version:number;token:string;patch:string;undone?:boolean;manual?:string;removed:boolean;before:string;after:string;linked?:string[];parts:Block[];note?:{body:string;line:number;side:string}};
const scopes:Record<string,string>={turn:"本轮修改",task:"本次任务",unread:"未读修改",session:"整个会话",git:"Git 工作区"};
export function ResultSummary(p:Props&{turn:Turn}){
 const c=p.c,v=()=>p.turn;
 const expanded=signal(false);
 type Totals={total:number;passed:number;manual:number;failed:number;expired:number;reviewActive:number;verifying:number;extracting:number;issues:number;reviewers:number;incomplete:boolean};
 const key=computed(()=>[c.desk().id,c.sid(),v().turn,v().assessment,c.resultPulse(),c.data().active.filter(j=>j.session===c.sid()).map(j=>j.turn+"-"+j.state).join(",")].join("/"));
 const totals=linkedSignal<Totals|null>(()=>{key();return null});
 effect(()=>{
   key();
   if(!v().assessment)return;
   let live=true;
   const args={session:c.sid(),turn:v().turn,_space:c.desk().id,action:"summary"};
   void request<Totals>("outcome",args).then(x=>{if(live)totals.set(x)}).catch(()=>{if(live)totals.set(null)});
   return ()=>{live=false};
 });
 const touchedEntries=computed(()=>{
  const byPath=new Map<string,{path:string;plus:number;minus:number}>();
  for(const a of c.changes().filter(e=>e.turn===v().turn)){
   const filePath=a.data.path;
   if(!filePath)continue;
   const entry=byPath.get(filePath)||{path:filePath,plus:0,minus:0};
   for(const l of (a.data.body||"").split("\n").slice(3)){
    if(l.startsWith("+")&&!l.startsWith("+++"))entry.plus++;
    else if(l.startsWith("-")&&!l.startsWith("---"))entry.minus++;
   }
   byPath.set(filePath,entry);
  }
  return [...byPath.values()];
 });
 const files=computed(()=>touchedEntries().length||v().written||0);
 const count=computed(()=>{
  let plus=0,minus=0;
  for(const item of touchedEntries()){plus+=item.plus;minus+=item.minus}
  return {plus,minus};
 });
 const summaryTitle=()=>{
  if(touchedEntries().length===1)return touchedEntries()[0]!.path;
  if(files()>0)return tr(`${files()} 个文件`,`${files()} files`);
  if(v().checks)return tr(`${v().checks} 条命令`,`${v().checks} command(s)`);
  return tr(`任务 #${v().turn}`,`Turn #${v().turn}`);
 };
 const canExpand=()=>touchedEntries().length>1;
 return <View style={{width:"100%",borderRadius:radii.sheet,borderWidth:1,borderColor:t().line,backgroundColor:t().raised,overflow:"hidden"}}>
   <View style={{...row,gap:8,paddingHorizontal:13,minHeight:36,alignItems:"center"}}>
    <ActionButton variant="ghost" size="sm" expandable={canExpand()} testID={"turn-changes-"+v().turn} accessibilityLabel={tr("查看修改和检查记录","Inspect changes")}
      expanded={canExpand()?expanded():undefined}
      onPress={()=>canExpand()?expanded.update(x=>!x):c.openResult(v().turn,files()?"修改":"验收")}
      style={[actionLayout.row, {...row,gap:7,paddingVertical:2,paddingHorizontal:0,flex:1,minWidth:120,backgroundColor:"transparent",scale:1}]}
      hoverStyle={{backgroundColor:"transparent",scale:1}}
      activeStyle={{backgroundColor:"transparent",scale:1}}
      focusStyle={{outlineWidth:0}}
      focusVisibleStyle={{outlineWidth:0}}>
     <Text style={{...text(12.5,520,t().ink),fontFamily:touchedEntries().length===1?"Menlo":undefined,numberOfLines:1,flexShrink:1}}>{summaryTitle()}</Text>
     <If when={count().plus>0}>
       <Text style={{fontFamily:"Menlo",fontSize:11.5,fontWeight:560,fontVariant:["tabular-nums"],color:t().success}}>+{count().plus}</Text>
     </If>
     <If when={count().minus>0}>
       <Text style={{fontFamily:"Menlo",fontSize:11.5,fontWeight:560,fontVariant:["tabular-nums"],color:t().danger}}>−{count().minus}</Text>
     </If>
     <If when={canExpand()}>
       <Icon name={expanded()?"chevron_down":"chevron_right"} size={12} color={t().muted}/>
     </If>
    </ActionButton>
    <If when={c.cwd()}>
      <ActionButton variant="ghost" size="xs" testID={"diff-"+v().turn} onPress={()=>c.openResult(v().turn,files()?"修改":"验收")}
        style={[actionLayout.row,{...row,gap:4,paddingHorizontal:6,height:24}]}>
        <Icon name="file_diff" size={12.5} color={t().muted}/>
        <Text style={muted(12,480)}>{tr("查看差异","View Diff")}</Text>
      </ActionButton>
    </If>
   </View>
   <If when={canExpand()&&expanded()}>
     <View style={{borderTopWidth:1,borderColor:t().line,paddingHorizontal:9,paddingVertical:5,gap:1}}>
       <Each of={touchedEntries()} key={f=>f.path}>{f=>
         <ActionButton variant="ghost" size="xs" onPress={()=>c.openResult(v().turn,"修改")}
           style={[actionLayout.row,{...row,gap:8,paddingHorizontal:6,minHeight:27,width:"100%",backgroundColor:"transparent",scale:1,transitionProperty:"backgroundColor",transitionDuration:75}]}
           hoverStyle={{backgroundColor:t().fill,scale:1}}
           activeStyle={{backgroundColor:t().fill,scale:1}}
           focusStyle={{outlineWidth:0}}
           focusVisibleStyle={{outlineWidth:0}}>
           <Text style={{fontFamily:"Menlo",fontSize:11.5,color:t().copy,flex:1,numberOfLines:1}}>{f().path}</Text>
           <If when={f().plus>0}><Text style={{fontFamily:"Menlo",fontSize:11,fontWeight:560,fontVariant:["tabular-nums"],color:t().success}}>+{f().plus}</Text></If>
           <If when={f().minus>0}><Text style={{fontFamily:"Menlo",fontSize:11,fontWeight:560,fontVariant:["tabular-nums"],color:t().danger}}>−{f().minus}</Text></If>
         </ActionButton>
       }</Each>
     </View>
   </If>
 </View>;
}
export function Results(p:Props&{children:JSX.Element}){
 const c=p.c,place=c.resultPlace;
 const turn=computed(()=>c.stream().find(x=>x.turn===place().turn)?.turn||c.changes().at(-1)?.turn||c.stream().filter(v=>v.state==="done").at(-1)?.turn||0);
 const anchor=()=>c.coordination().runs.find(m=>m.session===c.sid()&&(m.origin===turn()||m.steps?.some(i=>i.turn===turn())))?.criteria?.[0]?.anchor||turn();
 const tabs=()=>c.coordination().runs.some(m=>m.session===c.sid()&&(m.origin===turn()||m.steps?.some(i=>i.turn===turn())))?["概览","修改","审查","验收"]:["修改","审查","验收"];
 return <If when={c.cwd()&&turn()} else={p.children}>
  <View style={{flex:1,minHeight:0}}>
   <View style={{...row,gap:4,paddingHorizontal:12,paddingVertical:9,borderBottomWidth:1,borderColor:t().line}}>
    <Each of={tabs()}>{name=>
      <ActionButton variant="ghost" size="sm" testID={"result-"+name()} onPress={()=>c.rememberResult({turn:turn(),tab:name()})} selected={place().tab===name()}
      style={[actionLayout.stack, {paddingHorizontal:11,paddingVertical:6,backgroundColor:place().tab===name()?t().fill:"transparent"}]}>
       <Text style={text(13,place().tab===name()?600:450,place().tab===name()?t().ink:t().muted)}>{name()}</Text>
      </ActionButton>
    }</Each>
    <View style={{flex:1}}/>
    <Selector id="result-turn" plain label={"#"+turn()} title="查看哪一轮" options={()=>c.stream().filter(v=>["done","failed","unknown","cancelled"].includes(v.state)).reverse().map(v=>({label:"#"+v.turn+"  "+v.prompt.slice(0,40),checked:v.turn===turn(),onSelect:()=>c.openResult(v.turn,place().tab)}))}/>
   </View>
   <Each of={[c.sid()+"-"+turn()+"-"+place().tab]} key={x=>x}>{_=>
    <If when={place().tab!=="概览"} else={<Summary c={c} turn={turn()}/>}>
    <If when={place().tab==="修改"} else={<Assessment c={c} turn={place().tab==="验收"?anchor():turn()} review={place().tab==="审查"}/>}>
      <DiffReader c={c} turn={turn()}>{p.children}</DiffReader>
    </If></If>
   }</Each>
  </View>
 </If>;
}
type TreeRow={key:string;title:string;depth:number;folder?:string;entry?:Entry};
function fileRows(entries:Entry[],collapsed:Set<string>):TreeRow[]{
 const roots=new Map<string,Entry[]>();
 for(const e of entries){
   const parent=e.path.slice(0,e.path.lastIndexOf("/")+1);
   if(!roots.has(parent))roots.set(parent,[]);
   roots.get(parent)!.push(e);
 }
 const out:TreeRow[]=[],added=new Set<string>();
 // Keep duplicate paths in newest-first order inside each directory.
 for(const parent of [...roots.keys()].sort()){
   const group=roots.get(parent)!;
   let path="",depth=0,hidden=false;
   for(const title of parent.split("/").filter(Boolean)){
     path+=title+"/";
     if(!added.has(path)){
       out.push({key:"dir-"+path,title,depth,folder:path});
       added.add(path);
     }
     if(collapsed.has(path)){hidden=true;break}
     depth++;
   }
   if(!hidden)for(const entry of group){
     out.push({key:"file-"+entry.written,title:entry.path.slice(parent.length),depth,entry});
   }
 }
 return out;
}
function FileTree(p:{files:Entry[];focus:number;open:(e:Entry)=>void}){
 const collapsed=signal(new Set<string>());
 const rows=computed(()=>fileRows(p.files,collapsed()));
 let ref:ListRef|undefined;
 const toggle=(folder:string)=>collapsed.update(prev=>{
   const next=new Set(prev);if(!next.delete(folder))next.add(folder);return next;
 });
 let last=0;
 effect(()=>{
   const focus=p.focus;
   if(!focus||last===focus)return;
   const index=rows().findIndex(f=>f.entry?.written===focus);
   if(index<0)return;
   last=focus;
   const frame=requestAnimationFrame(()=>ref?.scrollToIndex({index,viewPosition:0.5,animated:false}));
   return ()=>cancelAnimationFrame(frame);
 });
 return <List ref={r=>ref=r} testID="diff-files" each={rows()} keyExtractor={f=>f.key}
   estimatedItemSize={31} style={{height:Math.min(rows().length,4)*31+8,flexShrink:0}} contentStyle={{paddingHorizontal:9,paddingBottom:8}}>
   {f=><ActionButton variant="ghost" size="sm" testID={"result-"+f().key} tooltip={f().folder||f().entry?.path} onPress={()=>{if(f().folder)toggle(f().folder!);else p.open(f().entry!)}}
      style={[actionLayout.row, {...row,gap:6,height:31,paddingRight:8,paddingLeft:8+Math.min(f().depth,6)*12,backgroundColor:f().entry?.written===p.focus?t().faint:"transparent"}]}>
      <If when={f().folder} else={<Icon size={14} name={f().entry?.seen?"check":"file_diff"} color={f().entry?.seen?t().success:t().muted}/>}>
       <Icon size={12} name={collapsed().has(f().folder!)?"chevron_right":"chevron_down"}/><Icon size={14} name="folder"/>
      </If>
      <Text style={{...text(12,500),flex:1,numberOfLines:1}}>{f().title}</Text>
      <If when={f().entry}>{e=><Text style={muted(11)}>#{e().turn} · {nameOf(e().harness)}</Text>}</If>
   </ActionButton>}
 </List>;
}
function DiffReader(p:Props&{turn:number;children:JSX.Element}){
 const c=p.c,place=c.resultPlace,sid=c.sid(),space=c.desk().id,turn=p.turn;
 const files=signal<Entry[]>([]),current=signal<Entry|null>(null),doc=signal<Detail|null>(null),error=signal(""),notice=signal("");
 const index=signal(0),busy=signal(false),ready=signal(false),confirm=signal(false),showPart=signal(false),whitespace=signal(false);
 const draft=signal(""),line=signal(1),side=signal("new"),comment=signal(false);
 const aggregate=signal(false);
 const step=computed(()=>doc()?.parts[index()]),partCount=computed(()=>doc()?.parts.length||0);
 let ref:DiffViewRef|undefined,token=0,disposed=false;
 const ask=<T,>(action:string,extra:object={})=>request<T>("changes",{_space:space,session:sid,turn,action,...extra});
 const valid=()=>!disposed&&sid===c.sid()&&c.desk().id===space;
 const args=(e:Entry)=>({turn:e.turn,written:e.written,path:e.path});
 function fail(e:unknown){error.set((e as Error).message)}
 function persist(e:Entry,body:string,l:number){
   void ask("note",{...args(e),body,line:l,side:side()}).catch(fail);
 }
 let pending:ReturnType<typeof setTimeout>|undefined;
 function flush(){
   if(!pending)return;clearTimeout(pending);pending=undefined;
   if(current())persist(current()!,draft(),line());
 }
 cleanup(()=>{flush();disposed=true;token++});
 function changeNote(body:string){
   draft.set(body);clearTimeout(pending);pending=setTimeout(flush,280);
 }
 async function loadFile(e:Entry,retain=false){
   flush();const ticket=++token,same=place().written===e.written;
   busy.set(true);error.set("");confirm.set(false);
   if(!retain){doc.set(null);index.set(0);showPart.set(false);notice.set("");comment.set(false);ref=undefined;}
   current.set(e);
   try{
     const first=files().filter(f=>f.path===e.path).at(-1);
     const data=await ask<Detail>("file",{...args(e),first:first?.written,firstTurn:first?.turn});
     if(!valid()||ticket!==token)return;
     doc.set(data);
     if(index()>=data.parts.length)index.set(0);
     if(!retain){
       draft.set(data.note?.body||"");line.set(data.note?.line||1);comment.set(!!draft());side.set(data.note?.side||"new");aggregate.set(!!data.cumulative&&!draft());
       const y=same?place().offset:0;c.rememberResult({turn,written:e.written,offset:y});
       if(y)requestAnimationFrame(()=>{if(valid()&&ticket===token)ref?.setScrollOffset({x:0,y})});
     }
   }catch(e){if(ticket===token)fail(e)}
   finally{if(ticket===token)busy.set(false)}
 }
 async function load(scope:string){
   if(scope==="git"){c.repoPage.set("变更");c.show("git");return}
   flush();const ticket=++token;busy.set(true);error.set("");notice.set("");confirm.set(false);
   try{
     const result=await ask<{entries:Entry[]}>("index",{scope});
     if(!valid()||ticket!==token)return;
     c.rememberResult({scope,turn});files.set(result.entries);ready.set(true);
     const item=result.entries.find(f=>f.written===place().written)??result.entries.find(f=>f.path===c.changes().find(a=>a.id===c.focusEvent())?.data.path)??result.entries[0];
     if(item)await loadFile(item);else{doc.set(null);current.set(null)}
   }catch(e){if(ticket===token)fail(e)}
   finally{if(ticket===token)busy.set(false)}
 }
 let pulse=c.resultPulse();
 effect(()=>{
   const next=c.resultPulse();
   if(pulse===next)return;
   pulse=next;
   untracked(()=>{if(valid()&&!busy())void load(place().scope)});
 });
 untracked(()=>void load(place().scope));
 async function update(action:string){
   const e=current(),preview=doc(),block=step();if(!e||!preview||busy())return;
   busy.set(true);error.set("");notice.set("");
   try{
     const value=action==="seen"?!e.seen:!block?.kept;
     await ask(action,{...args(e),token:preview.token,only:e.path,key:block?.key,keys:preview.linked||[block?.key],value});
     if(!valid())return;
     if(action==="seen"){
       const next={...e,seen:Number(value)};current.set(next);files.update(all=>all.map(f=>f.written===e.written?next:f));
       if(place().scope==="unread")await load("unread");
     }else{
       await loadFile(e,true);
       if(action==="restore"){
         // This reader has already loaded the new file. Refresh other views
         // without discarding its selection, comment or success message.
         pulse=c.resultPulse()+1;c.resultPulse.set(pulse);
       }
       notice.set(action==="restore"?"已撤销所选修改，仍可查看原始差异":value?"已记录保留，文件和暂存区不变":"已撤回认可，文件未变");
     }
   }catch(e){fail(e)}finally{busy.set(false);confirm.set(false)}
 }
 const other=()=>current()?.harness==="codex"?"claude":"codex";
 function quoteLines(range:{side:string;start:number;end:number}){
   const f=current(),d=doc();if(!f||!d||aggregate())return;
   const q=diffSelection(f,d,range);
   if(q)c.selection(q.key,q.label,q.body,q.turn);
   else notice.set("该行没有可引用的文本");
 }
 function askAbout(fix:boolean,quick=false){
   const e=current(),d=doc();if(!e||!d||c.multi()||c.lineDraft()||c.wf.intent()>=0){error.set("请先完成当前编排或行内提问，再选择单个执行者");return;}
   const label=e.path+" · #"+e.turn+" · "+(side()==="old"?"原文件":"修改后")+" L"+line();
   const patch=(d.undone?"本轮对该文件的修改已撤销，以下为历史差异。\n":"")+d.patch+(d.manual?"\n后续变化，需要按当前文件核对\n"+d.manual:"");
   c.askLine(quick?"Review 这份修改，核对当前版本，列出问题和建议。":(fix?"请先核对当前文件，只修复标注的问题。":"请解释标注位置并回答这个问题。")+"\n"+label+"\n"+draft(),patch,label,quick?other():c.target());
   if(fix&&c.lineDraft())c.permission("ask");
 }
 const choices=()=>Object.entries(scopes).map(([id,label])=>({label,checked:place().scope===id,onSelect:()=>void load(id)}));
 return <View style={{flex:1,minHeight:0}}>
   <View style={{...row,paddingHorizontal:11,paddingVertical:7,gap:4}}>
    <Selector choice id="result-scope" plain label={scopes[place().scope]} options={choices}/>
    <Text style={{...muted(11),flex:1}}>{files().length?files().length+" 份":""}</Text>
    <Selector choice id="diff-layout" plain label={place().split?"并排":"行内"} options={()=>[
      {label:"行内",checked:!place().split,onSelect:()=>c.rememberResult({split:false})},
      {label:"并排",checked:place().split,onSelect:()=>c.rememberResult({split:true})},
      {label:"忽略空白差异",checked:whitespace(),onSelect:()=>whitespace.update(v=>!v)}]}/>
    <IconButton id="diff-refresh" icon="rotate_ccw" label="重新核对文件" action={()=>void load(place().scope)} size={14}/>
   </View>
   <If when={error()}><Text style={{...text(12,500,t().warning),padding:10}}>{error()}</Text></If>
   <If when={ready()&&!files().length}>
    <If when={place().scope==="turn"&&c.changes().some(a=>a.turn===turn)} else={<Text style={{...muted(),padding:16}}>{place().scope==="unread"?"没有未读的受管修改":"该范围没有受管修改"}</Text>}>{p.children}</If>
   </If>
   <If when={files().length}>
    <FileTree files={files()} focus={current()?.written||0} open={e=>{if(!busy())void loadFile(e)}}/>
   </If>
   <If when={doc()}>{d=><View style={{flex:1,minHeight:0}}>
    <View style={{...row,gap:3,borderTopWidth:1,borderColor:t().line,paddingHorizontal:11,paddingVertical:5}}>
     <ActionButton variant="ghost" size="sm" testID="diff-seen" onPress={()=>void update("seen")}
      style={[actionLayout.row, {...row,flex:1,gap:5,padding:4}]}>
      <Icon name={current()?.seen?"check":"file_diff"} size={13} color={current()?.seen?t().success:t().muted}/>
      <Text style={muted(12)}>{current()?.seen?"已查看":"标记已查看"}</Text>
     </ActionButton>
     <IconButton icon="chevron_left" label="上一处修改" action={()=>void ref?.previousHunk()}/>
     <IconButton icon="chevron_right" label="下一处修改" action={()=>void ref?.nextHunk()}/>
     <IconButton id="diff-note" icon="square_pen" label="选行评论" action={()=>{notice.set("");aggregate.set(false);comment.update(v=>!v);showPart.set(false);confirm.set(false)}}/>
     <IconButton icon="external_link" label="查看对应版本" action={()=>c.locate(c.cwd()!,current()!.path,line(),side()==="old"?current()?.prior||undefined:d().version)}/>
    </View>
    <If when={d().cumulative}>{full=>
      <View style={{...row,gap:4,paddingHorizontal:10,paddingBottom:7}}>
       <Button id="cumulative" label={aggregate()?"只看本轮":"查看累计"} action={()=>{aggregate.update(v=>!v);comment.set(false);showPart.set(false);confirm.set(false)}}/>
       <Text style={{...muted(11),flex:1}}>{aggregate()?"#"+full().turn+" 之前 → #"+current()?.turn+" · 可能包含期间其他修改":"查看 #"+current()?.turn+" 的原始差异"}</Text>
      </View>
    }</If>
    <If when={d().undone||d().manual}><Text style={{...text(12,500,t().warning),paddingHorizontal:14,paddingBottom:8}}>{d().undone?"本轮对该文件的修改已撤销 · 以下为原始差异":"此后文件有变化 · 这里展示的是当时的修改"}</Text></If>
    <DiffView {...codeMetrics} styles={diffStyles()} ref={r=>{ref=r}} testID="patch" oldValue={aggregate()&&d().cumulative?d().cumulative!.before:d().before} newValue={d().after} ignoreWhitespace={whitespace()}
      language={current()?.path} layout={place().split?"split":"unified"} lineNumbers softWrap selectLineOnPress
      onScroll={e=>{if(valid()&&Math.abs((place().offset||0)-e.offset.y)>12)c.rememberResult({offset:e.offset.y})}}
      onLineSelectionChange={e=>{if(e.range)quoteLines(e.range)}}
      onLineNumberPress={e=>{if(aggregate()){notice.set("切到单轮差异后可选行评论");return}line.set(e.line.number);side.set(e.line.side);comment.set(true);showPart.set(false);confirm.set(false);if(draft())changeNote(draft())}}
      style={{flex:1,minHeight:55}}/>
    <View style={{borderTopWidth:1,borderColor:t().line,padding:12,gap:9}}>
     <If when={comment()}>
       <Text style={muted(12,500)}>{(side()==="old"?"原文件":"修改后")+" L"+line()+" · "+current()?.path}</Text>
       <Textarea accessibilityLabel="写下问题或修改要求…" testID="diff-comment" placeholder="写下问题或修改要求…" value={draft()} onChange={e=>changeNote(e.value)} style={field(60)}/>
       <View style={{...row,gap:6,flexWrap:"wrap"}}>
        <Button label="取消" action={()=>comment.set(false)}/>
        <If when={!aggregate()}><Button id="quote-diff-line" label="引用此行" action={()=>quoteLines({side:side(),start:line()-1,end:line()-1})}/></If>
        <Button label="追问" disabled={!draft().trim()} action={()=>askAbout(false)}/>
        <Button label="请求修复" disabled={!draft().trim()} action={()=>askAbout(true)}/>
       </View>
     </If>
     <If when={showPart()?step():undefined}>{b=><View style={{gap:6}}>
       <View style={{...row,gap:6}}>
        <Selector id="block-picker" plain label={"修改块 "+(index()+1)+" / "+partCount()} options={()=>d().parts.map((v,i)=>({label:"修改块 "+(i+1)+"  "+v.diff.split("\n")[0].slice(0,32),hint:v.conflict?"冲突":v.kept?"已保留":"",checked:i===index(),onSelect:()=>{index.set(i);confirm.set(false);notice.set("")}}))}/>
        <View style={{flex:1}}/><IconButton icon="x" label="收起处理选项" action={()=>{showPart.set(false);confirm.set(false)}}/>
       </View>
       <Scroll style={{maxHeight:105,backgroundColor:t().fill,borderRadius:radii.field}} contentStyle={{padding:8}}><Note body={b().diff} mono/></Scroll>
       <If when={b().conflict}><Text style={text(12,500,t().warning)}>与后续修改重叠，请手动核对</Text></If>
       <If when={confirm()} else={
        <View style={{...row,gap:6}}>
         <Button id="block-keep" label={b().kept?"撤回保留":"保留此块"} icon={b().kept?"check":undefined} disabled={busy()||b().conflict&&!b().kept} action={()=>void update("mark")}/>
         <Button id="block-undo" label="撤销此块…" reason={b().conflict?"与后续修改重叠，需先手动核对":undefined} disabled={busy()||b().conflict} action={()=>confirm.set(true)}/>
        </View>
       }>
        <Text style={text(12,500,t().warning)}>{(d().linked?"移动前后的文件需一起恢复。":"将恢复选中部分，保留其他修改。")+" Shell 改过且检查点没有覆盖的文件、另一路并行副本，以及此后的手改不会撤回。"}</Text>
        <View style={{...row,gap:6}}>
         <Button label="取消" action={()=>confirm.set(false)}/><Button id="block-confirm" label="确认撤销" disabled={busy()} action={()=>void update("restore")}/>
        </View>
       </If>
     </View>}</If>
     <If when={notice()}><Text style={muted()}>{notice()}</Text></If>
     <If when={!aggregate()&&!comment()&&(!showPart()||!step())}>
       <View style={{...row,gap:5,flexWrap:"wrap"}}>
         <Button id="process-blocks" label={partCount()?"逐块处理 · "+partCount():"已处理"} disabled={!partCount()} action={()=>showPart.set(true)}/>
         <View style={{flex:1}}/><Button id="review" icon={other()} label="快速审查" action={()=>askAbout(false,true)} disabled={busy()||c.pending()}/>
       </View>
     </If>
    </View>
   </View>}</If>
 </View>;
}
