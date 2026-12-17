import type { Instance, Material, Model, Question, Tab, Job, Turn } from "./client";

// The dock and the transcript must show the exact same proposal. Only a
// validated command can reach the per-turn approval action.
export function terminalReply(body:string){
  try{
    const value=JSON.parse(body);
    const command=value?.command;
    if(typeof command!=="string"||command.length>4096)return;
    if(command&&(!/^[A-Za-z0-9_][A-Za-z0-9_.+-]*(?: +[A-Za-z0-9_./@=:+,-]+)*$/.test(command)||
      (/^git(?: |$)/.test(command)&&command!=="git diff"&&command!=="git status --short")))return;
    return {command,reason:typeof value.reason==="string"?value.reason:""};
  }catch{return}
}

export const tools: Record<Tab,{label:string;icon:string}>={
  flow:{label:"工作流",icon:"workflow"},files:{label:"文件",icon:"files"},
  diff:{label:"差异",icon:"file_diff"},git:{label:"Git",icon:"git_branch"},
  context:{label:"上下文",icon:"layers"},log:{label:"执行记录",icon:"activity"}
};
export type ChangeRef={flow:number;run:number;node:string;index:number};
export type Place={change?:ChangeRef;tab:Tab;event:number;group:number;member:number;file:string;repo:string};
export function pushTrail(stack:Place[],current:Place,next:Tab){
  if(current.tab===next)return stack;
  const at=stack.findIndex(item=>item.tab===next);
  return at<0?[...stack,current]:stack.slice(0,at);
}
export const flowKey=(q:{flow:number;run:number})=>"workflow-"+q.flow+"-"+q.run;
export const requestKey=(q:Pick<Question,"flow"|"run"|"id"|"anchor">)=>q.flow?flowKey({flow:q.flow,run:q.run||0}):q.anchor?"round-"+q.anchor:"ask-"+q.id;
// One row per workflow, even when several nodes are executing together.
export function runningTotal(jobs:Pick<Job,"state"|"flow">[],worker:boolean){
  if(!worker)return 0;
  const flows=new Set<number>();
  let singles=0;
  for(const j of jobs)if(j.state==="running"){
    if(j.flow)flows.add(j.flow);else singles++;
  }
  return singles+flows.size;
}
export const activeAdvice=(state:string)=>["queued","running","waiting","blocked"].includes(state);
export const intensity:Record<string,string>={none:"关闭",minimal:"最低",low:"低",medium:"中",high:"高",xhigh:"极高",max:"最高"};
export const levelName=(v:string)=>intensity[v]||v||"默认";
// Anchor is relative to the viewport centre. Keep the same graph point underneath it.
export function zoomOffset(offset:{x:number;y:number},anchor:{x:number;y:number},ratio:number){
  return {x:anchor.x+(offset.x-anchor.x)*ratio,y:anchor.y+(offset.y-anchor.y)*ratio};
}
export type Catalog=Partial<Record<string,Model[]>>;
export function modelFor(p:Pick<Instance,"harness"|"model">,catalog:Catalog){
  const list=catalog[p.harness]||[];
  return p.model?list.find(v=>v.id===p.model):list.find(v=>v.isDefault);
}
// Keep the inherited selection empty on the wire. Only the presentation resolves it.
export function modelSummary(members:Instance[],catalog:Catalog,separator=" · "){
  const items=members.map(p=>{
    const m=modelFor(p,catalog);
    const level=p.effort||m?.defaultEffort||"";
    const local=m?.id==="default"&&/^Default/i.test(m.title);
    return {name:local?(p.model?"执行者推荐":"本机默认"):m?.title||p.model,id:m?.id||p.model,level:level==="default"||!level?"":level};
  });
  const first=items[0];
  if(!first?.name||items.some(item=>!item.name))return items.length>1?"分别设置":"默认";
  const count=new Set(items.map(x=>x.id)).size;
  if(count>1)return count+" 种模型";
  if(items.some(x=>x.name!==first.name))return "分别设置";
  if(items.some(x=>x.level!==first.level))return first.name+separator+"强度不同";
  return first.name+(first.level?separator+levelName(first.level==="default"?"":first.level):"");
}
export function tuneLevel(p:Instance,level:string,catalog:Catalog){
  if(!level)return {...p,effort:""};
  const m=modelFor(p,catalog);
  if(!m?.levels.includes(level))return p;
  // An inherited default stays inherited. The native adapter resolves it at dispatch.
  return {...p,effort:level};
}
export function groupTune(team:Instance[],level:string,catalog:Catalog){
  const applied:string[]=[],skipped:string[]=[];
  const members=team.map((p,i)=>{
    const next=tuneLevel(p,level,catalog);
    (next===p?skipped:applied).push(String.fromCharCode(65+i));
    return next;
  });
  return {members,applied,skipped};
}


