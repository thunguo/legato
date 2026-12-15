import {ReviewCard} from "./review";
import { View, Text, Image, Scroll, Overlay, Clipboard, signal, computed, effect, cleanup,
  type InputRef, type ViewRef, type ScrollRef } from "nsh";
import { Attachments,Pin,referenceMenu } from "./references";
import { FlowCards,Source } from "./workflow";
import { RoundView,TeamBar } from "./team";
import { Permission, Models } from "./options";
import { Input, TextView } from "nsh/base";
import { type Client, type Harness, type Turn, type CodexStatus, nameOf, states,folderName } from "./client";
import { Button, Icon, IconButton, column, row, center, theme as t, dark, muted, text } from "./common";
import Light from "../docs/design/reference/Legato-Light.svg";
import Dark from "../docs/design/reference/Legato-Dark.svg";

type Props={c:Client};
function Target(p:Props & {focus:()=>void}) {
  const {c}=p;
  const open=signal(false);
  let anchor!:ViewRef;
  function choose(h:Harness,plan=false) {
    c.select(h,plan); open.set(false); p.focus();
  }
  return <View>
    <View role="button" testID="target" accessibilityLabel="切换 Harness" ref={v=>anchor=v}
      onPress={()=>{open.update(v=>!v); if(open()){void c.refresh(true);void c.choicesForProject();}}}
      style={{...row,gap:7,borderRadius:9,paddingHorizontal:8,height:32}} hoverStyle={{backgroundColor:t().hover}}>
      <Icon name={c.target()} size={19}/><Text style={text(13,500)}>{c.multi()?String.fromCharCode(65+c.index())+" · "+nameOf(c.target()):(c.profile()||nameOf(c.target()))}{c.choice().plan?" · 计划":""}</Text>
      <Icon name="chevron_down" size={12}/>
    </View>
    <If when={open()}>
      <Overlay anchor={anchor} align="start" placement="bottom" offset={6} margin={14} onCancel={()=>open.set(false)}
        onPressOutside={()=>open.set(false)}
        style={{padding:5,borderRadius:16,width:282,borderColor:t().border,borderWidth:1,backgroundColor:t().raised,
          boxShadow:"0 6px 32px #0000001f, 0 2px 5px #0000000d"}}>
        <Scroll style={{height:Math.min(435,276+Math.max(0,c.choices().length-3)*58+c.profiles().length*36+(c.target()==="codex"?44:0)+(c.target()!=="auto"?74:0))}}>
        <Text style={{...muted(11,550),marginTop:6,marginBottom:5,marginLeft:10}}>{c.multi()?"切换为单独发送":"下一条消息发给"}</Text>
        <Each of={c.choices()}>{h=>
          <View role="button" testID={"pick-"+h()} accessibilityLabel={nameOf(h())} onPress={()=>choose(h())}
            hoverStyle={{backgroundColor:t().hover}} style={{...row,paddingHorizontal:10,paddingVertical:10,borderRadius:10,gap:10,
            backgroundColor:c.target()===h()?t().fill:"transparent"}}>
            <Icon name={h()} size={22}/>
            <View style={{flex:1,gap:3}}><Text style={text(13,550)}>{nameOf(h())}</Text>
              <Text style={muted(11)}>{c.unavailable(h())||(h()==="auto"?"按规则推荐，发送前可改选":h()==="pi"?"Pi RPC · 只读对话":!["codex","claude"].includes(h())?"ACP · 原文转交":c.cwd()?(h()==="codex"?"项目工具 · 支持计划模式":"项目工具 · 支持提问"):(h()==="codex"?"对话 · 支持计划模式":"对话 · 支持提问"))}</Text>
            </View>
            <If when={c.target()===h()} else={<Text style={muted(11)}>{h()==="codex"?"⌘1":h()==="claude"?"⌘2":""}</Text>}>
              <Icon name="check" size={16} color={t().blue}/>
            </If>
          </View>
        }</Each>
        <Each of={c.profiles()}>{v=>
          <View role="button" testID={"profile-"+v().name} onPress={()=>{c.useProfile(v());open.set(false);p.focus()}} hoverStyle={{backgroundColor:t().hover}} style={{...row,gap:9,padding:9,borderRadius:9}}>
           <Icon name={v().target}/><Text style={{...text(13,500),flex:1}}>{v().name}</Text><Text style={muted(11)}>{nameOf(v().target)}</Text>
          </View>
        }</Each>
        <View role="button" testID="plan-workflow" onPress={()=>{open.set(false);c.planWith(0);p.focus()}}
          style={{...row,gap:10,borderRadius:10,padding:10}} hoverStyle={{backgroundColor:t().hover}}>
          <Icon name="git_branch" size={19}/><Text style={text(13,550)}>编排工作流</Text>
        </View>
        <If when={c.team().length<4&&c.target()!=="auto"}>
          <View style={{height:1,backgroundColor:t().line,margin:5}}/>
          <Text style={{...muted(11,550),margin:8}}>添加实例 · 支持同款工具</Text>
          <View style={{...row,flexWrap:"wrap",paddingHorizontal:5,gap:5,paddingBottom:4}}>
            <Each of={c.agents()}>{h=>
              <View role="button" testID={"add-"+h()} disabled={!!c.unavailable(h())} onPress={()=>{c.add(h());open.set(false);p.focus()}}
                hoverStyle={{backgroundColor:t().line}} style={{...row,borderRadius:8,backgroundColor:t().fill,gap:5,minWidth:111,paddingHorizontal:6,height:31,opacity:c.unavailable(h())?.length?0.45:1}}>
                <Icon name="plus" size={13}/><Text style={text(12,500)}>{nameOf(h())}</Text>
              </View>
            }</Each>
          </View>
        </If>
        <If when={c.target()==="codex"&&!c.multi()}>
          <View style={{backgroundColor:t().line,height:1,margin:5}}/>
          <View role="button" testID="plan" onPress={()=>choose("codex",!c.choice().plan)} hoverStyle={{backgroundColor:t().hover}}
            style={{...row,gap:10,height:34,paddingHorizontal:11,borderRadius:9}}>
            <Icon name="circle_help" size={16}/><Text style={{...text(13),flex:1}}>计划模式</Text>
            <If when={c.choice().plan}><Icon name="check" color={t().blue}/></If>
          </View>
        </If>
        <View role="button" testID="target-settings" onPress={()=>{open.set(false);c.go("hub")}} hoverStyle={{backgroundColor:t().hover}} style={{...row,padding:9,gap:9,borderRadius:9}}>
         <Icon name="settings_2"/><Text style={text(13)}>管理执行者与扩展…</Text>
        </View>
        </Scroll>
      </Overlay>
    </If>
  </View>;
}

