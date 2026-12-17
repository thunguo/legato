import {View,Text,signal,computed,effect,keymap,type InputRef} from "nsh";
import {type Client,request,nameOf} from "./client";
import {matchScore,triggerWord} from "./workbench";
import {References} from "./references";
import {motion,ring,muted,text,theme as t,row} from "./common";

type Suggestion={name:string;help:string;run:()=>void;score:number};
export function suggestions(c:Client,input:()=>InputRef|undefined,focused:()=>boolean){
  const composing=signal(false),cursor=signal(-1),current=signal(0),files=signal<string[]>([]);
  const dismissed=signal(""),word=computed(()=>triggerWord(c.draft(),cursor()<0?c.draft().length:cursor()));
  const signature=()=>c.sid()+"|"+c.draft()+"|"+cursor();
  const open=()=>!!word()&&!composing()&&dismissed()!==signature();
  const visible=computed(()=>open()&&word()?.tag==="@"?c.cwd():null);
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
    const draft=c.draft();
    change(draft.slice(0,w.start)+value+draft.slice(w.end));
    place(w.start+value.length);
  }
  effect(()=>{
    const root=visible(),session=c.sid();files.set([]);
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
    if(tag==="#"){
      for(const h of c.agents())add("#"+nameOf(h),"切换执行者",()=>{replace();c.select(h)},nameOf(h));
      for(const p of c.profiles())add("#"+p.name,"执行者配置",()=>{replace();c.useProfile(p)},p.name);
    }else if(tag==="$"){
      for(const skill of c.skills())add("$"+skill,"技能",()=>replace("请使用「"+skill+"」技能 "),skill);
      if(!c.skills().length)add("管理技能","Skills 与 MCP",()=>{replace();c.go("hub")},"");
    }else if(tag==="/"){
      add("/plan",c.choice().plan?"退出计划模式":"计划模式",()=>{
        replace();c.togglePlan();
      });
      if(c.cwd()){
        add("/files","项目文件",()=>{replace();c.show("files")});
        add("/review","查看变更",()=>{replace();c.show("diff")});
      }
      add("/inbox","收件箱",()=>{replace();c.go("inbox")});
      add("/context","本轮上下文",()=>{replace();c.inspector()});
      add("/workflow","工作流画布",()=>{replace();c.show("flow")});
    }else if(tag==="@"){
      if(query){
        for(const m of (c.current()?.messages||[]).slice().reverse()){
          if(!["user","assistant"].includes(m.role)||c.owner(m.turn)!==c.goalId()||c.excluded().includes("t:"+m.turn))continue;
          const title=(m.role==="user"?"提问":"回答")+" #"+m.turn;
          add(title+" · "+m.body.slice(0,36),"引用原文",()=>{
            c.selection("reply-"+m.seq,title+" · 消息 "+m.seq,m.body,m.turn);
            if(c.materials().some(a=>a.selection==="reply-"+m.seq))replace();
          },title+" "+m.body.slice(0,200));
        }
      }
      if(!c.cwd())return rows.sort((a,b)=>a.score-b.score).slice(0,24);

      const paths=files();
      const use=(path:string)=>{
        const before=c.draft();
        c.pin({kind:"file",session:c.sid(),root:c.cwd()!,path},()=>{if(c.draft()===before)replace()});
      };
      for(const path of paths)add("引用 "+path,"项目文件",()=>use(path),path);
      if(!rows.length&&query)add("引用 "+query,"按路径",()=>use(query),query);
      if(!paths.length&&!query)add("选择项目文件","浏览",()=>{replace();c.show("files")});
    }
    return rows.sort((a,b)=>a.score-b.score).slice(0,24);
  });
  effect(()=>{word();current.set(0)});
  function recall(delta:number){
    const rows=c.current()?.turns||[];
    if(!rows.length||browsing<0&&delta<0)return;
    if(browsing<0)original=c.draft();
    browsing=Math.max(-1,Math.min(rows.length-1,browsing+delta));
    const turn=rows[rows.length-1-browsing];
    const value=browsing<0?original:(turn.options.submitted||turn.prompt).split("\n\n[Legato 附件 · ")[0];
    c.draft.set(value);c.queue.set(false);place(value.length);
  }
  effect(()=>{c.sid();browsing=-1;cursor.set(-1);dismissed.set("")});
  effect(()=>{
    if(!focused()||composing()||c.launcher()||c.queue()||c.pending()||c.modelOpen())return;
    const n=options().length;
    if(n)return keymap.bind({
      up:()=>current.update(i=>(i+n-1)%n),down:()=>current.update(i=>(i+1)%n),
      escape:()=>dismissed.set(signature())
    },{when:"always",forFocus:true});
    return keymap.bind({"ctrl+p":()=>recall(1),"ctrl+n":()=>recall(-1)},{when:"always",forFocus:true});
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
    return <If when={open()&&(options().length||word()?.tag==="@")}>
      <View style={{gap:2,padding:5,borderRadius:14,backgroundColor:t().raised,borderWidth:1,borderColor:t().line,boxShadow:t().shadow}}>
        <Each of={options().slice(from(),from()+4)}>{(v,i)=>
          <View role="button" focusVisibleStyle={ring(true)} testID={"suggest-"+(from()+i())} onPress={()=>v().run()} accessibilityState={{selected:from()+i()===current()}}
            style={{...row,...motion(90),paddingHorizontal:10,height:32,gap:8,borderRadius:9,backgroundColor:current()===from()+i()?t().faint:"transparent"}} hoverStyle={{backgroundColor:t().hover}}>
            <Text style={{...text(13,500),flex:1,numberOfLines:1}}>{v().name}</Text>
            <Text style={muted(12)}>{v().help}{current()===from()+i()?"   ↵":""}</Text>
          </View>
        }</Each>
        <If when={word()?.tag==="@"}><References c={c} query={word()?.query} clear={()=>replace()}/></If>
      </View>
    </If>
  }
  return {Choices,submit,change,composing,cursor};
}
