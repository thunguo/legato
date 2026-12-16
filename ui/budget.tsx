import {Canvas,Text,View,computed} from "nsh";
import {type Client,nameOf,letter} from "./client";
import {modelFor} from "./workbench";
import {text,muted,theme as t,row,center} from "./common";

export type Estimate={target:string;records:number;used?:number|null;counts:number[];images:number;resume:boolean;compressed:boolean;earlier:number[]};
export const tokens=(value:string)=>Math.ceil((value.length+3*(value.match(/[^\x00-\x7F]/g)?.length||0))/4);
const number=(n:number)=>String(n).replace(/\B(?=(\d{3})+(?!\d))/g,",");
function readings(c:Client){
  return computed(()=>{
    const list=c.budgetTargets(),files=c.materials().reduce((n,f)=>n+tokens(f.text),0);
    return list.map((p,i)=>{
      const preview=c.estimates()[i],e=preview?.target===p.harness?preview:null;
      const last=c.current()?.capacities?.find(a=>a.harness===p.harness&&a.model===p.model)?.usage;
      const model=modelFor(p,c.catalog());
      const limit=model?.window||last?.window||0;
      const previous=c.current()?.turns.findLast(t=>t.state==="done"&&!t.round);
      const different=previous&&(previous.harness!==p.harness||(previous.options.model||"")!==p.model);
      const old=different&&previous?c.current()?.capacities?.find(a=>a.harness===previous.harness&&a.model===(previous.options.model||""))?.usage.window:0;
      const delta=old&&limit?limit-old:0;
      const change=different&&old?"上一轮 "+nameOf(previous!.harness)+" · "+number(old)+(delta?"　"+(delta>0?"增加 ":"减少 ")+number(Math.abs(delta)):""):"";
      const counts=e?.counts||[0,0,0,0];
      const used=e?.used||0;
      const total=used+counts.reduce((s,n)=>s+n,0)+tokens(c.draft())+files;
      const percent=limit?Math.round(total/limit*100):0;
      const title=(list.length>1?letter(i)+" · ":"")+nameOf(p.harness);
      const images=(e?.images||0)+c.images().length;
      const label=title+" · 约 "+number(total)+(limit?" / "+number(limit)+" tokens · "+percent+"%":" tokens · 容量未知");
      return {title,label,change,limit,total,percent,counts,used,files,images,e,model:p.model||last?.model||model?.title||"默认模型"};
    });
  });
}
export function ContextButton(p:{c:Client}){
 const {c}=p,rows=readings(c);
 const high=computed(()=>rows().reduce((a,b)=>b.percent>a.percent?b:a,rows()[0]));
 const label=()=>"本轮上下文　⌘⇧I\n"+rows().map(r=>r.label).join("\n");
 return <View testID="context" role="button" tooltip={label()} accessibilityLabel={label()} onPress={c.inspector}
  style={{...center,width:29,height:30,borderRadius:9}} hoverStyle={{backgroundColor:t().hover}}>
   <Canvas style={{width:18,height:18}} draw={g=>{
     const r=high(),angle=Math.PI*2,start=-Math.PI/2;
     g.lineWidth=2.1;g.lineCap="round";g.beginPath();g.strokeStyle=t().border;g.arc(9,9,6.5,0,angle);g.stroke();
     const color=r?.percent>=85?t().orange:r?.percent>=65||c.inspectVisible()||c.excluded().length?t().blue:t().muted;
     g.strokeStyle=color;
     if(r?.limit&&r.total){g.beginPath();g.arc(9,9,6.5,start,start+angle*Math.min(1,r.total/r.limit));g.stroke()}
     if(!r?.limit||c.excluded().length){g.fillStyle=color;g.beginPath();g.arc(9,9,1.6,0,angle);g.fill()}
   }}/>
 </View>
}
export function Budget(p:{c:Client}){
 const {c}=p,rows=readings(c);
 return <View style={{gap:9}}>
   <Each of={rows()}>{r=>
     <View style={{gap:7,padding:12,borderRadius:12,backgroundColor:t().fill}}>
       <Text style={text(13,600)}>{r().title} · {r().model}</Text>
       <Text style={text(12,500,r().percent>=85?t().orange:t().copy)}>约 {number(r().total)}{r().limit?" / "+number(r().limit)+" tokens · "+r().percent+"%":" tokens · 模型未报告容量"}</Text>
       <If when={r().change}><Text style={muted(12)}>{r().change}</Text></If>
       <If when={r().limit}><View style={{backgroundColor:t().border,height:4,borderRadius:2}}>
         <View style={{height:4,borderRadius:2,width:(Math.min(100,r().percent)+"%") as `${number}%`,backgroundColor:r().percent>=85?t().orange:t().blue}}/>
       </View></If>
       <If when={r().used}><Text style={muted(12)}>既有线程 · 上次用量 {number(r().used)}</Text></If>
       <If when={r().e?.resume&&r().e?.used==null}><Text style={muted(11)}>线程未报告用量，按本地历史原文估算</Text></If>
       <Each of={["历史消息","记忆和规则","工具结果","文本附件","新消息"]}>{(item,i)=>
         <View style={row}><Text style={{...muted(12),flex:1}}>{item()}</Text><Text style={text(12,500)}>{number(i()===4?tokens(c.draft()):r().counts[i()]+(i()===3?r().files:0))}</Text></View>
       }</Each>
       <If when={r().images}><Text style={muted(11)}>另有 {r().images} 张图片，未计入估算</Text></If>
       <If when={r().e?.compressed}><Text style={text(12,500,t().orange)}>早期材料将摘录 · {(r().e?.earlier||[]).slice(0,8).map(n=>"#"+n).join("、")}{(r().e?.earlier.length||0)>8?" 等":""}　可在下方固定原文</Text></If>
       <If when={r().percent>=85}><Text style={text(12,500,t().orange)}>接近或超过容量，建议精简本轮材料。</Text></If>
     </View>
   }</Each>
   <Text style={{...muted(11),lineHeight:17}}>用量按当前执行者估算，历史仅统计新增原文或摘录。原生线程按最近一次回执计入，实际用量以执行者为准。切换模型后重新估算。</Text>
   <If when={c.budgetError()}><Text style={text(12,500,t().orange)}>{c.budgetError()}</Text></If>
 </View>;
}
