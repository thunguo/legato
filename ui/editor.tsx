import { radii, actionLayout, codeMetrics } from "./design";
import { Button as ActionButton, Input } from "nsh-longbridge";

import {commandMenu,Selector,projectOptions} from "./navigationMenu";
import { View, Text, Scroll, signal, computed, untracked, effect, cleanup } from "nsh";
import { Editor, type EditorDiagnostic, type EditorSelection, type EditorRef, type EditorCompletionItem } from "nsh/base";
import {type Client,type SourceFile,request,folderName,nameOf} from "./client";
import { setCodeSurfaceFocused } from "./shortcuts";
import {tr} from "./i18n/index.ts";
import {onV2Push} from "./v2Bridge";
import { Button, IconButton, Icon, row, theme as t, text, muted } from "./common";

type Props={c:Client};
type Entry={path:string;folder:boolean};
const keyOf=(f:Pick<SourceFile,"root"|"path">)=>JSON.stringify([f.root,f.path]);
const dirty=(f:SourceFile)=>f.value!==f.original;
const at=(line:number,column=0)=>({line,column});

export function diagnostics(f:SourceFile):EditorDiagnostic[]{
  const problems:EditorDiagnostic[]=[];
  function add(line:number,column:number,message:string,severity:"error"|"warning"="error"){
    problems.push({range:{start:at(line,column),end:at(line,column+1)},message,severity,source:"Legato"});
  }
  if(f.issue&&f.line&&!dirty(f))add(f.line-1,0,f.issue,"warning");
  if(f.path.toLowerCase().endsWith(".json")){
    try{JSON.parse(f.value)}catch(e){
      const msg=(e as Error).message;
      const offset=Number(msg.match(/position (\d+)/)?.[1]||0);
      const part=f.value.slice(0,offset).split("\n");
      add(Math.max(0,Number(msg.match(/line (\d+)/)?.[1]||part.length)-1),part.at(-1)?.length||0,"JSON · "+msg);
    }
  }
  const lines=f.value.split("\n");
  for(let i=0;i<lines.length&&problems.length<80;i++){
    if(/^(<<<<<<< |=======\s*$|>>>>>>> )/.test(lines[i]))add(i,0,"存在未解决的合并标记");
    else if(/[ \t]+$/.test(lines[i]))add(i,lines[i].trimEnd().length,"行尾空白","warning");
  }
  return problems;
}
export function suggestions(f:SourceFile,query:string):EditorCompletionItem[]{
  const ext=f.path.split(".").at(-1)||"";
  const words=ext==="rs"?"let mut use impl match struct enum trait pub async return Result Option":
    ext==="py"?"def import from return class if else elif for in try except with async await":
    /^(ts|tsx|js|jsx)$/.test(ext)?"const let function return interface type export import from async await class extends default new":"";
  const symbols=[...new Set([...words.split(" "),...(f.value.match(/[A-Za-z_$][\w$]{1,}/g)||[])])];
  return symbols.filter(w=>!!w&&w!==query&&w.toLowerCase().startsWith(query.toLowerCase())).slice(0,100)
    .map(label=>({label,kind:words.split(" ").includes(label)?"keyword":"variable",detail:folderName(f.path)}));
}
export function excerpt(value:string,selection:EditorSelection){
  const {anchor:a,head:b}=selection;
  const [from,to]=(a.line<b.line||a.line===b.line&&a.column<=b.column)?[a,b]:[b,a];
  const lines=value.split("\n");
  const first=from.line,last=to.line;
  if(first===last&&from.column===to.column)return {start:first+1,end:first+1,body:lines[first]||""};
  const selected=lines.slice(first,last+1);
  if(!selected.length)return {start:1,end:1,body:""};
  selected[selected.length-1]=selected[selected.length-1].slice(0,to.column);
  selected[0]=selected[0].slice(from.column);
  return {start:first+1,end:last+(to.column===0?0:1),body:selected.join("\n")};
}