function Shortcuts(p:Props){
  const {c}=p;
  const prefix=computed(()=>c.draft().match(/(?:^|\s)([@#$][^\s@#$]*)$/)?.[1]??(c.draft().match(/^\/\w*$/)?.[0]||""));
  function clear(){c.draft.set(c.draft().slice(0,-prefix().length));}
  function choose(h:Harness,plan=false){clear();c.select(h,plan);}
  function file(){
    const path=prefix().slice(1);
    if(!path){clear();c.show("files");return;}
    c.pin({kind:"file",session:c.sid(),root:c.cwd()!,path},clear);
  }
  return <If when={prefix()}>
    <View style={{...row,gap:6,paddingHorizontal:6,flexWrap:"wrap"}}>
      <If when={prefix()[0]==="#"}>
        <If when={"#codex".startsWith(prefix().toLowerCase())}><Button label="#Codex" icon="codex" action={()=>choose("codex")}/></If>
        <If when={"#claude".startsWith(prefix().toLowerCase())}><Button label="#Claude Code" icon="claude" action={()=>choose("claude")}/></If>
      </If>
        <Each of={c.agents().filter(h=>!["codex","claude"].includes(h)&&("#"+nameOf(h)).toLowerCase().startsWith(prefix().toLowerCase()))}>{h=><Button label={"#"+nameOf(h())} action={()=>choose(h())}/>}</Each>
        <Each of={c.profiles().filter(v=>("#"+v.name).startsWith(prefix()))}>{v=><Button label={"#"+v().name} action={()=>{clear();c.useProfile(v())}}/>}</Each>
      <If when={prefix()[0]==="$"}>
        <Each of={c.skills().filter(x=>("$"+x).startsWith(prefix()))}>{name=><Button label={"$"+name()} action={()=>{clear();c.draft.set(c.draft()+"请使用「"+name()+"」技能 ")}}/>}</Each>
        <If when={!c.skills().length}><Button label="管理技能" action={()=>c.go("hub")}/></If>
      </If>
      <If when={prefix()[0]==="/"}>
        <If when={"/plan".startsWith(prefix())}><Button label="/plan  计划" action={()=>choose("codex",true)}/></If>
        <If when={"/files".startsWith(prefix())&&c.cwd()}><Button label="/files  文件" action={()=>{clear();c.show("files")}}/></If>
        <If when={"/review".startsWith(prefix())&&c.cwd()}><Button label="/review  变更" action={()=>{clear();c.show("diff")}}/></If>
        <If when={"/inbox".startsWith(prefix())}><Button label="/inbox  收件箱" action={()=>{clear();c.go("inbox")}}/></If>
      </If>
      <If when={prefix()[0]==="@"}><Button id="cite-picker" label="引用会话或结果…" action={()=>referenceMenu(c,prefix().slice(1),clear)}/></If>
      <If when={prefix()[0]==="@"&&c.cwd()}><Button icon="paperclip" label={prefix()==="@"?"选择项目文件":"引用 "+prefix().slice(1,42)} action={file}/></If>
    </View>
  </If>;
}

function Composer(p:Props) {
  const {c}=p;
  let input:InputRef|undefined;
  const focused=signal(false),height=signal(48);
  const focus=()=>input?.focus();
  effect(()=>{
    const id=c.target(),content=c.draft(),sid=c.sid(),path=c.cwd(),access=c.access();
    if(id==="auto"&&content.trim()){
      const timer=setTimeout(()=>void c.previewRoute(),240);
      return ()=>clearTimeout(timer);
    }
  });
  effect(()=>{c.target();c.cwd();c.sid();void c.choicesForProject();});
  const canSend=()=>!c.classifying()&&c.ready()&&!!c.draft().trim()&&!c.pending()&&!c.missing()&&!c.data().draining;
  const running=computed(()=>c.jobs().find(j=>!j.anchor&&(j.state==="running"||j.state==="waiting")));
  const stopping=()=>!!running()&&!c.draft().trim();
  effect(()=>{
    c.sid();
    const f=requestAnimationFrame(focus);
    return ()=>cancelAnimationFrame(f);
  });
  effect(()=>{if(!c.draft())height.set(48);});
  return <View style={{...column,gap:9}}>
    <Shortcuts c={c}/>
    <If when={c.desk().projects.length>1}><View role="button" testID="composer-projects" onPress={()=>c.manage()} style={{...row,gap:6,paddingHorizontal:10}}>
     <Icon name="folder" size={14} color={t().blue}/><Text style={text(12,550,t().blue)}>执行于 {folderName(c.desk().projects[0]||"")}</Text>
     <Text style={{...muted(),flex:1,numberOfLines:1}}>参考 {c.desk().projects.slice(1).map(folderName).join("、")}</Text><Icon name="chevron_down" size={12}/>
    </View></If>
    <If when={c.excluded().length}><View role="button" onPress={c.inspector} style={{...row,paddingHorizontal:9,gap:5}}>
      <Icon name="layers" size={13} color={t().blue}/><Text style={text(12,500,t().blue)}>本轮已排除 {c.excluded().length} 项</Text>
    </View></If>
    <If when={c.planning()}>
      <View style={{...row,gap:7,paddingHorizontal:8}}>
        <Icon name="git_branch" color={t().blue}/>
        <Text style={{...text(12,550,t().blue),flex:1,numberOfLines:1}}>{c.wf.intent()>0?"调整 · "+c.wf.current()?.title:"新工作流"} · {nameOf(c.target())} 拟图</Text>
        <IconButton icon="x" label="作为普通消息发送" action={()=>c.wf.intent.set(-2)}/>
      </View>
    </If>
    <If when={c.multi()}><TeamBar c={c}/></If>
    <If when={c.materials().length}><Attachments c={c}/></If>
    <If when={c.lineDraft()}><View style={row}><Text style={{...muted(),flex:1}}>行级请求 · 已保留原草稿</Text><Button label="返回草稿" action={c.restoreLine}/></View></If>
    <If when={c.transfer()}>
      <View style={{...row,gap:7,paddingHorizontal:10}}>
        <Icon name="corner_down_right" size={14} color={t().blue}/>
        <Text style={{...muted(),flex:1}}>{c.willCompact()?"长记录可能压缩":"原文转交"} · 将向 {c.multi()?"各实例":nameOf(c.target())} 补入 {c.transfer()} 条记录{c.target()==="claude"?"，按来源标注为文本":""}</Text>
      </View>
    </If>
    <If when={c.target()==="auto"&&c.draft().trim()}>
      <View style={{gap:4,paddingHorizontal:8}}>
        <If when={c.route()} else={<Text style={muted(12)}>正在匹配本机规则…</Text>}>{r=>
         <View style={{gap:5}}>
          <View style={{...row,gap:7,flexWrap:"wrap"}}>
           <Icon name={r().id} size={15}/><Text style={text(12,550,t().blue)}>{nameOf(r().id)}</Text>
           <Text style={{...muted(12),flex:1}}>{r().by?nameOf(r().by!)+" 推荐 · ":""}{r().reason}</Text>
           <If when={r().classifier}><Button id="smart-route" label={c.classifying()?"分类中…":"请 "+nameOf(r().classifier!)+" 分类"} disabled={c.classifying()} action={()=>void c.classify()}/></If>
           <Button label="固定本次选择" action={()=>c.select(r().id)}/>
          </View>
          <Text style={muted(11)}>{c.materials().length+" 份附件 · "+(c.cwd()?"项目":"独立会话")+" · 按当前上下文派发"}{r().fallback?" · 已授权备用 "+nameOf(r().fallback!):""}</Text>
          <If when={r().classifier}><Text style={muted(11)}>分类仅发送本条正文和候选 ID，可能消耗额度。</Text></If>
         </View>
        }</If>
      </View>
    </If>
    <If when={c.autoIntent()&&!c.wf.open()&&!c.materials().length}>
      <View style={{...row,gap:8,paddingHorizontal:9}}>
       <Icon name="timer" color={t().blue}/><Text style={{...muted(12),flex:1}}>发送后核对自动化草稿，确认启用才会定期执行</Text>
       <Button label="普通对话" action={()=>c.autoBypass.set(c.draft())}/>
      </View>
    </If>
    <If when={c.missing()}>
      <View style={{...row,gap:6,paddingHorizontal:8}}>
        <Icon name="circle_alert" color={t().orange}/><Text style={{...muted(),flex:1}}>{nameOf(c.target())} · {c.missing()}</Text>
        <Button label="重新检测" action={()=>void c.refresh(true)}/>
      </View>
    </If>
    <If when={c.queue()}>
      <View style={{...row,gap:6,paddingHorizontal:7,flexWrap:"wrap"}}>
        <Text style={{...muted(),width:"100%"}}>排队会等待前序结果。立即并行会固定当前进度，独立执行。</Text>
        <If when={!c.choice().plan}><Button label="立即并行" id="run-now" action={()=>c.send(true,true)}/></If>
        <Button label="取消" action={()=>c.queue.set(false)}/>
        <Button label="排队等结果" primary action={()=>c.send(true)}/>
      </View>
    </If>
    <View ref={c.composerBox} style={{padding:1,borderRadius:24,backgroundColor:c.into()?t().blue:t().border,backgroundImage:focused()?t().focus:undefined,boxShadow:t().shadow}}>
      <View style={{backgroundColor:t().raised,borderRadius:23,padding:13,gap:9}}>
        <Input ref={v=>input=v} testID="composer" accessibilityLabel="消息" multiline autoFocus submitBehavior="submit"
          placeholder={c.planning()?(c.wf.intent()>0?"说说要调整哪些步骤…":"描述分工、执行顺序和完成条件…"):c.multi()?(c.mode()==="talk"?"想一起讨论什么？":c.latest()?.state==="choice"?"继续追问已选实例…":"发送给 "+c.team().length+" 个实例…"):c.sid()?("发消息给 "+nameOf(c.target())+"…"):"想从哪里开始？"}
          autoCorrect={false} readonly={c.pending()} value={c.draft()} onFocus={()=>focused.set(true)} onBlur={()=>focused.set(false)}
          onChange={e=>{c.draft.set(e.value);c.queue.set(false);}}
          onContentSizeChange={e=>height.set(Math.max(48,Math.min(154,Math.ceil(e.size.height))))}
          onSubmit={e=>{c.draft.set(e.text);c.send();}}
          style={{...text(16),height:height(),marginTop:9,marginHorizontal:9,backgroundColor:"transparent",
            borderWidth:0,padding:0,placeholderColor:t().muted,caretColor:t().blue}}/>
        <View style={{...row,gap:5}}>
          <If when={c.cwd()||c.sid()}><IconButton id="references" icon="paperclip" label="引用文件、会话或结果" action={()=>referenceMenu(c)}/></If>
          <If when={!c.sid()&&!c.cwd()}><IconButton icon="plus" size={20} label="选择项目目录" action={c.pick} color={t().copy}/></If>
          <Target c={c} focus={focus}/><If when={c.target()!=="auto"}><Models c={c}/></If>
          <IconButton id="context" icon="layers" label="本轮上下文  ⌘⇧I" size={16} color={c.inspectVisible()||c.excluded().length?t().blue:t().muted} action={c.inspector}/>
          <View style={{flex:1}}/>
          <If when={!c.planning()&&c.cwd()&&(!c.multi()||c.mode()!=="talk")}><Permission c={c}/></If>
          <View testID={stopping()?"stop":"send"} role="button" accessibilityLabel={stopping()?"停止任务":"发送"}
            tooltip={stopping()?"停止任务":"回车发送，Shift + 回车换行"} disabled={stopping()?c.pending():!canSend()}
            onPress={()=>{const job=running(); if(stopping()&&job) void c.act("cancel",{id:job.turn}); else c.send();}}
            style={{...center,marginLeft:10,width:33,height:33,borderRadius:17,backgroundColor:stopping()?t().ink:canSend()?"#345ddd":t().line}}>
            <If when={stopping()} else={<Icon name="arrow_up" size={20} color={canSend()?"#ffffff":t().muted}/>}>
              <View style={{width:11,height:11,backgroundColor:t().paper,borderRadius:2}}/>
            </If>
          </View>
        </View>
      </View>
    </View>
  </View>;
}

function Copy(p:{value:string}) {
  const done=signal(false);
  let timer:number|undefined;
  cleanup(()=>clearTimeout(timer));
  async function copy(){
    try {
      if(await Clipboard.writeText(p.value)==="failed")return;
      done.set(true); clearTimeout(timer);timer=setTimeout(()=>done.set(false),1400);
    } catch {done.set(false);}
  }
  return <IconButton icon={done()?"check":"copy"} label={done()?"已复制":"复制回复"} size={14} action={()=>void copy()}/>;
}

function Body(p:{value:string}) {
  return <TextView markdown={p.value} selectable links="report" options={{html:false,images:false,links:false,preserveLineBreaks:true}}
    codeBlockLanguageLabel codeBlockScrollbar tableScrollbar
    styles={{root:{...text(15,400,t().copy),lineHeight:24},paragraph:{...text(15,400,t().copy),lineHeight:24},
      heading:{...text(17,600),lineHeight:26},code:{fontFamily:"Menlo",fontSize:13,color:t().blue},
      codeBlock:{backgroundColor:t().fill,padding:12,borderRadius:12},codeBlockCode:{...text(13),lineHeight:20,fontFamily:"Menlo"}}}/>;
}

function questionText(role:string,body:string) {
  try {
    const v=JSON.parse(body);
    if(role==="question") return v.map((f:{question:string})=>f.question).join("\n");
    return Object.values(v).flat().join("、");
  } catch {return body;}
}

const stages:Record<CodexStatus["phase"],string>={
  connecting:"正在连接 Codex", handoff:"正在补入历史记录", waiting:"等待模型响应",
  thinking:"正在推理",tool:"正在执行工具",retrying:"连接中断，正在重试",
  fallback:"已切换到 HTTP，等待响应",replying:"正在回复",done:"正在保存回复",
};
const duration=(ms:number)=>ms<1000?ms+" ms":(ms/1000).toFixed(1)+" 秒";
function CodexTime(p:{info:CodexStatus}){
  function detail(){
    const v=p.info;
    const route=v.transport==="native"?"原生连接":v.transport==="http"?"HTTP 流式":"回退到 HTTP";
    return [route,v.reused?"复用进程":"新进程",v.forked?"已从原线程分支":"",
      v.readyMs==null?"":"就绪 "+duration(v.readyMs),v.retries?"重试 "+v.retries+" 次":"",
      "总耗时 "+duration(v.elapsedMs)].filter(Boolean).join(" · ");
  }
  return <View tooltip={detail()} style={{flexShrink:1}}>
    <Text style={{...muted(11),numberOfLines:1}}>{p.info.firstMs==null?"用时 "+duration(p.info.elapsedMs):"首字 "+duration(p.info.firstMs)}</Text>
  </View>;
}

function InProgress(p:{c:Client;turn:Turn}){
  const {c}=p;
  const ended=()=>["failed","cancelled","unknown"].includes(p.turn.state);
  function status(){
    if(p.turn.cancel_requested&&!ended())return "正在停止";
    const info=p.turn.codex;
    if(p.turn.state!=="running"||!info)return states[p.turn.state];
    const suffix=info.phase==="retrying"?" · 第 "+info.retries+" 次":"";
    return (stages[info.phase]??states.running)+suffix;
  }
  return <View style={{gap:9}}>
    <If when={p.turn.partial}><Text style={{...text(15,400,t().copy),lineHeight:24}}>{p.turn.partial}</Text></If>
    <View style={{...row,gap:8}}>
      <Icon name={ended()?"circle_alert":p.turn.state==="waiting"?"inbox":"activity"} color={ended()?t().orange:t().blue} size={15}/>
      <Text style={{...muted(13),flex:1}}>{status()}{p.turn.error?" · "+p.turn.error:""}</Text>
      <If when={p.turn.state==="waiting"}><Button primary label={c.data().inbox.find(q=>q.turn===p.turn.turn)?.fields[0].kind?"去审批":"去回答"} action={()=>c.go("inbox")}/></If>
      <If when={p.turn.state==="blocked"}><Button label="恢复队列" action={()=>void c.act("release",{session:c.sid()})}/></If>
      <If when={p.turn.state==="queued"||p.turn.state==="blocked"}><Button label="取消任务" action={()=>void c.act("cancel",{id:p.turn.turn})}/></If>
      <If when={ended()&&!c.draft()}><Button label="放回输入框" action={()=>{c.select(p.turn.harness,!!p.turn.plan_mode);c.draft.set(p.turn.prompt);}}/></If>
    </View>
  </View>;
}

function Conversation(p:Props) {
  const {c}=p;
  let scroll:ScrollRef|undefined;
  const follow=signal(true);
  const end=()=>scroll?.scrollToEnd({animated:false});
  effect(()=>{c.sid();follow.set(true);});
  effect(()=>{
    c.stream(); c.wf.items().length;
    if(!follow()) return;
    const f=requestAnimationFrame(end);
    return ()=>cancelAnimationFrame(f);
  });
  return <View style={{flex:1,minHeight:0}}>
    <Scroll ref={v=>scroll=v} style={{flex:1}} testID="history" contentStyle={{paddingHorizontal:40,paddingTop:20,paddingBottom:22}}
      onScroll={e=>follow.set(e.contentSize.height-e.size.height-e.offset.y<64)}>
      <View style={{...column,gap:24}}>
        <FlowCards c={c} after={0}/>
        <Each of={c.stream()} key={job=>job.turn}>{turn=>
          <View style={{gap:17}}>
            <View selectable style={{alignSelf:"flex-end",maxWidth:"82%",backgroundColor:t().fill,paddingHorizontal:16,paddingVertical:11,borderRadius:19}}>
              <Text style={{...text(15),lineHeight:23}}>{turn().prompt.split("\n\n[Legato 附件 · ")[0]}</Text>
              <Each of={turn().prompt.split("\n\n[Legato 附件 · ").slice(1)}>{part=>
                <Text style={{...muted(11),marginTop:5,numberOfLines:1}}>↳ {part().split("]")[0]}</Text>
              }</Each>
            </View>
            <If when={turn().options.refs?.length}><View role="button" onPress={()=>void c.reuse(turn())} style={{alignSelf:"flex-end"}}>
              <Text style={text(12,500,t().blue)}>再次引用这组材料</Text>
            </View></If>
            <If when={turn().round}>{g=><RoundView c={c} g={g()}/>}</If>
            <If when={!turn().round}>
            <View style={{gap:10}}>
              <View style={{...row,gap:8}}>
                <Icon name={turn().harness} size={20}/><Text style={text(13,600)}>{nameOf(turn().harness)}</Text>
                <If when={turn().handoff?.mode==="verbatim"}><Text style={muted(11)}>原文转交 · {turn().handoff?.items??turn().handoff?.transferred.length} 条</Text></If>
                <If when={turn().handoff?.mode==="compressed"}><Text style={muted(11)}>早期已压缩 · 原文已保留</Text></If>
                <If when={turn().options.route}>{r=><Text style={{...muted(11),flexShrink:1,numberOfLines:1}}>{"自动 · "+r().reason}</Text>}</If>
                <If when={turn().options.profile}><Text style={muted(11)}>{turn().options.profile}</Text></If>
                <If when={turn().usage}><Text style={muted(11)}>{turn().usage+" tokens"}</Text></If>
                <If when={turn().options.model}><Text style={{...muted(11),numberOfLines:1,flexShrink:1}}>{turn().options.model}</Text></If>
                <If when={turn().state==="done"?turn().codex:undefined}>{info=><CodexTime info={info()}/>}</If>
              </View>
              <Each of={c.events().filter(e=>e.turn===turn().turn)} key={e=>e.id}>{e=>
                <View role="button" onPress={()=>{c.focusEvent.set(e().id);c.show(e().kind==="diff"?"diff":"log")}} style={{...row,gap:7,borderRadius:7,paddingVertical:3}}>
                  <Icon name={e().kind==="action"?"activity":e().kind==="diff"?"file_diff":e().data.ok?"check":"circle_alert"} size={14}
                    color={e().kind==="action"?t().blue:e().data.ok?t().green:t().orange}/>
                  <Text style={{...muted(12,500),numberOfLines:1,flexShrink:1}}>{e().data.label}</Text>
                  <If when={e().kind==="diff"}><Pin c={c} source={{kind:"diff",session:c.sid(),id:e().id}}/><Source c={c} label={"Diff · "+e().data.label} value={e().data.body}/></If>
                  <Text style={muted(11)}>{e().kind==="action"?(turn().state==="waiting"?"等待审批":turn().state==="running"?"执行中":"未完成"):e().kind==="diff"?"查看 Diff":e().data.ok?"":"未执行成功"}</Text>
                  <Icon name="chevron_right" size={12}/>
                </View>
              }</Each>
              <Each of={turn().messages.filter(m=>m.role!=="user"&&m.role!=="tool")} key={m=>m.seq}>{m=>
                <If when={m().role==="assistant"} else={<View selectable><Text style={muted(13)}>{m().role==="question"?"提问 · ":"你的回答 · "}{questionText(m().role,m().body)}</Text></View>}>
                  <Body value={m().body}/><View style={row}><Copy value={m().body}/>
                    <If when={turn().handoff?.items!==undefined}><IconButton id={"receipt-"+turn().turn} icon="layers" size={14} label="核对此轮输入" action={()=>void c.inspectTurn(turn().turn)}/></If>
                    <IconButton id={"branch-"+m().seq} label="从此回答创建分支" icon="git_branch" size={14} action={()=>c.manage("分支",m().seq)}/>
                    <Pin c={c} id={"pin-"+m().seq} source={{kind:"answer",session:c.sid(),id:turn().turn}}/>
                    <Source c={c} label={"回答 #"+m().seq} value={m().body}/>
                    <IconButton label="编辑后重发" icon="square_pen" size={14} action={()=>c.compose(turn().prompt,turn().harness)}/>
                    <IconButton label="重新生成草稿" icon="rotate_ccw" size={14} action={()=>c.compose("请结合目前的上下文，重新回答这条消息。\n"+turn().prompt,turn().harness)}/>
                  </View>
                </If>
              }</Each>
              <If when={turn().state!=="done"}><InProgress c={c} turn={turn()}/></If>
            </View>
            </If>
            <Each of={c.data().reviews.filter(r=>r.owner===c.sid()&&r.origin===turn().turn)} key={r=>r.id}>{r=><ReviewCard c={c} r={r()}/>}</Each>
            <FlowCards c={c} after={turn().turn}/>
          </View>
        }</Each>
      </View>
    </Scroll>
    <If when={!follow()}><View style={{position:"absolute",bottom:10,alignSelf:"center",backgroundColor:t().raised,borderRadius:16,boxShadow:t().shadow}}>
      <IconButton icon="arrow_down" label="回到最新消息" action={()=>{follow.set(true);end();}}/>
    </View></If>
  </View>;
}

export function Chat(p:Props) {
  const {c}=p;
  return <View style={{flex:1,minHeight:0,justifyContent:c.sid()?"flex-end":"center"}}>
    <If when={c.sid()}><Conversation c={c}/></If>
    <View style={{paddingHorizontal:c.visiblePanel()||c.flowVisible()?16:36,paddingBottom:c.sid()?24:86,gap:30}}>
      <If when={!c.sid()}><Image src={dark()?Dark:Light} accessibilityLabel="Legato"
        style={{alignSelf:"center",width:170,height:62,objectFit:"contain"}}/></If>
      <Composer c={c}/>
    </View>
  </View>;
}

