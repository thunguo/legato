import { radii, codeMetrics, diffStyles } from "./design";
import { Card } from "nsh-longbridge";
import { View, Text, Scroll, signal, untracked } from "nsh";
import { DiffView } from "nsh/base";
import {type Client,type Group,request} from "./client";
import { Button, row, text, muted, theme as t } from "./common";
import {Note,Option} from "./deliveryControls";

type Block={id:string;source:string;path:string;body:string;member:number;turn:number};
type Preview={files:{path:string;old:string|null;new:string;patch:string}[];blocks:Block[]};
export function Mixed(p:{c:Client;g:Group;close:()=>void}){
 const {c}=p,blocks=signal<Block[]>([]),picks=signal<string[]>([]),view=signal<Preview|null>(null);
 const busy=signal(false),problem=signal("");
 async function load(ids:string[]){
  if(busy())return;
  busy.set(true);view.set(null);picks.set(ids);problem.set("");
  try{
   const v=await request<Preview>("round",{anchor:p.g.anchor,action:"mixPreview",mix:ids,_space:c.desk().id});
   view.set(v);blocks.set(v.blocks)
  }catch(e){problem.set((e as Error).message)}finally{busy.set(false)}
 }
 untracked(()=>void load([]));
 function toggle(b:Block,all=false){
  const ids=all?blocks().filter(x=>x.member===b.member&&x.path===b.path).map(x=>x.id):[b.id];
  const rest=picks().filter(id=>!ids.includes(id));
  void load(ids.every(id=>picks().includes(id))?rest:[...rest,...ids])
 }
 function merge(){
  const first=blocks().find(b=>picks().includes(b.id)),v=view();
  if(!first||!v?.files.length||busy())return;
  c.decide(p.g,{action:"adopt",member:first.member,turn:first.turn,mix:picks(),preview:v.files,merge:true},p.close);
 }
 return <Card style={{padding:16,gap:8}}>
  <View style={{...row,gap:6}}>
   <Text style={{...text(14,550),flex:1}}>组合变更 · 已选 {picks().length} 块</Text>
   <Button label="清空" disabled={busy()} action={()=>void load([])}/>
   <Button label="关闭" action={p.close}/>
  </View>
  <Scroll style={{maxHeight:245}} contentStyle={{gap:5}}>
   <Each of={blocks()} key={b=>b.id}>{b=>
    <View style={{backgroundColor:t().fill,borderRadius:radii.field,padding:6,gap:4}}>
     <Option label={b().source} active={picks().includes(b().id)} action={()=>toggle(b())}/>
     <Note mono body={b().body}/>
     <View style={{...row,justifyContent:"flex-end"}}><Button label="切换此候选的整份文件" action={()=>toggle(b(),true)}/></View>
    </View>
   }</Each>
  </Scroll>
  <If when={problem()}><Text style={text(12,500,t().warning)}>{problem()}</Text></If>
  <If when={view()?.files.length}>
   <Text style={muted(12)}>合入预览 · 相对当前目录，组合结果需重新测试</Text>
   <Each of={view()?.files||[]}>{f=>
    <View style={{gap:4}}>
     <Text style={text(12,550)}>{f().path}</Text>
     <DiffView {...codeMetrics} styles={diffStyles()} patch={f().patch} layout="unified" softWrap lineNumbers style={{height:166}}/>
    </View>
   }</Each>
   <Button label="确认合入所选变更" primary disabled={busy()||c.pending()} action={merge}/>
  </If>
 </Card>
}
