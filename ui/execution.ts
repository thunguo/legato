import type {Activity,InteractionActivity,Turn} from "./client";
import {locale,tr} from "./i18n/index.ts";
import {
  burstSummary,
  classifyOperation,
  formatBurstHeadline,
  operationName,
  shellPattern as shell,
  shortTitle,
  splitOutputErrorLines,
  type ClassifiedOp,
  type OpKind,
} from "./executionLogic";

export {
  burstSummary,
  classifyOperation,
  operationName,
  shortTitle,
  splitOutputErrorLines,
  type ClassifiedOp,
  type OpKind,
};

export type Operation=Activity&{result:"active"|"unknown"|"failed"|"success"|"retried"};
type Run=Pick<Turn,"turn"|"state">;
export type Feedback={items:Operation[];failed:number;unknown:number;success:number;active:Operation[]};
export function progressLabel(label:string,via?:string){
  const name=operationName(label,via);
  return name==="工具调用"?"正在使用工具":name==="Git 操作"?"正在执行 Git 操作":"正在"+name;
}
export function operationTitle(item:Activity){return shortTitle(item.data.label,item.data.via)}
export function outputText(label:string,body:string){
  for(const header of [label,label+" · 完成",label+" · 未完成"]){
    if(header&&body.startsWith(header+"\n"))return body.slice(header.length+1);
  }
  return body;
}

