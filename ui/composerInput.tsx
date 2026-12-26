import {cleanup, computed, effect, Text, View, type Signal} from "nsh";
import {
  RichEditor, RichEditorPlugin, StarterKit, createRichEditor, defineExtension,
  replaceSuggestion, setTextSelection, suggestion, type RichEditorSession, type RichNodeViewProps
} from "nsh/base";
import type {InputPastedFile} from "nsh-longbridge";
import {AgentMark} from "./agentMark";
import {receiveFiles} from "./attachments";
import {nameOf, type Client} from "./client";
import {tr} from "./i18n/index.ts";
import {v2CachedMcpServers, v2CachedSkills} from "./v2Bridge";
import {charBefore, chipSpans, composerSource, documentEnd, mapChipPos, slashMeta, streamingRanges, type ComposerWord, type DocNode} from "./composerText";
import {dark, markdownStyles} from "./design";
import {sz} from "./zoom";
import {Icon, theme as t} from "./common";
import {WhisperTip, type WhisperBadge} from "./surfaces";
import {modelLine, parseSeats} from "./workbench";

export type TriggerSigil="@"|"#"|"$"|"/"|"&";
export type ComposerApi={focus():void;blur():void;setSelection(start:number,end:number):void;insertTrigger(sigil:TriggerSigil):void};
type Keys={onEnter:()=>void;onSteer?:()=>void;onTab?:()=>boolean;onArrow:(delta:number)=>boolean;onEscape:()=>boolean};

const triggers=[{key:"at",tag:"@"},{key:"hash",tag:"#"},{key:"skill",tag:"$"},{key:"slash",tag:"/"},{key:"remember",tag:"&"}] as const;
const chipClass="rounded-md bg-secondary px-1.5 font-medium text-foreground";
const streamClass={
  bold:"font-semibold",
  italic:"italic",
  strike:"line-through",
  code:"rounded bg-secondary px-0.5 font-mono text-primary"
} as const;

function harnessTone(id:string){
  if(id==="claude")return t().brandClaude;
  if(id==="codex")return t().brandCodex;
  if(id==="antigravity")return t().brandAntigravity;
  if(id==="dsh"||id==="deepseek")return t().brandDsh;
  if(id==="kimi")return t().brandKimi;
  return t().muted;
}

function readWord(editor:RichEditorSession):ComposerWord|null{
  for(const item of triggers){
    const state=editor.suggestion(item.key);
    if(!state?.active)continue;
    return {tag:item.tag,query:state.query||"",start:state.range.from,end:state.range.to,
      apply:value=>{editor.run(replaceSuggestion(value,item.key));}};
  }
  return null;
}
function blocked(editor:RichEditorSession){
  const ranges:{from:number;to:number}[]=[];
  for(const item of triggers){
    const state=editor.suggestion(item.key);
    if(state?.active)ranges.push({from:state.range.from,to:state.range.to});
  }
  return ranges;
}

