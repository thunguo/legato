import { radii, actionLayout, codeMetrics } from "./design";
import { Button as ActionButton, Input } from "nsh-longbridge";

import {commandMenu,Selector,projectOptions} from "./navigationMenu";
import { View, Text, Scroll, signal, computed, untracked, effect, cleanup, keymap } from "nsh";
import { Editor, type EditorDiagnostic, type EditorSelection, type EditorRef, type EditorCompletionItem } from "nsh/base";
import {type Client,type SourceFile,request,folderName,nameOf} from "./client";
import { buildFileTreeRows, collectAllTreeDirs } from "./fileTree";
import { setCodeSurfaceFocused } from "./shortcuts";
import {tr} from "./i18n/index.ts";
import {onV2Push} from "./v2Bridge";
import { Button, IconButton, Icon, row, theme as t, text, muted } from "./common";

type Props={c:Client};
type Entry={path:string;folder:boolean};
const keyOf=(f:Pick<SourceFile,"root"|"path">)=>JSON.stringify([f.root,f.path]);
const dirty=(f:SourceFile)=>!f.unloaded&&f.value!==f.original;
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
  const listRoot=signal(c.cwd()||""),entries=signal<Entry[]>([]),problem=signal("");
  const treeFilter=signal(""),expanded=signal<Set<string>>(new Set());
  const args=(root:string)=>({session:c.sid(),cwd:c.cwd(),root,_space:c.desk().id});
  const filePaths=computed(()=>entries().filter(e=>!e.folder).map(e=>e.path));
  const allDirs=computed(()=>collectAllTreeDirs(filePaths()));
  const treeRows=computed(()=>buildFileTreeRows(filePaths(),expanded(),treeFilter()));
  const anyExpanded=computed(()=>expanded().size>0);
  let token=0;
  async function list(root:string){
    const n=++token;problem.set("");entries.set([]);listRoot.set(root);
    try{
      const files=await request<Entry[]>("files",{...args(root),path:".",limit:2000});
      if(n===token){
        entries.set(files);
        // Auto-expand top-level directory when there is only 1–2 root folders so the tree feels alive immediately.
        const topDirs=[...new Set(files.filter(f=>!f.folder&&f.path.includes("/")).map(f=>f.path.split("/")[0]!))];
        if(topDirs.length>0&&topDirs.length<=2){
          expanded.set(new Set(topDirs));
        }
      }
    }catch(e){if(n===token)problem.set((e as Error).message)}
  }
  function toggleFolder(path:string){
    expanded.update(prev=>{
      const next=new Set(prev);
      if(next.has(path))next.delete(path);else next.add(path);
      return next;
    });
  }
  function toggleExpandAll(){
    if(anyExpanded())expanded.set(new Set());
    else expanded.set(new Set(allDirs()));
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
    if(old&&!old.unloaded&&!line){c.editKey.set(k);return;}
    void c.act("read",{...args(root),path,version},(value:string)=>{
      if(line)c.editorPositions.delete(k);
      put({root,path,original:value,value,unloaded:false,line,issue});c.editKey.set(k);
    });
  }
  queueMicrotask(()=>void list(c.cwd()||""));
  effect(()=>{
    const where=c.jump();
    if(!where||c.pending())return;
    queueMicrotask(()=>{
      if(c.jump()!==where)return;
      c.jump.set(null);
      open(where.root,where.path,where.line,where.version,where.issue);
    });
  });
  return <View style={{flex:1,minWidth:0}}>
    <If when={tabs().length > 0}>
      <View style={{...row,gap:5,paddingHorizontal:9,height:38,borderBottomWidth:1,borderColor:t().line}}>
        <IconButton id="editor-list" icon="folder_open" label={tr("浏览文件树","Browse File Tree")} action={()=>{const root=file()?.root||listRoot();c.editKey.set("");void list(root)}}/>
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
        <Icon name="folder_open" size={14} color={t().primary}/>
        <Selector id="files-project" plain title={tr("选择项目","Select Project")} label={folderName(listRoot())} options={()=>projectOptions(roots(),listRoot(),path=>{expanded.set(new Set());treeFilter.set("");void list(path)})}/>
        <Text style={muted(11)}>{filePaths().length}</Text>
        <View style={{flex:1}}/>
        <If when={!treeFilter().trim()&&allDirs().length>0}>
          <IconButton
            id="file-tree-expand-all"
            label={anyExpanded()?tr("全部折叠","Collapse All"):tr("全部展开","Expand All")}
            icon="layers"
            size={13.5}
            action={toggleExpandAll}
          />
        </If>
        <IconButton label={tr("刷新文件","Refresh Files")} icon="rotate_ccw" size={14} action={()=>void list(listRoot())}/>
      </View>
      <View style={{...row,gap:6,paddingHorizontal:10,paddingVertical:6,borderBottomWidth:1,borderColor:t().line,alignItems:"center"}}>
        <Icon name="search" size={13} color={t().muted}/>
        <Input
          testID="file-tree-search"
          size="sm"
          cleanable={false}
          variant="unstyled"
          accessibilityLabel={tr("过滤文件","Filter files")}
          placeholder={tr("快速过滤路径…","Filter files by path…")}
          value={treeFilter()}
          onChange={e=>treeFilter.set(e.value)}
          onSubmit={()=>{
            const first=treeRows().find(r=>!r.folder);
            if(first)open(listRoot(),first.path);
          }}
          style={{...text(12.5),flex:1,height:24}}
        />
        <If when={treeFilter()}>
          <IconButton label={tr("清空过滤","Clear Filter")} icon="x" size={12} action={()=>treeFilter.set("")}/>
        </If>
      </View>
      <If when={problem()}><Text style={{...muted(),padding:12}}>{problem()}</Text></If>
      <Scroll style={{flex:1}} contentStyle={{paddingHorizontal:6,paddingVertical:6,gap:1}}>
        <Each of={treeRows()} key={r=>(r.folder?"d:":"f:")+r.path}>{r=>
          <ActionButton
            variant="ghost"
            size="sm"
            testID={"file-"+r().path}
            tooltip={r().path}
            onPress={()=>r().folder?toggleFolder(r().path):open(listRoot(),r().path)}
            style={[
              actionLayout.row,
              {
                ...row,
                height:30,
                gap:6,
                paddingLeft:8+r().depth*14,
                paddingRight:8,
                borderRadius:radii.field,
              },
            ]}
          >
            <If when={r().folder} else={<View style={{width:12}}/>}>
              <Icon name={expanded().has(r().path)?"chevron_down":"chevron_right"} size={11.5} color={t().muted}/>
            </If>
            <Icon name={r().folder?"folder":"files"} size={13.5} color={r().folder?t().primary:t().muted}/>
            <Text style={{...text(12.5,r().folder?540:440,t().ink),fontFamily:r().folder?undefined:"Menlo",flexShrink:1,numberOfLines:1}}>
              {r().name}
            </Text>
            <If when={treeFilter().trim()&&r().parent}>
              <Text style={{...muted(11),fontFamily:"Menlo",flex:1,numberOfLines:1}}>{r().parent}</Text>
            </If>
            <If when={!treeFilter().trim()}><View style={{flex:1}}/></If>
            <If when={r().folder&&r().childCount>0}>
              <Text style={muted(10.5)}>{r().childCount}</Text>
            </If>
          </ActionButton>
        }</Each>
        <If when={!problem()&&treeRows().length===0}>
          <Text style={{...muted(12),padding:12}}>
            {treeFilter().trim()?tr("未找到匹配文件","No matching files"):tr("当前工作区暂无可展示文件","No workspace files found")}
          </Text>
        </If>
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
  const focused=signal(false);
  const setFocused=(on:boolean)=>{
    if(editorFocused===on)return;
    editorFocused=on;
    focused.set(on);
    setCodeSurfaceFocused(on);
  };
  cleanup(()=>{closed=true;setFocused(false)});
  const selection=signal<EditorSelection>({head:at(0),anchor:at(0)});
  const finding=signal(false),query=signal(""),replacement=signal(""),count=signal(0);
  const external=signal<string|null>(null),problem=signal(""),saveConflict=signal(false);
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
    const snap=f();
    const before=snap.original;
    try{
      const disk=await request<string>("read",args());
      if(closed)return;
      if(snap.unloaded){
        p.put({...f(),original:disk,value:disk,unloaded:false});
        external.set(null);saveConflict.set(false);problem.set("");
      }else if(before===f().original){
        external.set(disk===before?null:disk);
        if(disk===before)saveConflict.set(false);
        problem.set("");
      }
    }catch(e){if(!closed)problem.set((e as Error).message)}
    finally{reading=false}
  }
  const stopPush=onV2Push((kind)=>{if(kind==="structural"&&!closed)void verify()});
  cleanup(()=>{closed=true;stopPush()});
  untracked(()=>void verify());
  function save(force=false){
    const source=f();
    if(!dirty(source)&&!force)return;
    saveConflict.set(false);
    problem.set("");
    void request("save",{...args(),before:source.original,text:source.value,force})
      .then(()=>{
        if(closed)return;
        p.put({...source,original:source.value,unloaded:false,line:undefined,issue:undefined});
        external.set(null);
        saveConflict.set(false);
        problem.set("");
      })
      .catch((e:unknown)=>{
        if(closed)return;
        const msg=e instanceof Error?e.message:String(e);
        if(/modified externally|conflict|mtime/i.test(msg)){
          saveConflict.set(true);
          problem.set(tr("磁盘文件已被外部修改，已阻止静默覆盖","File changed externally on disk — prevented silent overwrite"));
          void verify();
        }else{
          problem.set(msg);
          c.error.set(msg);
        }
      });
  }
  effect(()=>{
    if(!focused())return;
    return keymap.bind(
      {"mod+s":()=>{if(!closed&&!c.pending()&&dirty(f()))save(false)}},
      {when:"always",overFocused:true},
    );
  });
  function reloadFromDisk(){
    const disk=external();
    if(disk!==null){
      p.put({...f(),value:disk,original:disk,unloaded:false,line:undefined,issue:undefined});
      external.set(null);saveConflict.set(false);problem.set("");
      return;
    }
    void request<string>("read",args()).then(latest=>{
      if(closed)return;
      p.put({...f(),value:latest,original:latest,unloaded:false,line:undefined,issue:undefined});
      external.set(null);saveConflict.set(false);problem.set("");
    }).catch(e=>{if(!closed)problem.set((e as Error).message)});
  }
  function reload(){
    const disk=external();if(disk===null){reloadFromDisk();return}
    const update=()=>{p.put({...f(),value:disk,original:disk,unloaded:false,line:undefined,issue:undefined});external.set(null);saveConflict.set(false);problem.set("")};
    if(!dirty(f())){update();return}
    const original=f().value;
    head.choose([
      tr("保留草稿","Keep Draft"),
      tr("放弃草稿并从磁盘重载","Discard Draft & Reload from Disk"),
      tr("保留草稿并强制覆盖磁盘","Force Overwrite Disk"),
    ],i=>{
      if(i===0||f().value!==original)return;
      if(i===1)update();
      else save(true);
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
      <If when={dirty(f())}><Button id="editor-save" label={tr("保存 ⌘S","Save ⌘S")} primary disabled={c.pending()||external()!==null||saveConflict()} action={()=>save(false)}/></If>
    </View>
    <If when={external()!==null||saveConflict()||problem()}>
      <View testID="editor-conflict-banner" style={{...row,gap:7,padding:10,backgroundColor:t().fill,borderBottomWidth:1,borderColor:t().line}}>
        <Text style={{...text(12,500,t().warning),flex:1}}>{problem()||tr("磁盘内容已变化，已保留当前编辑","File changed on disk; keeping your edits")}</Text>
        <If when={external()!==null||saveConflict()}>
          <Button id="editor-reload" label={tr("从磁盘重载","Reload from Disk")} action={reload}/>
          <If when={dirty(f())}>
            <Button id="editor-force-save" label={tr("强制覆盖","Force Overwrite")} action={()=>save(true)}/>
          </If>
        </If>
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
      style={{flex:1}} onFocus={()=>{setFocused(true);void verify()}} onBlur={()=>setFocused(false)} onChange={e=>{if(!closed&&f().value!==e.value)p.put({...f(),value:e.value,unloaded:false,issue:undefined,line:undefined})}}/>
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