// A completed turn alone proves nothing about a failed operation. Compare only
// later commands in the same turn, never two generic tool titles or file writes.
const syntaxFailure=/(?:^|\n)(?:\/[\w./-]+\/)?(?:zsh|bash|sh):[^\n]*(?:unmatched|parse error|syntax error|unexpected EOF)/i;
function shellTokens(command:string){
  // Only used for a shell that failed to parse. Ignore quoting and nested
  // shell launchers, retaining the arguments, redirects and pipeline operators.
  return command.replace(/(^|[;\n|&])\s*(?:\/[\w./-]+\/)?(?:zsh|bash|sh)\s+-[lf]*c\s+/g,"$1 ")
    .replace(/\\+(?=["'])|["']/g,"").replace(/\s+/g," ").trim();
}
type CommandRecord={kind?:string;turn?:number;label:string;via?:string;root?:string;body?:string;ok?:boolean|number};
export function commandRetries(items:CommandRecord[],done:boolean){
  const retries=new Set<number>();
  if(!done||!items.some(e=>e.ok!=null&&!e.ok))return retries;
  const exact=new Set<string>(),parsed=new Set<string>();
  for(let i=items.length-1;i>=0;i--){
    const {kind,label,via,body,turn,root,ok}=items[i];
    if((kind&&kind!=="tool")||ok==null||operationName(label,via)!=="运行命令")continue;
    const prefix=JSON.stringify([turn,via||"",root||""])+"\n";
    if(ok){
      exact.add(prefix+label);
      if(shell.test(label))parsed.add(prefix+shellTokens(label));
    }else if(exact.has(prefix+label)||(shell.test(label)&&syntaxFailure.test(outputText(label,body||""))&&parsed.has(prefix+shellTokens(label)))){
      retries.add(i);
    }
  }
  return retries;
}
function summarize(items:Operation[],done:boolean):Feedback{
  let success=0,failed=0,unknown=0;
  const active:Operation[]=[];
  for(const op of items){
    if(op.result==="active")active.push(op);
    if(op.result==="unknown")unknown++;
    if(op.result==="success")success++;
    if(op.result==="failed")failed++;
  }
  if(failed&&done){
    const commands=items.map(({data,kind,result})=>({kind,label:data.label,body:data.body,via:data.via,root:data.root,
      ok:result==="unknown"?undefined:data.ok}));
    for(const i of commandRetries(commands,done)){items[i].result="retried";failed--}
  }
  return {items,success,failed,unknown,active};
}

// An ACP tool_call and its updates share an id. Other adapters emit an action
// followed by a tool result or diff. Preserve the source records verbatim.
export function executionIndex(activity:(Activity|InteractionActivity)[],turns:Run[]){
  const states=new Map(turns.map(t=>[t.turn,t.state]));
  const pending=new Map<string,Activity>(),closed=new Set<string>();
  const batch:Activity[]=[];
  for(const e of activity){
    if(e.kind==="interaction")continue;
    const id=e.data.key?JSON.stringify([e.turn,e.data.key]):"";
    if(e.kind!=="action"){
      if(id){pending.delete(id);closed.add(id)}
      batch.push(e);continue;
    }
    if(!id){batch.push(e);continue}
    if(closed.has(id))continue;
    const prev=pending.get(id);
    if(prev?.data.status==="completed"||prev?.data.status==="failed")continue;
    const label=prev&&(!e.data.label||e.data.label==="原生工具")?prev.data.label:e.data.label;
    pending.set(id,{...e,id:prev?.id??e.id,data:{...prev?.data,...e.data,label}});
  }
  batch.push(...pending.values());
  batch.sort((a,b)=>a.id-b.id);
  const rows=new Map<number,Operation[]>(),events:Operation[]=[];
  for(const e of batch){
    const state=states.get(e.turn),s=e.data.status;
    const result:Operation["result"]=e.kind!=="action"?e.data.ok==null?"unknown":e.data.ok?"success":"failed":
      s==="completed"?"success":s==="failed"?"failed":
      state==="running"||state==="waiting"?"active":"unknown";
    const op:Operation={...e,kind:e.kind==="action"&&(s==="completed"||s==="failed")?"tool":e.kind,
      data:{...e.data,ok:result==="success",label:e.data.label||"原生工具"},result};
    if(!rows.has(e.turn))rows.set(e.turn,[]);
    rows.get(e.turn)!.push(op);events.push(op);
  }
  const byTurn=new Map<number,Feedback>();
  for(const [id,items] of rows)byTurn.set(id,summarize(items,states.get(id)==="done"));
  return {events,byTurn};
}


export type ReplyPiece={key:string;text?:string;id?:number};
export function replySource(turn:{partial?:string;streamText?:string;deltaChars?:number;cuts?:{id:number;at:number}[]},body:string){
  if(turn.partial!=null)return {text:turn.partial,cuts:turn.cuts};
  if(turn.streamText)return {text:turn.streamText,cuts:turn.cuts};
  if(turn.deltaChars!=null&&body.length===turn.deltaChars)return {text:body,cuts:turn.cuts};
  return {text:body,cuts:undefined as {id:number;at:number}[]|undefined};
}
// Split a reply at the delta offset where each tool actually started.
// Later events for the same tool keep that first row. Unknown rows stay at the end.
export function placedCuts(cuts:{id:number;at:number}[]|undefined,activity:{id:number;turn:number;kind:string;data?:{key?:string;label?:string}}[],ops:{id:number;turn:number;data:{key?:string}}[]){
  const at=new Map((cuts||[]).map(cut=>[cut.id,cut.at]));
  const placed:{id:number;at:number}[]=[];
  for(const op of ops){
    let offset=at.get(op.id);
    if(op.data.key){
      for(const item of activity){
        if(item.kind==="interaction"||item.turn!==op.turn||item.data?.key!==op.data.key)continue;
        const candidate=at.get(item.id);
        if(candidate!=null&&(offset==null||candidate<offset))offset=candidate;
      }
    }
    if(offset!=null)placed.push({id:op.id,at:offset});
  }
  return placed;
}
export function replyPieces(text:string,cuts:{id:number;at:number}[]|undefined,ids:number[]):ReplyPiece[]{
  const wanted=new Set(ids),seen=new Set<number>();
  const pieces:ReplyPiece[]=[];
  let cursor=0,n=0;
  const points=(cuts||[]).filter(cut=>wanted.has(cut.id)).sort((a,b)=>a.at-b.at||a.id-b.id);
  for(const point of points){
    if(seen.has(point.id))continue;
    seen.add(point.id);
    const at=Math.max(cursor,Math.min(text.length,point.at));
    const slice=text.slice(cursor,at);
    if(slice.trim())pieces.push({key:"t"+(n++),text:slice});
    pieces.push({key:"o"+point.id,id:point.id});
    cursor=at;
  }
  const rest=text.slice(cursor);
  if(rest.trim())pieces.push({key:"t"+(n++),text:rest});
  for(const id of ids)if(!seen.has(id))pieces.push({key:"o"+id,id});
  return pieces;
}

export type ReplyBlock={key:string;text?:string;ids?:number[]};
export function replyBlocks(pieces:ReplyPiece[]):ReplyBlock[]{
  const blocks:ReplyBlock[]=[];
  let ids:number[]=[];
  const flush=()=>{if(!ids.length)return;blocks.push({key:"b"+ids[0],ids:[...ids]});ids=[];};
  for(const piece of pieces){
    if(piece.id)ids.push(piece.id);
    else {flush();blocks.push({key:piece.key,text:piece.text});}
  }
  flush();
  return blocks;
}
export function burstHeadline(ops: Operation[], running = false): string {
  return formatBurstHeadline(ops, running, locale() === "en-US");
}
export function burstIcon(items:{label:string;via?:string;kind?:string}[]){
  const names=new Set(items.map(item=>item.kind==="diff"?"修改文件":operationName(item.label,item.via)));
  if(names.has("读取文件")||names.has("查找文件"))return "files" as const;
  if(names.has("运行命令")||names.has("Git 操作"))return "terminal" as const;
  if(names.has("修改文件"))return "file_diff" as const;
  return "files" as const;
}

export const resultLabel={
  get active(){return tr("执行中","Running")},
  get unknown(){return tr("未收到结果","Unknown")},
  get success(){return tr("已完成","Done")},
  get retried(){return tr("后续重试成功","Retried OK")},
  get failed(){return tr("未成功","Failed")},
};
export function feedbackTitle(f:Feedback|undefined){
  const fallback=tr("执行详情","Details");
  if(!f)return fallback;
  const trouble=[
    f.failed?tr(`${f.failed} 项操作未成功`,`${f.failed} failed`):"",
    f.unknown?tr(`${f.unknown} 项未收到结果`,`${f.unknown} unknown`):""
  ].filter(Boolean);
  if(trouble.length)return trouble.join(" · ");
  if(f.active.length)return fallback;
  return tr(`已完成 ${f.success} 项操作`,`${f.success} action(s) done`);
}
export function failureTitle(error?:string){
  if(!error?.trim())return tr("查看错误详情","View error details");
  const first=error.trim().split(/\r?\n/,1)[0];
  if(shell.test(first)||first.length>96)return tr("执行者返回了错误，请展开查看原因","Agent returned an error — expand for details");
  return first;
}