export function ComposerField(p:{
  c:Client;token:Signal<ComposerWord|null>;keys:Keys;
  onReady:(api:ComposerApi)=>void;
  onFocus:()=>void;onBlur:()=>void;onComposition:(composing:boolean)=>void;
}){
  const {c,token,keys}=p;
  const keyPlugin=new RichEditorPlugin("composer-keys");
  const chips=new RichEditorPlugin("chips");
  let editor!:RichEditorSession;
  function ChipView(props:RichNodeViewProps){
    const raw=()=>String(props.node.attrs.token??"");
    const info=computed(()=>{
      const text=raw();
      const palette=t();
      if(text.startsWith("@")){
        if(text.startsWith("@mcp:")){
          const slug=text.slice(5);
          const srv=v2CachedMcpServers().find(s=>s.slug===slug||s.name===slug);
          const title=srv?.name||slug;
          const detail=srv
            ?tr(
                `${srv.tools.length>0?srv.tools.length+" 个工具 · ":""}通过 Legato MCP 中枢优先调用`,
                `${srv.tools.length>0?srv.tools.length+" tools · ":""}Dispatched via Legato MCP Hub`,
              )
            :tr("Legato MCP 服务引用","Legato MCP Server reference");
          return {kind:"mcp" as const,harness:"",label:title,sub:"",tag:"MCP",mono:false,accent:true,icon:"terminal",iconColor:palette.primary,tip:{title,badge:{label:"MCP",color:palette.primary},detail,compact:false}};
        }
        const names=c.agents().map(id=>({id,label:nameOf(id)}));
        const parsed=parseSeats(text,names)[0];
        if(parsed){
          const seat=c.called().find(s=>s.harness===parsed.harness&&(parsed.n?s.n===parsed.n:true));
          const spec=seat?modelLine({harness:parsed.harness,model:seat.model,effort:seat.effort},c.catalog()," "):"";
          const cleanSpec=spec&&spec!=="本机默认"&&spec!=="执行者推荐"?spec:"";
          const title=nameOf(parsed.harness)+(parsed.n>1?" "+parsed.n:"");
          const label=parsed.alias+(parsed.n>1?" "+parsed.n:"");
          const badge:WhisperBadge={label:"执行者",color:harnessTone(parsed.harness)};
          const detail="模型与强度："+(spec||"本机默认")+(seat?.once?" · 仅本轮":"");
          return {kind:"agent" as const,harness:parsed.harness,label,sub:cleanSpec,tag:"",mono:false,accent:false,icon:"layers",iconColor:palette.muted,tip:{title,badge,detail,compact:false}};
        }
        const label=text.slice(1);
        return {kind:"other" as const,harness:"",label,sub:"",tag:"",mono:false,accent:false,icon:"layers",iconColor:palette.muted,tip:{title:label,badge:{label:"提及",color:palette.muted},detail:"行内提及原语",compact:true}};
      }
      if(text.startsWith("$")){
        const name=text.slice(1);
        const liveSk=v2CachedSkills().find(s=>s.slug===name||s.name===name);
        const skill=c.mentions().find(m=>m.name===name);
        const detail=liveSk?.description
          ||skill?.description
          ||(skill
            ?skill.holders.map(nameOf).join("、")+(skill.enabled?" · 每次对话自动附带":" · 仅本轮注入技能指引")
            :"技能指令 · 仅本轮注入上下文");
        return {kind:"skill" as const,harness:"",label:liveSk?.name||skill?.title||name,sub:"",tag:"SKILL",mono:false,accent:false,icon:"layers",iconColor:palette.skill,tip:{title:liveSk?.name||name,badge:{label:"SKILL",color:palette.skill},detail,compact:false}};
      }
      if(text.startsWith("#")){
        const full=text.slice(1);
        const colon=full.indexOf(":");
        const path=colon>0?full.slice(0,colon):full;
        const range=colon>0?full.slice(colon+1):"";
        const base=path.split("/").pop()||path;
        return {kind:"file" as const,harness:"",label:base,sub:range,tag:"",mono:true,accent:false,icon:"files",iconColor:palette.muted,tip:{title:base,badge:{label:"FILE",color:palette.muted},detail:path!==base?full:"上下文文件引用",compact:path===base}};
      }
      if(text==="&"){
        return {
          kind:"remember" as const,
          harness:"",
          label:tr("随手记","Remember"),
          sub:"",
          tag:"MEM",
          mono:false,
          accent:true,
          icon:"book_open",
          iconColor:palette.primary,
          tip:{
            title:tr("随手记","Quick Remember"),
            badge:{label:"&",color:palette.primary},
            detail:tr("回车后保存为规则或记忆，不会发送给执行者","Press Enter to save as a rule or memory instead of sending"),
            compact:false
          }
        };
      }
      if(text.startsWith("/")){
        const name=text.slice(1);
        const meta=slashMeta[name];
        const accent=meta?meta.accent:false;
        return {kind:"cmd" as const,harness:"",label:name,sub:"",tag:"",mono:false,accent,icon:meta?.icon||"terminal",iconColor:accent?palette.primary:palette.muted,tip:{title:name,badge:{label:"CMD",color:palette.primary},detail:meta?.desc||("行首命令 /"+name),compact:true}};
      }
      return {kind:"other" as const,harness:"",label:text,sub:"",tag:"",mono:false,accent:false,icon:"layers",iconColor:palette.muted,tip:{title:text,compact:true}};
    });
    const bg=()=>{
      const palette=t();
      if(props.selected)return palette.danger+(dark()?"2a":"18");
      return info().accent?palette.primary+(dark()?"24":"16"):palette.fill;
    };
    return <View style={{alignSelf:"center",marginLeft:1.5,marginRight:1.5,flexShrink:0}}>
      <WhisperTip title={info().tip.title} detail={info().tip.detail} badge={info().tip.badge} compact={info().tip.compact} offset={7}>
        <View style={{
          flexDirection:"row",alignItems:"center",flexShrink:0,gap:4,
          height:19,paddingLeft:5,paddingRight:6,borderRadius:5,
          backgroundColor:bg(),
          borderWidth:1,borderColor:props.selected?t().danger:"transparent"
        }}>
          <If when={info().kind==="agent"&&info().harness} else={<Icon name={info().icon} size={11.5} color={info().iconColor}/>}>
            <AgentMark id={info().harness} size={12}/>
          </If>
          <Text style={{
            fontFamily:info().mono?"Menlo":undefined,
            fontSize:info().mono?11:11.5,
            fontWeight:info().mono?500:540,
            lineHeight:14,
            color:info().accent?t().primary:t().ink
          }}>{info().label}</Text>
          <If when={info().sub}>
            <Text style={{fontSize:10.5,fontWeight:440,lineHeight:13,color:t().muted}}>{info().sub}</Text>
          </If>
          <If when={info().tag}>
            <Text style={{fontFamily:"Menlo",fontSize:9,fontWeight:650,lineHeight:12,color:info().iconColor,opacity:0.88}}>{info().tag}</Text>
          </If>
        </View>
      </WhisperTip>
    </View>;
  }
  const chipNode=defineExtension({
    name:"chip",
    node:{group:"inline",inline:true,atom:true,selectable:true,attrs:{token:{default:""}},renderText:"{token}"},
    addNodeView:()=>ChipView
  });
  keyPlugin.captureKeys(["Enter","Mod-Enter","Tab","ArrowUp","ArrowDown","Escape"],key=>{
    if(key==="Mod-Enter"){
      if(keys.onSteer){keys.onSteer();return;}
      keys.onEnter();
      return;
    }
    if(key==="Tab"){
      return keys.onTab?.()?undefined:false;
    }
    if(key==="Enter"){
      if(!readWord(editor)&&editor.isActive("codeBlock")&&editor.can({command:"newlineInCode"})){
        editor.run({command:"newlineInCode"});
        return;
      }
      keys.onEnter();
      return;
    }
    if(key==="ArrowUp")return keys.onArrow(-1)?undefined:false;
    if(key==="ArrowDown")return keys.onArrow(1)?undefined:false;
    if(key==="Escape")return keys.onEscape()?undefined:false;
    return false;
  });
  keyPlugin.capturing=true;
  editor=createRichEditor({
    extensions:[
      defineExtension({name:"composerKeys",priority:1000,addProseMirrorPlugins:()=>[keyPlugin,chips]}),
      chipNode,
      StarterKit.configure({typography:false,trailingNode:false,image:false,link:{autolink:false}})
    ],
    plugins:[
      suggestion({key:"at",char:"@",allowedPrefixes:[" "]}),
      suggestion({key:"hash",char:"#",allowedPrefixes:[" "]}),
      suggestion({key:"skill",char:"$",allowedPrefixes:[" "]}),
      suggestion({key:"slash",char:"/",startOfLine:true}),
      suggestion({key:"remember",char:"&",startOfLine:true})
    ],
    content:c.draft()||undefined,
    format:c.draft()?"markdown":undefined
  });
  cleanup(()=>editor.dispose());
  let writing=false;
  const same=(prev:ComposerWord|null,next:ComposerWord|null)=>
    (prev?.tag||"")===(next?.tag||"")&&(prev?.query||"")===(next?.query||"")&&prev?.start===next?.start&&prev?.end===next?.end;
  const doc=()=>editor.doc as DocNode;
  function read(){return composerSource(doc());}
  let sealing=false;
  function spans(){
    const sel=editor.selection;
    const head=typeof sel.head==="number"?sel.head:0;
    const skip=blocked(editor);
    return {sel,head,rows:chipSpans(doc(),head).filter(range=>!skip.some(item=>range.from<item.to&&item.from<range.to))};
  }
  function seal(){
    if(sealing||editor.composing)return;
    let found:ReturnType<typeof spans>;
    try{found=spans();}catch{return;}
    if(!found.rows.length||found.sel.type!=="text"||typeof found.sel.anchor!=="number"||typeof found.sel.head!=="number")return;
    const rows=found.rows;
    sealing=true;
    try{
      editor.dispatch({
        steps:[...rows].reverse().map(span=>({
          stepType:"replace",from:span.from,to:span.to,
          slice:{content:[{type:"chip",attrs:{token:span.token}}]}
        })),
        selection:{...found.sel,anchor:mapChipPos(found.sel.anchor,rows),head:mapChipPos(found.sel.head,rows)},
        meta:{addToHistory:false}
      });
    }catch{/* the text chip remains */}
    finally{sealing=false;}
  }
  function paint(){
    seal();
    try{
      const {rows}=spans();
      const live=streamingRanges(doc()).filter(range=>!blocked(editor).some(item=>range.from<item.to&&item.from<range.to));
      editor.setDecorations("chips",[
        ...rows.map(range=>({from:range.from,to:range.to,kind:"inline" as const,attrs:{class:chipClass}})),
        ...live.map(range=>({...range,kind:"inline" as const,attrs:{class:streamClass[range.kind]}}))
      ]);
    }catch{/* the document can be mid-update */}
  }
  function publish(){
    paint();
    let next:ComposerWord|null=null;
    try{next=readWord(editor);}catch{next=null;}
    if(!same(token(),next))token.set(next);
  }
  function pull(){
    if(sealing)return;
    let next="";
    try{next=read();}catch{return;}
    publish();
    if(next===c.draft())return;
    writing=true;
    c.draft.set(next);
  }
  effect(()=>{
    const next=c.draft();
    if(writing){writing=false;return;}
    let current="";
    try{current=read();}catch{return;}
    if(current===next){paint();return;}
    queueMicrotask(()=>{
      if(writing||editor.composing||c.draft()!==next)return;
      try{editor.setContent(next,"markdown");}
      catch{try{editor.setContent(next,"text");}catch{return;}}
      paint();
    });
  });
  effect(()=>{editor.setEditable(!c.pending());});
  p.onReady({
    focus:()=>editor.focus(),
    blur:()=>editor.blur(),
    setSelection(){
      editor.focus();
      editor.run(setTextSelection(documentEnd(doc())));
    },
    insertTrigger(sigil){
      editor.focus();
      const current=read();
      if(sigil==="/"||sigil==="&"){
        const lead=sigil==="&"?"& ":"/";
        if(!current){
          editor.run({command:"insertText",text:lead});
        }else if(current.startsWith(sigil)){
          editor.run(setTextSelection(sigil==="&"&&current.startsWith("& ")?3:2));
        }else{
          editor.run(setTextSelection(1));
          editor.run({command:"insertText",text:sigil+" "});
          editor.run(setTextSelection(sigil==="&"?3:2));
        }
      }else{
        const sel=editor.selection;
        let head=sel.type==="text"&&typeof sel.head==="number"?sel.head:-1;
        if(head<1){
          head=documentEnd(doc());
          editor.run(setTextSelection(head));
        }
        const prev=charBefore(doc(),head);
        const prefix=prev&&!/\s/.test(prev)?" ":"";
        editor.run({command:"insertText",text:prefix+sigil});
      }
      publish();
    }
  });
  const placeholder=()=>c.planning()?(c.wf.intent()>0?tr("说说要调整哪些步骤…","Describe steps to adjust…"):tr("描述分工、执行顺序和完成条件…","Describe roles, order, and completion criteria…")):c.multi()?(c.inDiscussion()?tr("补充约束，或向下一位发言者提问…","Add constraints or ask the next speaker…"):c.mode()==="talk"?tr("想一起讨论什么？","What should they discuss together?"):c.latest()?.state==="choice"?tr("继续追问已选实例…","Follow up on the selected answer…"):tr("发送给 "+c.team().length+" 个实例…","Send to "+c.team().length+" agents…")):c.sid()?(tr("发消息给 "+nameOf(c.target())+"…","Message "+nameOf(c.target())+"…")):tr("想从哪里开始？","Where would you like to start?");
  const look=()=>{
    const palette=t();
    const article=markdownStyles();
    const quote={borderLeftWidth:2,borderColor:palette.border,paddingLeft:10,color:palette.muted};
    return {
      content:{paddingLeft:sz(14),paddingRight:sz(14),paddingTop:sz(10),paddingBottom:sz(4)},
      nodes:{
        paragraph:article.paragraph,
        heading:article.heading,
        blockquote:quote,
        codeBlock:{...article.codeBlock,...article.codeBlockCode}
      },
      marks:{
        bold:{fontWeight:600},
        italic:{fontStyle:"italic" as const},
        strike:{textDecorationLine:"line-through" as const},
        code:article.code
      }
    };
  };
  return <RichEditor editor={editor} testID="composer" accessibilityLabel="消息" autoFocus autoCorrect={false}
    placeholder={placeholder()} editable={!c.pending()} pasteMaxSize={4194304}
    styles={look()} style={{minHeight:sz(42),maxHeight:sz(160)}}
    onChange={pull} onSelectionChange={publish}
    onFocus={p.onFocus} onBlur={p.onBlur}
    onCompositionChange={e=>p.onComposition(e.composing)}
    onPasteFiles={e=>{
      const paste=e.paste;
      const files:InputPastedFile[]=paste.files.map(file=>({name:file.name,type:file.mime,size:file.data.byteLength,data:file.data}));
      receiveFiles(c,files,paste.uris,!!paste.tooLarge.length);
    }}/>;
}
