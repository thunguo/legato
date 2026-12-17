import type {Activity,InteractionActivity,Turn} from "./client";

export type Operation=Activity&{result:"active"|"unknown"|"failed"|"success"|"retried"};
type Run=Pick<Turn,"turn"|"state">;
export type Feedback={items:Operation[];failed:number;unknown:number;success:number;active:Operation[]};
const shell=/^(?:运行\s+)?(?:(?:[a-z]:)?[^\s"']*[\\/])?(?:zsh|bash|sh|fish|pwsh|powershell|cmd)(?:\.exe)?(?:\s|$)/i;
export function operationName(label:string,via?:string){
  if(via==="Codex 原生"||shell.test(label)||/^运行\s/.test(label))return "运行命令";
  if(/^(?:原生\s*)?(?:Read\b|读取|只读参考)/i.test(label))return "读取文件";
  if(/^(?:原生\s*)?(?:搜索|列出|Grep\b|Glob\b)/i.test(label))return "查找文件";
  if(/^(?:原生\s*)?(?:Edit\b|Write\b|写入|修改|新建目录|移动|补丁)/i.test(label))return "修改文件";
  if(/^Git · /.test(label))return "Git 操作";
  if(/^MCP · /.test(label))return "调用 MCP 工具";
  return "工具调用";
}
export function progressLabel(label:string,via?:string){
  const name=operationName(label,via);
  return name==="工具调用"?"正在使用工具":name==="Git 操作"?"正在执行 Git 操作":"正在"+name;
}
// Detail rows identify the executable only. Never include paths, arguments or script bodies.
function executable(label:string){
  const command=label.replace(/^运行\s+/,"").replace(/^(?:[^\s"']*[\\/])?(?:bash|zsh|sh|fish)\s+-[ilf]*c\s+["']?/i,"");
  return /^(?:[^\s"']*[\\/])?([a-z][a-z0-9_.+-]{0,31})(?=$|[\s"';|&])/i.exec(command)?.[1];
}
export function shortTitle(label:string,via?:string){
  const name=operationName(label,via);
  if(name==="运行命令"){
    const program=executable(label);
    return program?"运行 "+program:name;
  }
  if(!label||label.length>72||/[\r\n]/.test(label))return name;
  return label;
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

export const resultLabel={active:"执行中",unknown:"未收到结果",success:"已完成",retried:"后续重试成功",failed:"未成功"};
export function feedbackTitle(f:Feedback|undefined){
  if(!f)return "执行详情";
  const trouble=[f.failed?f.failed+" 项操作未成功":"",f.unknown?f.unknown+" 项未收到结果":""].filter(Boolean);
  if(trouble.length)return trouble.join(" · ");
  if(f.active.length)return "执行详情";
  return "已完成 "+f.success+" 项操作";
}
export function failureTitle(error?:string){
  if(!error?.trim())return "查看错误详情";
  const first=error.trim().split(/\r?\n/,1)[0];
  if(shell.test(first)||first.length>96)return "执行者返回了错误，请展开查看原因";
  return first;
}
