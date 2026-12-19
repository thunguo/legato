import { actionLayout, radii, codeMetrics } from "./design";
import { Button as ActionButton, Progress, Card } from "nsh-longbridge";
import {CapacityRing} from "./surfaces";
import { Text, View, computed } from "nsh";
import {type Client,nameOf,letter} from "./client";
import {modelFor} from "./workbench";
import { text, muted, theme as t, row, center } from "./common";

export type Estimate={inputTokens?:number;target:string;records:number;used?:number|null;counts:number[];images:number;resume:boolean;compressed:boolean;earlier:number[]};
export const tokens=(value:string)=>Math.ceil((value.length+3*(value.match(/[^\x00-\x7F]/g)?.length||0))/4);
const number=(n:number)=>String(n).replace(/\B(?=(\d{3})+(?!\d))/g,",");
const compactTokens=(n:number)=>n>=1000?(n/1000).toFixed(n>=10000?0:1)+"k":String(n);
function readings(c:Client){
  return computed(()=>{
    const list=c.budgetTargets(),draft=tokens(c.draft()),local=c.materials().reduce((n,f)=>n+tokens(f.text),0);
    return list.map((p,i)=>{
      const preview=c.estimates()[i],e=preview?.target===p.harness?preview:null;
      const last=c.current()?.capacities?.find(a=>a.harness===p.harness&&a.model===p.model)?.usage;
      const model=modelFor(p,c.catalog());
      const limit=c.capacity(p)||0;
      const previous=c.current()?.turns.findLast(t=>t.state==="done"&&!t.round);
      const different=previous&&(previous.harness!==p.harness||(previous.options.model||"")!==p.model);
      const old=different&&previous?c.current()?.capacities?.find(a=>a.harness===previous.harness&&a.model===(previous.options.model||""))?.usage.window:0;
      const delta=old&&limit?limit-old:0;
      const change=different&&old?"上一轮 "+nameOf(previous!.harness)+" · "+number(old)+(delta?"　"+(delta>0?"增加 ":"减少 ")+number(Math.abs(delta)):""):"";
      const counts=e?.counts||[0,0,0,0];
      const used=e?.used||0;
      // Runtime resolves live references and includes the attachment headers once.
      const files=e?.inputTokens==null?local:Math.max(0,e.inputTokens-draft);
      const total=used+counts.reduce((s,n)=>s+n,0)+draft+files;
      const percent=limit?Math.round(total/limit*100):0;
      const title=(list.length>1?letter(i)+" · ":"")+nameOf(p.harness);
      const images=(e?.images||0)+c.images().length;
      const label=title+" · 约 "+number(total)+(limit?" / "+number(limit)+" tokens · "+percent+"%":" tokens · 容量未知");
      return {title,label,change,limit,total,percent,counts,used,files,images,e,model:model?.title||p.model||last?.model||"默认模型"};
    });
  });
}
export function ContextButton(p:{c:Client}){
 const {c}=p,rows=readings(c);
 const high=computed(()=>rows().reduce((a,b)=>b.limit&&(!a.limit||b.total/b.limit>a.total/a.limit)?b:a,rows()[0]));
 const label=()=>"本轮上下文　⌘⇧I\n"+rows().map(r=>r.label).join("\n");
 const pct=()=>high()?.limit?high()!.percent:0;
 const over=()=>!!high()?.limit&&high()!.total>high()!.limit;
 const warn=()=>!!high()?.limit&&pct()>=85;
 const showText=()=>c.chatWidth()>=480;
 const badge=()=>high()?.limit?pct()+"%":high()?.total?compactTokens(high()!.total)+" tok":"上下文";
 const fg=()=>over()?t().danger:warn()?t().warning:c.inspectVisible()?t().primary:t().muted;
 const bg=()=>over()?t().danger+"16":warn()?t().warning+"16":c.inspectVisible()?t().faint:"transparent";
 return <ActionButton variant="ghost" size="sm" testID="context" tooltip={label()} accessibilityLabel={label()} onPress={c.inspector}
      style={[actionLayout.row, {...center,...row,gap:5,height:28,paddingHorizontal:showText()?7:6,borderRadius:radii.button,backgroundColor:bg()}]}>
   <CapacityRing total={high()?.total||0} limit={high()?.limit||0} unknown={rows().some(r=>!r.limit)||!!c.excluded().length} highlight={c.inspectVisible()}/>
   <If when={showText()}>
     <Text style={{...text(11.5,over()||warn()||c.inspectVisible()?560:480,fg())}}>{badge()}</Text>
   </If>
 </ActionButton>;
}
export function Budget(p:{c:Client}){
 const {c}=p,rows=readings(c);
 return <View style={{gap:10}}>
   <Each of={rows()}>{r=>{
     const over=()=>!!r().limit&&r().total>r().limit;
     const warn=()=>!!r().limit&&r().percent>=85;
     const tone=()=>over()?t().danger:warn()?t().warning:t().primary;
     return <Card style={{gap:10,padding:13,borderRadius:radii.sheet}}>
       <View style={{...row,gap:8}}>
         <View style={{flex:1,gap:2}}>
           <Text style={text(13,600)}>{r().title}</Text>
           <Text style={{...muted(11.5),numberOfLines:1}}>{r().model}</Text>
         </View>
         <View style={{paddingHorizontal:8,paddingVertical:3,borderRadius:radii.round,backgroundColor:over()?t().danger+"18":warn()?t().warning+"18":t().faint}}>
           <Text style={{...text(12,600,tone()),fontFamily:codeMetrics.fontFamily}}>{r().limit?r().percent+"%":compactTokens(r().total)+" tok"}</Text>
         </View>
       </View>
       <View style={{gap:5}}>
         <Text style={text(12,480,warn()?t().warning:t().copy)}>约 {number(r().total)}{r().limit?" / "+number(r().limit)+" tokens":" tokens · 模型未报告容量"}</Text>
         <If when={r().limit}><Progress value={Math.min(100,r().percent)} accessibilityLabel={r().title+" 上下文占用"}
           indicatorStyle={{backgroundColor:tone()}}/></If>
         <If when={r().change}><Text style={muted(11.5)}>{r().change}</Text></If>
       </View>
       <View style={{height:1,backgroundColor:t().line}}/>
       <View style={{gap:5}}>
         <If when={r().used}><View style={row}><Text style={{...muted(12),flex:1}}>既有线程 · 上次用量</Text><Text style={{...text(11.5,500),fontFamily:codeMetrics.fontFamily}}>{number(r().used)}</Text></View></If>
         <If when={r().e?.resume&&r().e?.used==null}><Text style={muted(11)}>线程未报告用量，按本地历史原文估算</Text></If>
         <Each of={["历史消息","记忆和规则","工具结果","文本附件","新消息"]}>{(item,i)=>{
           const val=()=>i()===4?tokens(c.draft()):r().counts[i()]+(i()===3?r().files:0);
           return <View style={row}>
             <Text style={{...muted(12),flex:1}}>{item()}</Text>
             <Text style={{...text(11.5,val()?520:400,val()?t().ink:t().muted),fontFamily:codeMetrics.fontFamily}}>{number(val())}</Text>
           </View>;
         }}</Each>
       </View>
       <If when={r().images}><Text style={muted(11)}>另有 {r().images} 张图片，未计入估算</Text></If>
       <If when={r().e?.compressed}>
         <View style={{paddingHorizontal:9,paddingVertical:6,borderRadius:radii.field,backgroundColor:t().warning+"14",borderWidth:1,borderColor:t().warning+"33"}}>
           <Text style={text(11.5,500,t().warning)}>早期材料将摘录 · {(r().e?.earlier||[]).slice(0,8).map(n=>"#"+n).join("、")}{(r().e?.earlier.length||0)>8?" 等":""}　可在下方固定原文</Text>
         </View>
       </If>
       <If when={warn()}>
         <View style={{paddingHorizontal:9,paddingVertical:6,borderRadius:radii.field,backgroundColor:(over()?t().danger:t().warning)+"14",borderWidth:1,borderColor:(over()?t().danger:t().warning)+"33"}}>
           <Text style={text(11.5,500,over()?t().danger:t().warning)}>{over()?"预计超出 "+number(r().total-r().limit)+" tokens，请核对固定材料和压缩范围":"接近容量，建议精简本轮材料。"}</Text>
         </View>
       </If>
     </Card>;
   }}</Each>
   <Text style={{...muted(11),lineHeight:17}}>用量按当前执行者估算，历史仅统计新增原文或摘录。原生线程按最近一次回执计入，实际用量以执行者为准。切换模型后重新估算。</Text>
   <If when={c.budgetError()}><Text style={text(12,500,t().warning)}>{c.budgetError()}</Text></If>
 </View>;
}