// Look only at the word under the caret. An email or an inline URL is never
// a command. Replacing a suggestion must leave the rest of the draft intact.
export function triggerWord(value:string,end:number){
  const left=value.slice(0,end);
  const token=left.match(/(?:^|\s)([@#$][^\s@#$]*)$/)?.[1]||left.match(/^\/[\w-]*$/)?.[0]||"";
  if(!token)return null;
  const tail=value.slice(end).match(/^[^\s@#$]*/)?.[0]||"";
  return {tag:token[0],query:token.slice(1),start:end-token.length,end:end+tail.length};
}

export function matchScore(label:string,query:string){
  const s=label.toLowerCase(),q=query.toLowerCase();
  if(!q||q===s)return 0;
  const start=s.indexOf(q);
  if(start>=0)return start===0?1:2+start;
  let at=-1;
  for(const ch of q){at=s.indexOf(ch,at+1);if(at<0)return Infinity}
  return 1000+at;
}

// One-shot grants and the old automatic write mode are never draft defaults.
export function draftAccess(a:Instance["access"]){
  return a==="full"||a==="auto"?"ask" as const:a;
}

// A retry or edited version is a new operation. Never carry over a write grant.
export function revisionPrefs(harness:string,plan:boolean,project:boolean,options:Partial<Instance>){
  const readOnly=!project||plan||harness==="pi"||!options.access||options.access==="read";
  return {harness,plan,model:options.model||"",effort:options.effort||"",profile:options.profile||"",
    access:readOnly?"read" as const:"ask" as const};
}

// Local text files have no persistent id. A basename isn't unique across folders.
export function mergeMaterials(before:Material[],incoming:Material[]){
  const list=[...before];
  for(const item of incoming){
    const i=list.findIndex(f=>item.image?item.image===f.image:item.id?item.id===f.id:
      !f.id&&!f.image&&(item.originalName??item.name)===(f.originalName??f.name)&&item.parent===f.parent&&item.text===f.text);
    if(i>=0){if(item.id||item.image)list[i]=item;continue}
    if(item.image||item.id){list.push(item);continue}
    let name=item.name,n=2;
    while(list.some(f=>f.name===name))name=item.name+" ("+(n++)+")";
    list.push(name===item.name?item:{...item,originalName:item.originalName??item.name,name});
  }
  return list;
}

// Collapse adjacent successful operations only. A failure or open approval
// always gets its own row and splits the surrounding groups.
export function activityGroups<T extends {kind:string;id:number;data:{ok:boolean;label:string}}>(items:T[]){
  const groups:{key:number;label:string;items:T[]}[]=[];
  for(const item of items){
    const label=item.kind==="action"||!item.data.ok?"":item.kind==="diff"?"文件修改":
      /^(读取|搜索|列出|原生读取|只读参考)/.test(item.data.label)?"查找与阅读":
      item.data.label.startsWith("运行 ")?"运行命令":"";
    const last=groups.at(-1);
    if(label&&last?.label===label)last.items.push(item);
    else groups.push({key:item.id,label,items:[item]});
  }
  return groups;
}

// Reordering a queue doesn't change its IDs. Apply the same order to chat,
// prompt recall, the context inspector and the default for the next turn.
export function conversationOrder<T extends Pick<Turn,"state"|"options"|"dispatchOrder">>(rows:T[]):T[]{
  const visible=rows.filter(t=>!t.options.moved && !(t.options.staged && !t.dispatchOrder &&
    (t.state==="blocked"||t.state==="queued"||t.state==="cancelled")));
  const started=visible.filter(t=>t.dispatchOrder).sort((a,b)=>a.dispatchOrder!-b.dispatchOrder!);
  let next=0;
  return visible.map(row=>row.dispatchOrder?started[next++]:row);
}

export function maskExcerpt(value:string,start:number,end:number){
  const from=Math.max(0,Math.min(start,end)),to=Math.min(value.length,Math.max(start,end));
  if(to<=from)return value;
  return value.slice(0,from)+"[已遮盖]"+value.slice(to);
}

// DiffView reports zero-based, inclusive lines on one revision.
export function diffSelection(file:{path:string;turn:number;written:number},detail:{before:string;after:string},
                              range:{side:string;start:number;end:number}){
  const {start,end,side}=range;
  const lines=(side==="old"?detail.before:detail.after).split("\n");
  if(start<0||end<start||end>=lines.length)return;
  const body=lines.slice(start,end+1).join("\n");
  if(!body.trim())return;
  const label=file.path+" · #"+file.turn+" 版本 "+file.written+" · "+(side==="old"?"修改前":"修改后")+" L"+(start+1)+(end===start?"":"–"+(end+1));
  return {key:"diff-"+file.written,label,body,turn:file.turn};
}