function CloseFile(p:{file:SourceFile;close:(f:SourceFile)=>void}){
  const {choose,Layer,ref}=commandMenu("close-file");
  return <View ref={ref}>
    <IconButton label={"关闭 "+p.file.path} icon="x" size={12} action={()=>{
      const previous=p.file;
      if(!dirty(previous)){p.close(previous);return}
      choose(["保留修改","放弃修改并关闭"],i=>{if(i&&previous.value===p.file.value)p.close(p.file)});
    }}/>
    <Layer/>
  </View>;
}

export function Files(p:Props){
  const {c}=p;
  const roots=computed(()=>c.sid()?c.desk().projects:[c.cwd()||""]);
  const tabs=computed(()=>Object.values(c.editors()).filter(f=>roots().includes(f.root)));
  const file=computed(()=>tabs().find(f=>keyOf(f)===c.editKey()));
  const listRoot=signal(c.cwd()||""),dir=signal("."),entries=signal<Entry[]>([]),problem=signal("");
  const args=(root:string)=>({session:c.sid(),cwd:c.cwd(),root,_space:c.desk().id});
  let token=0;
  async function list(root:string,folder="."){
    const n=++token;problem.set("");entries.set([]);listRoot.set(root);dir.set(folder);
    try{
      const files=await request<Entry[]>("files",{...args(root),path:folder});
      if(n===token)entries.set(files);
    }catch(e){if(n===token)problem.set((e as Error).message)}
  }
  function put(f:SourceFile){c.editors.update(all=>({...all,[keyOf(f)]:f}));}
  function close(f:SourceFile){
    const k=keyOf(f),all={...c.editors()};
    c.editorPositions.delete(k);delete all[k];c.editors.set(all);
    if(c.editKey()===k)c.editKey.set(tabs().length?keyOf(tabs()[0]):"");
  }
  function open(root:string,path:string,line?:number,version?:number,issue?:string){
    const k=keyOf({root,path}),old=c.editors()[k];
    if(line&&old&&dirty(old)){c.error.set("本地有未保存的修改，已保留草稿。请先核对版本再定位。");c.editKey.set(k);return;}
    if(old&&!line){c.editKey.set(k);return;}
    void c.act("read",{...args(root),path,version},(value:string)=>{
      if(line)c.editorPositions.delete(k);
      put({root,path,original:value,value,line,issue});c.editKey.set(k);
    });
  }
  untracked(()=>void list(c.cwd()||""));
  effect(()=>{
    const where=c.jump();
    if(!where||c.pending())return;
    untracked(()=>{c.jump.set(null);open(where.root,where.path,where.line,where.version,where.issue);});
  });
  return <View style={{flex:1,minWidth:0}}>
    <If when={tabs().length > 0}>
      <View style={{...row,gap:5,paddingHorizontal:9,height:38,borderBottomWidth:1,borderColor:t().line}}>
        <IconButton id="editor-list" icon="folder_open" label={tr("浏览文件","Browse Files")} action={()=>{const root=file()?.root||listRoot();c.editKey.set("");void list(root)}}/>
        <Scroll horizontal style={{flex:1,height:29}} contentStyle={{...row,gap:4}}>
          <Each of={tabs()} key={keyOf}>{f=>
            <View style={{...row,borderRadius:radii.inner,paddingLeft:9,backgroundColor:keyOf(f())===c.editKey()?t().faint:t().fill}}>
              <ActionButton variant="ghost" size="sm" tooltip={f().root+"/"+f().path} onPress={()=>c.editKey.set(keyOf(f()))}
        style={[actionLayout.row, {...row,height:27}]}>
                <Text style={{...text(12,500),numberOfLines:1,maxWidth:174}}>{dirty(f())?"● ":""}{roots().length>1?folderName(f().root)+"/":""}{folderName(f().path)}</Text>
              </ActionButton>
              <CloseFile file={f()} close={close}/>
            </View>
          }</Each>
        </Scroll>
      </View>
    </If>
    <If when={!file()}>
      <View style={{...row,paddingHorizontal:12,paddingVertical:8,gap:6,borderBottomWidth:1,borderColor:t().line,alignItems:"center"}}>
        <If when={dir()!=="."}><IconButton label={tr("上一级","Parent Folder")} icon="chevron_left" action={()=>void list(listRoot(),dir().split("/").slice(0,-1).join("/")||".")}/></If>
        <Icon name="folder_open" size={14} color={t().primary}/>
        <Selector id="files-project" plain title={tr("选择项目","Select Project")} label={folderName(listRoot())+(dir()==="."?"":"/"+dir())} options={()=>projectOptions(roots(),listRoot(),path=>void list(path))}/>
        <View style={{flex:1}}/>
        <IconButton label={tr("刷新文件","Refresh Files")} icon="rotate_ccw" size={14} action={()=>void list(listRoot(),dir())}/>
      </View>
      <If when={problem()}><Text style={{...muted(),padding:12}}>{problem()}</Text></If>
      <Scroll style={{flex:1}} contentStyle={{paddingHorizontal:8,paddingVertical:6,gap:1}}>
        <Each of={entries()} key={f=>f.path}>{f=>
          <ActionButton variant="ghost" size="sm" testID={"file-"+f().path} onPress={()=>f().folder?void list(listRoot(),f().path):open(listRoot(),f().path)}
      style={[actionLayout.row, {...row,height:32,gap:8,paddingHorizontal:8,borderRadius:radii.field}]}>
            <Icon name={f().folder?"folder":"files"} size={14} color={f().folder?t().primary:t().muted}/>
            <Text style={{...text(12.5,f().folder?540:440,t().ink),fontFamily:f().folder?undefined:"Menlo",flex:1,numberOfLines:1}}>{folderName(f().path)}</Text>
            <If when={f().folder}><Icon name="chevron_right" size={12} color={t().muted}/></If>
          </ActionButton>
        }</Each>
      </Scroll>
    </If>
    <Each of={file()?[file()!]:[]} key={keyOf}>{f=><BufferView c={c} file={f()} put={put}/>}</Each>
  </View>;
}
function BufferView(p:Props&{file:SourceFile;put:(f:SourceFile)=>void}){
  const {c}=p, f=()=>p.file;
  const head=commandMenu("editor-head"),foot=commandMenu("editor-tools",true);
  const HeadMenu=head.Layer,FootMenu=foot.Layer;
  const args=()=>({session:c.sid(),cwd:c.cwd(),root:f().root,path:f().path,_space:c.desk().id});
  let editor:EditorRef|undefined,closed=false,reading=false,editorFocused=false;
  const setFocused=(on:boolean)=>{
    if(editorFocused===on)return;
    editorFocused=on;
    setCodeSurfaceFocused(on);
  };
  cleanup(()=>{closed=true;setFocused(false)});
  const selection=signal<EditorSelection>({head:at(0),anchor:at(0)});
  const finding=signal(false),query=signal(""),replacement=signal(""),count=signal(0);
  const external=signal<string|null>(null),problem=signal("");
  const report=computed(()=>diagnostics(f()));
  const selected=computed(()=>excerpt(f().value,selection()));
  function goto(line:number){
    const pos=at(line-1);
    editor?.setSelections([{anchor:pos,head:pos}]);editor?.revealPosition(pos,true);
    selection.set({anchor:pos,head:pos});
  }
  const key=keyOf(f());
  const initialLine=computed(()=>f().line);
  effect(()=>{
    const line=initialLine(),saved=c.editorPositions.get(key);
    const id=requestAnimationFrame(()=>{
      if(saved&&c.editorPositions.has(key)){
        editor?.setSelections([{anchor:saved,head:saved}]);editor?.revealPosition(saved,true);
      }else if(line)goto(line);
    });
    return ()=>cancelAnimationFrame(id);
  });
  async function verify(){
    if(closed||reading||c.pending())return;
    reading=true;
    const before=f().original;
    try{
      const disk=await request<string>("read",args());
      if(!closed&&before===f().original){external.set(disk===before?null:disk);problem.set("")}
    }catch(e){if(!closed)problem.set((e as Error).message)}
    finally{reading=false}
  }
  const stopPush=onV2Push((kind)=>{if(kind==="structural"&&!closed)void verify()});
  cleanup(()=>{closed=true;stopPush()});
  untracked(()=>void verify());
  function save(){
    const source=f();
    void c.act("save",{...args(),before:source.original,text:source.value},()=>{p.put({...source,original:source.value,line:undefined,issue:undefined});external.set(null)});
  }
  function reload(){
    const disk=external();if(disk===null)return;
    const update=()=>p.put({...f(),value:disk,original:disk,line:undefined,issue:undefined});
    if(!dirty(f())){update();external.set(null);return}
    const original=f().value;
    head.choose(["保留草稿","放弃草稿并载入磁盘版本","保留草稿，手动合并"],i=>{
      if(i===0||external()!==disk||f().value!==original)return;
      if(i===1)update();else p.put({...f(),original:disk,line:undefined,issue:undefined});
      external.set(null);
    });
  }
  function ide(){
    if(c.pending())return;
    const file=args(),before=f().original,line=selection().head.line+1;
    void request<string[]>("ide",file).then(apps=>{
      if(closed)return;
      if(!apps.length){c.error.set("未检测到 VS Code、Zed 或 JetBrains 编辑器");return}
      const open=(i:number)=>{
        if(closed||dirty(f())||before!==f().original)return;
        void c.act("ide",{...file,app:apps[i],line,before});
      };
      if(apps.length===1)open(0);else if(!closed)head.choose(apps,open);
    }).catch(e=>{if(!closed)c.error.set(e.message)});
  }
  function ask(){
    const range=selected();
    if(!range.body.trim()||range.body.length>200000){c.error.set("请选择一段非空、较短的代码");return}
    const label=folderName(f().root)+"/"+f().path+" · L"+range.start+(range.end!==range.start?"–"+range.end:"")+(dirty(f())?" · 草稿":"");
    const commands=["解释所选代码，说明它的输入和输出。","只审查所选代码，给出问题位置、影响和测试建议。","请给出这一处的最小修改建议及补丁，等待我决定后再写入。"];
    const target=c.target()==="auto"?"auto":nameOf(c.target());
    foot.choose(["解释","审查","生成修改建议"].map(s=>s+" · "+target),i=>c.askLine(commands[i],range.body,label,c.target()));
  }
  return <View style={{flex:1,minHeight:0}}>
    <View ref={head.ref} style={{...row,gap:2,paddingHorizontal:9,height:41}}>
      <HeadMenu/>
      <Text tooltip={f().root+"/"+f().path} style={{...muted(12),flex:1,numberOfLines:1}}>{f().path}</Text>
      <IconButton id="editor-find" icon="search" label={tr("查找和替换","Find & Replace")} size={15} action={()=>finding.update(v=>!v)}/>
      <IconButton icon="paperclip" label={tr("引用此文件","Attach File")} size={15} action={()=>dirty(f())?c.attach(f().path+" · "+tr("草稿","Draft"),f().value):c.pin({kind:"file",session:c.sid(),path:f().path,root:f().root})}/>
      <IconButton id="editor-external" icon="external_link" label={tr("在外部 IDE 打开","Open in External IDE")} size={15} action={()=>dirty(f())?c.error.set(tr("请先保存草稿，再定位外部编辑器","Save changes before opening in external IDE")):ide()}/>
      <If when={dirty(f())}><Button id="editor-save" label={tr("保存","Save")} primary disabled={c.pending()||external()!==null||!!problem()} action={save}/></If>
    </View>
    <If when={external()!==null||problem()}>
      <View style={{...row,gap:7,padding:10,backgroundColor:t().fill}}>
        <Text style={{...text(12,500,t().warning),flex:1}}>{problem()||tr("磁盘内容已变化，已保留当前编辑","File changed on disk; keeping your edits")}</Text>
        <If when={external()!==null}><Button id="editor-reload" label={tr("核对版本","Resolve")} action={reload}/></If>
      </View>
    </If>
    <If when={finding()}>
      <View style={{padding:8,gap:6}}>
        <View style={{...row,gap:4}}>
          <Input accessibilityLabel={tr("查找","Find")} cleanable={false} testID="find-query" autoFocus value={query()} placeholder={tr("查找","Find")} onChange={e=>query.set(e.value)} onSubmit={()=>editor?.run("findNext")} style={{...text(12),padding:7,flex:1,borderRadius:radii.inner,backgroundColor:t().fill}}/>
          <Text style={muted(11)}>{tr(`${count()} 处`,`${count()} match`)}</Text>
          <IconButton icon="arrow_up" label={tr("上一处","Previous")} action={()=>editor?.run("findPrevious")}/>
          <IconButton icon="arrow_down" label={tr("下一处","Next")} action={()=>editor?.run("findNext")}/>
        </View>
        <View style={{...row,gap:4}}>
          <Input accessibilityLabel={tr("替换为","Replace with")} cleanable={false} testID="find-replace" value={replacement()} placeholder={tr("替换为","Replace with")} onChange={e=>replacement.set(e.value)} style={{...text(12),padding:7,flex:1,borderRadius:radii.inner,backgroundColor:t().fill}}/>
          <Button label={tr("替换","Replace")} disabled={!count()} action={()=>editor?.replace(replacement())}/>
          <Button id="replace-all" label={tr("全部替换","Replace All")} disabled={!count()} action={()=>void editor?.replaceAll(replacement())}/>
        </View>
      </View>
    </If>
    <Editor {...codeMetrics} ref={v=>editor=v} testID="code" value={f().value} language={f().path} readOnly={c.pending()}
      lineNumbers folding autoClose autoIndent activeLine indentGuides highlighting completion softWrap
      diagnostics={report()} search={finding()?{query:query()}:null}
      onSearchChange={e=>count.set(e.result.count)} onFindWithSelection={e=>{query.set(e.query);finding.set(true)}}
      onLineNumberPress={e=>goto(e.line+1)}
      onCompletionRequest={e=>editor?.presentCompletions(e.id,suggestions(f(),e.query))}
      onSelectionChange={e=>{if(e.selections[0]){selection.set(e.selections[0]);c.editorPositions.set(key,e.selections[0].head)}}}
      style={{flex:1}} onFocus={()=>{setFocused(true);void verify()}} onBlur={()=>setFocused(false)} onChange={e=>{if(!closed&&f().value!==e.value)p.put({...f(),value:e.value,issue:undefined,line:undefined})}}/>
    <If when={report().length}><ActionButton variant="ghost" size="sm" onPress={()=>foot.choose(report().map(i=>"L"+(i.range.start.line+1)+" · "+i.message),i=>{const entry=report()[i];if(entry)goto(entry.range.start.line+1)})}
      style={[actionLayout.row, {...row,padding:9,gap:6}]}>
      <Icon name="circle_alert" color={t().warning} size={13}/><Text style={{...muted(12),flex:1,numberOfLines:1}}>{report().length} 项 · {report()[0]?.message}</Text>
    </ActionButton></If>
    <View ref={foot.ref} style={{...row,gap:6,padding:9,borderTopWidth:1,borderColor:t().line}}>
      <FootMenu/>
      <Text style={{...muted(12),flex:1}}>{tr(`行 ${selection().head.line+1} · 列 ${selection().head.column+1}`,`Ln ${selection().head.line+1}, Col ${selection().head.column+1}`)}</Text>
      <IconButton label={tr("折叠或展开","Fold / Unfold")} icon="layers" action={()=>foot.choose([tr("折叠当前块","Fold Block"),tr("展开当前块","Unfold Block"),tr("全部折叠","Fold All"),tr("全部展开","Unfold All"),tr("显示补全","Show Completions")],i=>editor?.run((["fold","unfold","foldAll","unfoldAll","showCompletions"] as const)[i]))}/>
      <Button id="line-ai" label={selected().start===selected().end?tr("询问此行","Ask Line"):tr("询问选区","Ask Selection")} icon="sparkles" action={ask}/>
    </View>
  </View>;
}
