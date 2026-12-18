import {signal,computed,windowSize} from "nsh";
import type {Group,Instance,Harness} from "./client";
export type StepKind="read"|"write"|"check"|"gate"|"human"|"compare";
export type Node={project?:string;references?:string[];outputs?:string[];id:string;title:string;kind:StepKind;prompt:string;deps:string[];harness:string;profile?:string;model?:string;effort?:string;team?:Instance[];condition?:string;command?:string;strict?:boolean;x?:number;y?:number;input?:string};
export type Graph={title:string;nodes:Node[]};
export type Step={project?:string;checkpoint?:number;checkpointError?:string;state:string;progress?:{label?:string;text?:string};phase?:string;input?:string;output?:string;question?:string;questions?:{text:string;answer?:string}[];consult?:number;queue?:string;title:string;version:number;turn?:number;pass?:boolean;compact?:boolean;group?:Group;evidence?:{kind:string;body:string;ok:number;label:string}[]};
export type Run={id:number;version:number;state:string;steps:Record<string,Step>;from?:number};
export type Flow={session:number;after:number;id:number;rev:number;title:string;planning?:{turn:number;base:number};proposal?:Graph;error?:string;requests:{text:string;reply?:string;turn:number;harness:Harness}[];versions:Graph[];runs:Run[];events:{id:number;run:number;version:number;node:string;at:number;detail:Step&{action?:string;text?:string}}[]};
export type Preview={affected:{node:string;title:string;removed:boolean;before:string}[];grants:{node:string;kind:StepKind;title:string;command:string}[];writes:{node:string;slot?:number;body:string}[];from:number;to:number};
type Pointer={session:number;flow:number;title:string;paused?:boolean};
export type Decision=Pointer&{rev:number;node:string;version:number;run:number;step:Step};
export type Work={items:Flow[];inbox:Decision[];running:Pointer[];templates:{title:string;graph:Graph;id:number}[]};
export const emptyWork:Work={items:[],inbox:[],running:[],templates:[]};
export const kinds={read:"只读",write:"修改",check:"检查",gate:"判断",human:"人工决定",compare:"候选比较"};
export const conditions:Record<string,string>={all:"全部通过",any:"任一通过",settled:"全部结束",yes:"通过时",no:"未通过时"};
export const phases:Record<string,string>={running:"运行中",active:"执行中",stopped:"已停止",skipped:"已跳过",failed:"未通过",done:"已完成",paused:"已暂停",waiting:"等待审批",choice:"等待选择",human:"等待决定",queued:"排队中",pending:"待开始",cancelled:"已取消",unknown:"待核实"};
export const phase=(step?:Step)=>step?.pass===false?"未通过":step?.queue?"排队写入":phases[step?.state==="active"?step.phase||"active":step?.state||"pending"]||"待处理";
export const live=(r?:Run)=>!!r&&["running","paused"].includes(r.state);
export const explicitFlow=(s:string)=>/^\s*(?:创建|编排|生成)工作流/i.test(s);
export const plannerText=(s:string)=>/^\s*\/workflow\b/i.test(s)||explicitFlow(s)||((s.match(/#[\w-]+/g)?.length??0)>=2&&/分工|然后|分别|完成后|再让|之后|并行|审查|并且|再请|then|after|review/i.test(s));
export const clone=<T,>(o:T):T=>JSON.parse(JSON.stringify(o));
export const emptyGraph=():Graph=>({title:"新工作流",nodes:[]});
export const newNode=(k:string,h:string):Node=>({id:k,title:"新步骤",prompt:"",kind:"read",deps:[],outputs:[],harness:h});
export const pair=():Instance[]=>[{harness:"codex",model:"",effort:"",access:"read"},{harness:"claude",model:"",effort:"",access:"read"}];
export function cleanGraph(g:Graph):Graph{
  return {title:typeof g.title==="string"?g.title:"新工作流",nodes:(g.nodes||[]).map((n,i)=>({
    id:String(n.id||"n"+(i+1)),title:String(n.title||""),kind:n.kind||"read",prompt:String(n.prompt||""),
    project:typeof n.project==="string"?n.project:undefined,references:Array.isArray(n.references)?n.references.map(String):undefined,outputs:Array.isArray(n.outputs)?n.outputs.map(String):undefined,
    deps:Array.isArray(n.deps)?n.deps.map(String):[],harness:String(n.harness||""),profile:String(n.profile||""),model:String(n.model||""),effort:String(n.effort||""),
    command:n.command||"",condition:n.condition||"all",strict:!!n.strict,team:Array.isArray(n.team)?n.team.filter(m=>!!m&&typeof m==="object"):[],
    x:typeof n.x==="number"?n.x:undefined,y:typeof n.y==="number"?n.y:undefined,input:n.input||""
  }))};
}
export function diff(a:Graph,b:Graph){
 const ids=[...new Set([...a.nodes,...b.nodes].map(n=>n.id))];
 return ids.map(k=>{
   const l=a.nodes.find(n=>n.id===k),r=b.nodes.find(n=>n.id===k);
   if(!l)return "新增 · "+r?.title;
   if(!r)return "移除 · "+l.title;
   const fields=["title","kind","harness","profile","prompt","deps","condition","command","model","team","effort","strict","input","project","references","outputs","x","y"] as const;
   const names=["名称","类型","执行者","指令","前序","条件","命令","模型","实例","强度","通过要求","引用","目标项目","参考项目","上游答复","位置","位置"];
   const changed=fields.map((f,i)=>JSON.stringify(l[f])===JSON.stringify(r[f])?"":names[i]).filter(Boolean);
   return changed.length?r.title+" · "+[...new Set(changed)].join("、"):"";
 }).filter(Boolean);
}
export function flowState(work:()=>Work,session:()=>number){
 const open=signal(false),intent=signal(-1),fid=signal(0),version=signal(0),runId=signal(0),selection=signal(""),panelWidth=signal(0);
 const width=computed(()=>Math.max(365,Math.min(panelWidth()||Math.round(windowSize().width*.47),windowSize().width-438)));
 const items=computed(()=>work().items.filter(f=>f.session===session()));
 const current=computed(()=>items().find(f=>f.id===fid()));
 const draft=signal<Graph|null>(null),base=signal(0),undoList=signal<Graph[]>([]),source=signal("");
 const run=computed(()=>runId()?current()?.runs.find(r=>r.id===runId()):current()?.runs.at(-1));
 const number=computed(()=>version()||current()?.versions.length||0);
 const saved=computed(()=>current()?.versions[number()-1]||emptyGraph());
 const graph=computed(()=>{
   if(draft())return draft()!;
   const kept=saved();
   if(kept.nodes.length)return kept;
   const proposed=current()?.proposal;
   return proposed?.nodes.length?cleanGraph(proposed):kept;
 });
 const node=computed(()=>graph().nodes.find(n=>n.id===selection()));
 const stateOf=(k:string)=>run()?.version===number()?run()?.steps[k]:undefined;
 const step=computed(()=>stateOf(selection()));
 const tab=signal<"map"|"history"|"templates"|"impact"|"proposal"|"details"|"nodes">("map");
 const preview=signal<{preview:Preview;rev:number}|null>(null);
 const viewports=new Map<string,{scale:number;follow?:boolean;offset:{x:number;y:number}}>();
 const savedDrafts=new Map<string,{graph:Graph;base:number}>();
 const key=()=>session()+"/"+fid();
 function stash(){
   if(draft())savedDrafts.set(key(),{graph:draft()!,base:base()});
   else savedDrafts.delete(key());
   draft.set(null);selection.set("");intent.set(-1);source.set("");undoList.set([]);tab.set("map");preview.set(null);
 }
 function select(id:number,r=0,v=0,resuming=false){
   if(!resuming)stash();
   fid.set(id);version.set(v);runId.set(r);
   const last=savedDrafts.get(key());
   if(last){draft.set(last.graph);base.set(last.base);}
   open.set(true);
 }
 function change(next:Graph){
   if(!draft())base.set(current()?.versions.length||0);
   undoList.set([...undoList().slice(-39),graph()]);
   draft.set(next);
 }
 function undo(){
   const older=undoList().at(-1);
   if(older){draft.set(older);undoList.set(undoList().slice(0,-1));}
 }
 function clear(){draft.set(null);savedDrafts.delete(key());undoList.set([]);selection.set("");tab.set("map");}
 function update(id:string,patch:Partial<Node>){
   change({...graph(),nodes:graph().nodes.map(n=>n.id===id?{...n,...patch}:n)});
 }
 function add(input="",title="新步骤",h="codex"){
   let i=1;while(graph().nodes.some(n=>n.id==="n"+i))i++;
   const n={...newNode("n"+i,h),title,input,deps:node()?[node()!.id]:[]};
   change({...graph(),nodes:[...graph().nodes,n]});selection.set(n.id);tab.set("map");
 }
 function remove(id:string){
   change({...graph(),nodes:graph().nodes.filter(n=>n.id!==id).map(n=>({...n,deps:n.deps.filter(d=>d!==id),outputs:n.outputs?.filter(d=>d!==id)}))});selection.set("");
 }
 function link(a:string,b:string){
   const n=graph().nodes.find(n=>n.id===b);if(!n||a===b)return;
   update(b,{outputs:n.outputs?.filter(d=>d!==a),deps:n.deps.includes(a)?n.deps.filter(v=>v!==a):[...n.deps,a]});source.set("");
 }
 return {viewports,open,stateOf,intent,fid,version,runId,selection,panelWidth,width,items,current,draft,base,undoList,source,run,number,saved,graph,node,step,tab,preview,stash,select,change,undo,clear,update,add,remove,link};
}
