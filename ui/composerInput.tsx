import {cleanup, effect, Text, View, type Signal} from "nsh";
import {
  RichEditor, RichEditorPlugin, StarterKit, createRichEditor, defineExtension,
  replaceSuggestion, setTextSelection, suggestion, type RichEditorSession, type RichNodeViewProps
} from "nsh/base";
import type {InputPastedFile} from "nsh-longbridge";
import {receiveFiles} from "./attachments";
import {nameOf, type Client} from "./client";
import {tr} from "./i18n/index.ts";
import {chipSpans, composerSource, documentEnd, mapChipPos, streamingRanges, type ComposerWord, type DocNode} from "./composerText";
import {design, markdownStyles} from "./design";
import {Icon, theme as t} from "./common";
import {parseSeats} from "./workbench";

export type ComposerApi={focus():void;blur():void;setSelection(start:number,end:number):void};
type Keys={onEnter:()=>void;onArrow:(delta:number)=>boolean;onEscape:()=>boolean};

const triggers=[{key:"at",tag:"@"},{key:"hash",tag:"#"},{key:"skill",tag:"$"},{key:"slash",tag:"/"}] as const;
const chipClass="rounded-md border border-border bg-accent px-1.5 font-medium text-foreground";
const streamClass={
  bold:"font-semibold",
  italic:"italic",
  strike:"line-through",
  code:"rounded bg-secondary px-0.5 font-mono text-primary"
} as const;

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
    const value=()=>String(props.node.attrs.token??"");
    const icon=()=>{
      const text=value();
      if(text.startsWith("@")){
        const names=c.agents().map(id=>({id,label:nameOf(id)}));
        return parseSeats(text,names)[0]?.harness||"layers";
      }
      return text.startsWith("#")?"files":"layers";
    };
    return <View style={{flexDirection:"row",alignItems:"center",alignSelf:"center",flexShrink:0,gap:4,marginLeft:1,marginRight:1,paddingLeft:6,paddingRight:8,paddingTop:2,paddingBottom:2,borderRadius:design.radius.tag,backgroundColor:t().faint,borderWidth:1,borderColor:props.selected?t().ring:t().primary+"33"}}>
      <Icon name={icon()} size={13} color={t().primary}/>
      <Text style={{fontSize:13,fontWeight:560,color:t().ink}}>{value()}</Text>
    </View>;
  }
  const chipNode=defineExtension({
    name:"chip",
    node:{group:"inline",inline:true,atom:true,selectable:true,attrs:{token:{default:""}},renderText:"{token}"},
    addNodeView:()=>ChipView
  });
  keyPlugin.captureKeys(["Enter","ArrowUp","ArrowDown","Escape"],key=>{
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
      suggestion({key:"slash",char:"/",startOfLine:true})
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
    }
  });
  const placeholder=()=>c.planning()?(c.wf.intent()>0?tr("说说要调整哪些步骤…","Describe steps to adjust…"):tr("描述分工、执行顺序和完成条件…","Describe roles, order, and completion criteria…")):c.multi()?(c.inDiscussion()?tr("补充约束，或向下一位发言者提问…","Add constraints or ask the next speaker…"):c.mode()==="talk"?tr("想一起讨论什么？","What should they discuss together?"):c.latest()?.state==="choice"?tr("继续追问已选实例…","Follow up on the selected answer…"):tr("发送给 "+c.team().length+" 个实例…","Send to "+c.team().length+" agents…")):c.sid()?(tr("发消息给 "+nameOf(c.target())+"…","Message "+nameOf(c.target())+"…")):tr("想从哪里开始？","Where would you like to start?");
  const look=()=>{
    const palette=t();
    const article=markdownStyles();
    const quote={borderLeftWidth:2,borderColor:palette.border,paddingLeft:10,color:palette.muted};
    return {
      content:{paddingLeft:16,paddingRight:16,paddingTop:13,paddingBottom:6},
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
    styles={look()} class="text-base" style={{minHeight:50,maxHeight:168}}
    onChange={pull} onSelectionChange={publish}
    onFocus={p.onFocus} onBlur={p.onBlur}
    onCompositionChange={e=>p.onComposition(e.composing)}
    onPasteFiles={e=>{
      const paste=e.paste;
      const files:InputPastedFile[]=paste.files.map(file=>({name:file.name,type:file.mime,size:file.data.byteLength,data:file.data}));
      receiveFiles(c,files,paste.uris,!!paste.tooLarge.length);
    }}/>;
}
