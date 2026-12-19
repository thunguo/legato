export type Criterion={anchor:number;item:string;title:string;revision:number;case?:string};
export type CheckRule={line:string;dir?:string;env?:string;title?:string;case?:string;bindings?:Criterion[]};
export type Profile={root:string;found:string[];saved:Partial<Policy>&{rev:number;lead?:string}};
export type TaskPlan={title:string;steps:string;criteria:string;turn:number;created:boolean};
export type Policy={
 depth?:"chat"|"execute"|"deliver";checks?:CheckRule[];profileRoot?:string;profileRev?:number;inherit?:boolean;parallel?:boolean;
 mode:"manual"|"suggest"|"auto";continuous:boolean;rounds:number;minutes:number;calls:number;fixes:number;
 independent:boolean;background:boolean;allowed:string[];reviewer:string;access:"read"|"ask";path:string;command:string;
};
export function defaults():Policy{
 return {mode:"suggest",continuous:false,rounds:6,minutes:30,calls:6,fixes:0,independent:false,background:false,allowed:["codex","claude"],reviewer:"",access:"read",path:"",command:""};
}
export type Mandate={
 id:number;session:number;goal:number;scope:"task"|"project";topic:string;body:string;quote:string;source?:number;
 previous?:number;state?:string;confidence:string;created?:number;affected?:number[];
};
export type Ticket={
 turn:number;harness:string;kind:string;node?:string|null;state:string;created:number;
 start:number|null;end:number|null;claimed:number
};
export type Mission={
 plan?:TaskPlan;criteria?:Criterion[];workTurn?:number;receipts?:{line:string;body:string;ok:boolean;empty?:boolean;turn?:number}[];
 steps?:Ticket[];
 id:number;session:number;goal:number;title:string;policy:Policy;rev:number;state:string;reason:string;phase:string;lead:string;
 origin?:number;turn?:number;flow?:number;run?:number;used:number;calls:number;fixes:number;deadline:number;
 shared?:{id:number;topic:string;body:string}[];request?:{kind:string;reason:string;task:string;target:string};explanation?:string;log:{time:number;text:string}[];
 issues?:string[];deferred?:string[];authors?:string[];changes?:number;check?:{ok:boolean;empty?:boolean;body?:string};review?:{pass:boolean;evidence:string};reviewer?:string;
};
export type Coordination={plan?:TaskPlan;criteria?:Criterion[];runs:Mission[];records:Mandate[];pending:Mandate[]};
export const modes={manual:"手动调度",suggest:"建议调度",auto:"自主调度"};
export const needsAction=(r:Mission)=>["ask","triage","changed","blocked","limited","paused"].includes(r.state);
export function summary(p:Policy){
 return p.depth==="chat"?"对话 · 只读":p.depth==="execute"?"执行 · 本次操作":(p.continuous?"做到验收通过":"本次安排")+" · "+p.calls+" 次调用上限 · "+p.minutes+" 分钟";
}
