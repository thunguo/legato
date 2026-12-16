import type { Capabilities, Credit, QuotaWindow } from "./client";

export function windowName(m:number){
  return m===0?"月":m%1440===0?m/1440+"d":m%60===0?m/60+"h":m+"m";
}
export function money(b:Credit){
  const symbol=b.currency==="CNY"?"¥":"$";
  return b.amount>0&&b.amount<.01?"<"+symbol+"0.01":symbol+b.amount.toFixed(2);
}
function resetTime(q:QuotaWindow){
  const value=q.reset;
  if(value==null)return Infinity;
  if(typeof value==="number"||/^\d+$/.test(value))return Number(value)*1000;
  return Date.parse(value.replace(/(\.\d{3})\d+/,"$1"));
}
function explain(q:QuotaWindow){
  const reset=resetTime(q), d=new Date(reset);
  const when=Number.isFinite(reset)?"，"+(d.getMonth()+1)+" 月 "+d.getDate()+" 日 "+
    String(d.getHours()).padStart(2,"0")+":"+String(d.getMinutes()).padStart(2,"0")+" 重置":"";
  return [q.group,windowName(q.minutes),"剩余 "+q.remaining+"%"+when].filter(Boolean).join(" ");
}

// Keep plan windows separate from balances and from each other. A stale window
// disappears at its own reset, even if the rest of the snapshot is still fresh.
export function quotaView(cap:Capabilities|undefined,now:number){
  const fetched=(cap?.quotaAt||0)*1000;
  const expires=fetched+(cap?.quota?.length||cap?.balances?.length?180000:60000);
  const fresh=cap?.state==="ready"&&fetched>0&&fetched<=now&&now<expires;
  const windows=fresh?(cap.quota||[]).filter(q=>resetTime(q)>now):[];
  const balances=fresh?cap.balances||[]:[];
  const groups=new Map<string,QuotaWindow[]>();
  for(const q of windows){
    const name=q.group||"";
    if(!groups.has(name))groups.set(name,[]);
    groups.get(name)!.push(q);
  }
  // Prefer the plan-wide limits. For model-only plans name the tightest bucket.
  const summary=groups.get("")?.slice(0,2)??[...windows].sort((a,b)=>a.remaining-b.remaining).slice(0,1);
  const source=windows.length||balances.length?cap?.quotaSource||"":"";
  const unavailable=!!balances.length&&cap?.balanceAvailable===false;
  const hint=[source&&source+" API Key",...windows.map(explain),...balances.map(money),unavailable?"余额不可用":""].filter(Boolean).join("\n");
  return {
    groups:Array.from(groups,([name,items])=>({name,items})),summary,balances,source,unavailable,hint,
    refresh:!fresh||windows.length!==(cap?.quota?.length||0),
    next:fresh?Math.min(expires,...windows.map(resetTime)):0,
  };
}
