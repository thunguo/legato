import { radii, actionLayout } from "./design";
import { Button as ActionButton } from "nsh-longbridge";

import { linkedSignal, View, Text, signal, computed, effect, keymap } from "nsh";
import {type Client,request,nameOf} from "./client";
import {matchScore,seatAlias,seatChoices,triggerWord} from "./workbench";
import type {ComposerWord} from "./composerText";
import {References} from "./references";
import { muted, text, theme as t, row, singleLine } from "./common";

type Suggestion={name:string;help:string;run:()=>void;score:number};
type Field={focus():void;blur():void;setSelection(start:number,end:number):void};
export function suggestions(c:Client,input:()=>Field|undefined,focused:()=>boolean,live?:()=>ComposerWord|null){
  const composing=signal(false),cursor=linkedSignal(()=>{c.sid();return -1});
  const dismissed=linkedSignal(()=>{c.sid();return ""}),word=computed(():ComposerWord|null=>{
    if(live)return live();
    const found=triggerWord(c.draft(),cursor()<0?c.draft().length:cursor());
    return found;
  });
  const signature=()=>c.sid()+"|"+c.draft()+"|"+cursor();
  const open=()=>!!word()&&!composing()&&dismissed()!==signature();
  const visible=computed(()=>open()&&word()?.tag==="#"?c.cwd():null);
  const current=linkedSignal(()=>{word();return 0});
  const files=linkedSignal<string[]>(()=>{visible();c.sid();return []});
  let browsing=-1,original="";
  function change(value:string){
    browsing=-1;dismissed.set("");cursor.set(value.length);c.draft.set(value);c.queue.set(false);
  }
  function place(at:number){
    cursor.set(at);
    requestAnimationFrame(()=>{input()?.focus();input()?.setSelection(at,at)});
  }
  function replace(value=""){
    const w=word();if(!w)return;
    if(w.apply){w.apply(value);return;}
    const draft=c.draft();
    change(draft.slice(0,w.start)+value+draft.slice(w.end));
    place(w.start+value.length);
  }
  effect(()=>{
    const root=visible(),session=c.sid();
    if(!root)return;
    const args={root,cwd:root,_space:c.desk().id,session};
    let active=true;
    void request<string[]>("git",{...args,action:"files"}).catch(async()=>{
      const all=await request<{path:string;folder:boolean}[]>("files",{...args,path:"."});
      return all.filter(i=>!i.folder).map(i=>i.path);
    }).then(list=>{if(active)files.set(list)}).catch(()=>{});
    return ()=>{active=false};
  });
  const options=computed(()=>{
    const w=word(),rows:Suggestion[]=[];
    if(!w||!open())return rows;
    const {tag,query}=w;
    function add(name:string,help:string,run:()=>void,key=name){
      const score=matchScore(key,query);
      if(Number.isFinite(score))rows.push({name,help,run,score});
    }
    if(tag==="$"){
      const selected=c.multi()?c.team().map(v=>v.harness):[c.target()];
      const usable=selected.filter(id=>id&&id!=="auto");
      for(const skill of c.mentions()){
        const holders=skill.holders.filter(id=>usable.includes(id));
        if(!holders.length)continue;
        const who=holders.map(nameOf).join("、");
        add("$"+skill.name,who+(skill.enabled?" · 每次附带":" · 这一轮"),()=>replace("$"+skill.name+" "),skill.name);
      }
      if(!c.mentions().length)add("管理技能","Skills 与 MCP",()=>{replace();c.openSettings("Skills 与 MCP")},"");
    }else if(tag==="/"){
      if(!c.multi()&&!c.policy()&&!c.staging())add("/plan",c.choice().plan?"退出计划模式":"Codex 计划模式",()=>{
        replace();c.togglePlan();
      });
      if(c.cwd()){
        add("/files","项目文件",()=>{replace();c.show("files")});
        add("/review","查看变更",()=>{replace();c.show("diff")});
      }
      add("/inbox","收件箱",()=>{replace();c.go("inbox")});
      add("/context","本轮上下文",()=>{replace();c.inspector()});
      add("/workflow","工作流画布",()=>{replace();c.show("flow")});
    }else if(tag==="#"){
      if(query){
        for(const m of (c.current()?.messages||[]).slice().reverse()){
          if(!["user","assistant"].includes(m.role)||c.owner(m.turn)!==c.goalId()||c.excluded().includes("t:"+m.turn))continue;
          const title=(m.role==="user"?"提问":"回答")+" #"+m.turn;
          const preview=singleLine(m.body);
          add(title+" · "+preview.slice(0,36),"引用原文",()=>{
            c.selection("reply-"+m.seq,title+" · 消息 "+m.seq,m.body,m.turn);
            if(c.materials().some(a=>a.selection==="reply-"+m.seq))replace();
          },title+" "+preview.slice(0,200));
        }
      }
      if(!c.cwd())return rows.sort((a,b)=>a.score-b.score).slice(0,24);
      const paths=files();
      const use=(path:string)=>{
        const before=c.draft();
        c.pin({kind:"file",session:c.sid(),root:c.cwd()!,path},()=>{if(c.draft()===before)replace()});
      };
      for(const path of paths)add("#"+path,"项目文件",()=>use(path),path);
      if(!rows.length&&query)add("#"+query,"按路径",()=>use(query),query);
      if(!paths.length&&!query)add("选择项目文件","浏览",()=>{replace();c.show("files")});
    }else if(tag==="@"){
      const names=c.agents().map(id=>({id,label:nameOf(id)}));
      const models=Object.fromEntries(c.agents().map(id=>[id,(c.catalog()[id]||[]).map(model=>({id:model.id,title:model.title}))]));
      for(const seat of seatChoices(names,c.target(),c.team(),c.draft(),models,query)){
        add(seat.label,seat.help,()=>{
          replace(seat.token);
          if(seat.model)c.tuneSeat(seat.harness,seat.n,{model:seat.model,once:false});
        },seat.key);
      }
      for(const profile of c.profiles()){
        const alias=seatAlias(profile.target,nameOf(profile.target));
        add(nameOf(profile.target)+" · "+profile.name,"执行者配置",()=>{
          replace("@"+alias+" ");
          c.tuneSeat(profile.target,1,{model:profile.model,effort:profile.effort,once:false});
          if(c.target()===profile.target)c.useProfile(profile);
        },profile.name+" "+alias);
      }
    }
    return rows.sort((a,b)=>a.score-b.score).slice(0,24);
  });
  function recall(delta:number){
    const rows=c.current()?.turns||[];
    if(!rows.length||browsing<0&&delta<0)return;
    if(browsing<0)original=c.draft();
    browsing=Math.max(-1,Math.min(rows.length-1,browsing+delta));
    const turn=rows[rows.length-1-browsing];
    const value=browsing<0?original:(turn.options.submitted||turn.prompt).split("\n\n[Legato 附件 · ")[0];
    c.draft.set(value);c.queue.set(false);place(value.length);
  }
  effect(()=>{c.sid();browsing=-1});
  function move(delta:number){
    const n=options().length;
    if(!open()||!n)return false;
    current.update(i=>(i+n+delta)%n);
    return true;
  }
  function dismiss(){
    if(!open())return false;
    dismissed.set(signature());
    return true;
  }
  effect(()=>{
    if(!focused()||composing()||c.launcher()||c.queue()||c.pending()||c.modelOpen())return;
    const n=options().length;
    if(!live&&n)return keymap.bind({
      up:()=>current.update(i=>(i+n-1)%n),down:()=>current.update(i=>(i+1)%n),
      escape:()=>dismissed.set(signature())
    },{when:"always",forFocus:true});
    if(!n)return keymap.bind({"ctrl+p":()=>recall(1),"ctrl+n":()=>recall(-1)},{when:"always",forFocus:true});
  });
  function submit(value:string){
    if(composing())return;
    if(value!==c.draft())change(value);
    const option=options()[current()];
    if(option){option.run();return}
    browsing=-1;c.send();
  }
  const from=()=>Math.max(0,Math.min(current()-2,options().length-4));
  function Choices(){
    return <If when={open()&&(options().length||word()?.tag==="#"||word()?.tag==="@")}>
      <View style={{gap:2,padding:5,borderRadius:radii.sheet,backgroundColor:t().raised,borderWidth:1,borderColor:t().line,boxShadow:t().shadow}}>
        <Each of={options().slice(from(),from()+4)}>{(v,i)=>
          <ActionButton variant="ghost" size="sm" testID={"suggest-"+(from()+i())} onPress={()=>v().run()} selected={from()+i()===current()}
      style={[actionLayout.row, {...row,paddingHorizontal:10,height:32,gap:8,overflow:"hidden",backgroundColor:current()===from()+i()?t().faint:"transparent"}]}>
            <Text style={{...text(13,500),flex:1,minWidth:0,numberOfLines:1}}>{singleLine(v().name)}</Text>
            <Text style={muted(12)}>{v().help}{current()===from()+i()?"   ↵":""}</Text>
          </ActionButton>
        }</Each>
        <If when={word()?.tag==="#"}><References c={c} query={word()?.query} clear={()=>replace()}/></If>
      </View>
    </If>
  }
  return {Choices,submit,change,composing,cursor,move,dismiss};
}
