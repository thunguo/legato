import type { Instance, Model, Question, Tab } from "./client";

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
export const activeAdvice=(state:string)=>["queued","running","waiting","blocked"].includes(state);
export const intensity:Record<string,string>={none:"关闭",minimal:"最低",low:"低",medium:"中",high:"高",xhigh:"极高",max:"最高"};
export const levelName=(v:string)=>intensity[v]||v||"默认";
export type Catalog=Partial<Record<string,Model[]>>;
export function modelFor(p:Pick<Instance,"harness"|"model">,catalog:Catalog){
  const list=catalog[p.harness]||[];
  return p.model?list.find(v=>v.id===p.model):list.find(v=>v.isDefault);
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

