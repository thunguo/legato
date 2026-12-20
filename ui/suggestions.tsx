import { radii, actionLayout, dark } from "./design";
import { Button as ActionButton } from "nsh-longbridge";

import { linkedSignal, View, Text, signal, computed, effect, keymap } from "nsh";
import {AgentMark} from "./agentMark";
import {type Client,request,nameOf} from "./client";
import {tr} from "./i18n/index.ts";
import {v2CachedMcpServers,v2CachedSkills,v2McpList,v2SkillList} from "./v2Bridge";
import type {McpServerView,SkillView} from "./generated/protocol.ts";
import {matchScore,modelLine,seatChoices,triggerWord} from "./workbench";
import {slashMeta, type ComposerWord} from "./composerText";
import {inferMemoryKind, parseQuickMemoryInput} from "./memoryCapture";
import {References} from "./references";
import { Icon, muted, text, theme as t, row, singleLine } from "./common";

type Suggestion={
  name:string;help:string;run:()=>void;score:number;
  group?:string;harness?:string;icon?:string;iconColor?:string;
  badge?:{label:string;color:string};
};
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
  const liveMcps=signal<McpServerView[]>(v2CachedMcpServers());
  const liveSkills=signal<SkillView[]>(v2CachedSkills());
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
  effect(()=>{
    const tag=open()?word()?.tag:null;
    if(tag!=="@"&&tag!=="$")return;
    let active=true;
    if(tag==="@"){
      const cached=v2CachedMcpServers();
      if(cached.length)liveMcps.set(cached);
      void v2McpList({}).then(res=>{if(active)liveMcps.set(res.servers)}).catch(()=>{});
    }else if(tag==="$"){
      const cached=v2CachedSkills();
      if(cached.length)liveSkills.set(cached);
      void v2SkillList({workspace_root:c.cwd()||undefined}).then(res=>{if(active)liveSkills.set(res.skills)}).catch(()=>{});
    }
    return ()=>{active=false};
  });
  const options=computed(()=>{
    const w=word(),rows:Suggestion[]=[];
    if(!w||!open())return rows;
    const {tag,query}=w;
    const palette=t();
    function add(name:string,help:string,run:()=>void,key=name,extra?:Omit<Suggestion,"name"|"help"|"run"|"score">){
      const score=matchScore(key,query);
      if(Number.isFinite(score))rows.push({name,help,run,score,...extra});
    }
    if(tag==="$"){
      const selected=c.multi()?c.team().map(v=>v.harness):[c.target()];
      const usable=selected.filter(id=>id&&id!=="auto");
      const seen=new Set<string>();
      for(const sk of liveSkills()){
        if(!sk.enabled)continue;
        seen.add(sk.slug);
        const desc=sk.description?.trim()||tr("已启用 · 运行时按需渐进披露","Enabled · progressive disclosure");
        add(sk.name,desc,()=>replace("$"+sk.slug+" "),`${sk.slug} ${sk.name} ${sk.description}`,{
          group:tr("技能","Skills"),icon:"layers",iconColor:palette.skill,badge:{label:"SKILL",color:palette.skill}
        });
      }
      for(const skill of c.mentions()){
        if(seen.has(skill.name))continue;
        const holders=usable.length?skill.holders.filter(id=>usable.includes(id)):skill.holders;
        if(usable.length&&!holders.length)continue;
        const desc=skill.description?.trim()||(holders.map(nameOf).join("、")+(skill.enabled?tr(" · 每次对话附带"," · attached every turn"):tr(" · 仅本轮注入"," · this turn only")));
        add(skill.title||skill.name,desc,()=>replace("$"+skill.name+" "),`${skill.name} ${skill.title||""} ${skill.description||""}`,{
          group:tr("技能","Skills"),icon:"layers",iconColor:palette.skill,badge:{label:"SKILL",color:palette.skill}
        });
      }
      if(!rows.length)add(tr("管理 Skills 与 MCP","Manage Skills & MCP"),tr("前往设置安装或导入技能","Install or import Skills in Settings"),()=>{replace();c.openSettings("Skills 与 MCP")},"",{
        group:tr("技能","Skills"),icon:"settings",iconColor:palette.muted
      });
    }else if(tag==="/"){
      const cmd=(id:string,help:string,run:()=>void)=>add(id,help,run,"/"+id+" "+id,{
        group:"命令与模式",icon:slashMeta[id]?.icon||"terminal",iconColor:palette.copy
      });
      if(!c.multi()&&!c.policy()&&!c.staging())cmd("plan",c.choice().plan?"退出计划模式":slashMeta.plan.desc,()=>{
        replace();c.togglePlan();
      });
      if(c.cwd()){
        cmd("files",slashMeta.files.desc,()=>{replace();c.show("files")});
        cmd("review",slashMeta.review.desc,()=>{replace();c.show("diff")});
      }
      cmd("inbox",slashMeta.inbox.desc,()=>{replace();c.go("inbox")});
      cmd("context",slashMeta.context.desc,()=>{replace();c.inspector()});
      cmd("workflow",slashMeta.workflow.desc,()=>{replace();c.show("flow")});
      add(tr("记住","remember"),slashMeta.remember.desc,()=>{replace(tr("/记住 ","/remember "))},"/记住 /remember remember 记住",{
        group:"命令与模式",icon:"layers",iconColor:palette.primary
      });
    }else if(tag==="#"){
      if(query){
        for(const m of (c.current()?.messages||[]).slice().reverse()){
          if(!["user","assistant"].includes(m.role)||c.owner(m.turn)!==c.goalId()||c.excluded().includes("t:"+m.turn))continue;
          const title=(m.role==="user"?"提问":"回答")+" #"+m.turn;
          const preview=singleLine(m.body);
          add(title,preview.slice(0,64)||"引用原文",()=>{
            c.selection("reply-"+m.seq,title+" · 消息 "+m.seq,m.body,m.turn);
            if(c.materials().some(a=>a.selection==="reply-"+m.seq))replace();
          },title+" "+preview.slice(0,200),{group:"本会话消息",icon:"corner_down_right",iconColor:palette.muted});
        }
      }
      if(!c.cwd())return rows.sort((a,b)=>a.score-b.score).slice(0,24);
      const paths=files();
      const use=(path:string)=>{
        const before=c.draft();
        c.pin({kind:"file",session:c.sid(),root:c.cwd()!,path},()=>{if(c.draft()===before)replace()});
      };
      for(const path of paths){
        const cut=path.lastIndexOf("/");
        const base=cut>=0?path.slice(cut+1):path;
        const dir=cut>=0?path.slice(0,cut):"项目根目录";
        add(base,dir,()=>use(path),path,{group:"项目文件",icon:"files",iconColor:palette.muted});
      }
      if(!rows.length&&query)add(query,"按路径引用",()=>use(query),query,{group:"项目文件",icon:"files",iconColor:palette.muted});
      if(!paths.length&&!query)add("选择项目文件","在侧栏浏览项目文件",()=>{replace();c.show("files")},"",{group:"项目文件",icon:"folder",iconColor:palette.muted});
    }else if(tag==="@"){
      // Surface currently available Harnesses + enabled Legato MCP servers (@mcp:<slug>).
      const ready=c.agents().filter(id=>!c.unavailable(id));
      const pool=ready.length?ready:c.agents();
      const names=pool.map(id=>({id,label:nameOf(id)}));
      for(const seat of seatChoices(names,c.target(),c.team(),c.draft(),{},query)){
        const member=c.multi()?c.team().find(m=>m.harness===seat.harness):seat.harness===c.target()?c.config():undefined;
        const spec=modelLine({harness:seat.harness,model:member?.model||"",effort:member?.effort||""},c.catalog()," ");
        const cleanSpec=spec&&spec!=="本机默认"&&spec!=="执行者推荐"?spec:"";
        const help=[cleanSpec,seat.help].filter(Boolean).join(" · ");
        add(seat.label,help,()=>{
          replace(seat.token);
          if(seat.model)c.tuneSeat(seat.harness,seat.n,{model:seat.model,once:false});
        },seat.key,{group:tr("当前可用执行者","Available Agents"),harness:seat.harness});
      }
      const enabledMcps=liveMcps().filter(s=>s.enabled);
      for(const srv of enabledMcps){
        const proto=srv.transport==="streamable_http"?"HTTP":srv.transport==="sse"?"SSE":"stdio";
        const help=srv.tools.length>0
          ?tr(`${srv.tools.length} 个工具 · ${proto}`,`${srv.tools.length} tools · ${proto}`)
          :`${proto} · ${srv.command||srv.url||tr("Legato 中枢","Legato Hub")}`;
        add(srv.name,help,()=>replace("@mcp:"+srv.slug+" "),`mcp:${srv.slug} mcp ${srv.slug} ${srv.name}`,{
          group:tr("MCP 服务","MCP Servers"),icon:"terminal",iconColor:palette.primary,badge:{label:"MCP",color:palette.primary}
        });
      }
      if(!enabledMcps.length&&query.toLowerCase().startsWith("mcp")){
        add(tr("配置 MCP 服务","Configure MCP Servers"),tr("前往「Skills 与 MCP」粘贴 JSON 或导入","Paste JSON or import in Skills & MCP"),()=>{replace();c.openSettings("Skills 与 MCP")},"mcp",{
          group:tr("MCP 服务","MCP Servers"),icon:"settings",iconColor:palette.muted
        });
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
    const quickMemory=parseQuickMemoryInput(value);
    if(quickMemory){
      browsing=-1;
      c.openMemoryCapture({
        text:quickMemory,
        defaultScope:c.cwd()?"workspace":"personal",
        defaultKind:inferMemoryKind(quickMemory),
        source:"manual",
        restoreDraftOnCancel:value
      });
      c.draft.set("");
      return;
    }
    const option=options()[current()];
    if(option){option.run();return}
    browsing=-1;c.send();
  }
  const maxRows=7;
  const from=()=>Math.max(0,Math.min(current()-3,options().length-maxRows));
  const slice=computed(()=>options().slice(from(),from()+maxRows));
  function Choices(){
    return <If when={open()&&(options().length||word()?.tag==="#"||word()?.tag==="@")}>
      <View style={{gap:1,paddingVertical:5,paddingHorizontal:4,borderRadius:13,backgroundColor:t().raised,borderWidth:1,borderColor:t().line,boxShadow:t().floatShadow}}>
        <Each of={slice()}>{(v,i)=>{
          const showGroup=()=>{
            const g=v().group;
            if(!g)return false;
            const prev=i()>0?slice()[i()-1]?.group:undefined;
            return g!==prev;
          };
          const active=()=>current()===from()+i();
          return <View style={{gap:1}}>
            <If when={showGroup()}>
              <Text style={{...muted(11,560),paddingHorizontal:10,paddingTop:i()===0?3:7,paddingBottom:3}}>{v().group}</Text>
            </If>
            <ActionButton variant="ghost" size="sm" testID={"suggest-"+(from()+i())} onPress={()=>v().run()} selected={active()}
              style={[actionLayout.row, {...row,paddingHorizontal:10,height:32,borderRadius:radii.field,gap:9,overflow:"hidden",backgroundColor:active()?t().fill:"transparent"}]}
              hoverStyle={{backgroundColor:t().fill}}>
              <If when={v().harness} else={<Icon name={v().icon||"layers"} size={14} color={v().iconColor||t().muted}/>}>
                <AgentMark id={v().harness!} size={15}/>
              </If>
              <Text style={{...text(13,560,t().ink),flexShrink:0,numberOfLines:1}}>{singleLine(v().name)}</Text>
              <Text style={{...muted(12.5,420),flex:1,minWidth:0,numberOfLines:1}}>{singleLine(v().help)}</Text>
              <If when={v().badge}>{b=>
                <View style={{paddingHorizontal:5.5,paddingVertical:1.5,borderRadius:4.5,backgroundColor:b().color.slice(0,7)+(dark()?"24":"18"),flexShrink:0}}>
                  <Text style={{fontFamily:"Menlo",fontSize:9.5,fontWeight:600,color:b().color,lineHeight:12}}>{b().label}</Text>
                </View>
              }</If>
              <If when={active()}><Text style={{...muted(11,500),flexShrink:0}}>↵</Text></If>
            </ActionButton>
          </View>;
        }}</Each>
        <If when={word()?.tag==="#"}><View style={{paddingHorizontal:6,paddingTop:3}}><References c={c} query={word()?.query} clear={()=>replace()}/></View></If>
      </View>
    </If>
  }
  return {Choices,submit,change,composing,cursor,move,dismiss};
}
