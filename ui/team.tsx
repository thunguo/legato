import {Pin} from "./references";
import {View,Text,Scroll,signal,computed,windowSize} from "nsh";
import {Input,TextView,DiffView} from "nsh/base";
import {type Client,type Harness,type Group,type Member,type Instance,nameOf,states,letter,accessName} from "./client";
import {Icon,IconButton,Button,muted,text,theme as t,row,card} from "./common";

type Props={c:Client};
type GroupProps=Props&{g:Group;inbox?:boolean};
const slotName=(m:Member)=>letter(m.slot)+" · "+nameOf(m.prefs.harness);
const modeName={compare:"并行比较",side:"即时分支",talk:"协作讨论"};
const phase={running:"进行中",choice:"等待选择",done:"已完成",dismissed:"已保留",queued:"等待开始",failed:"未完成",paused:"已暂停"};
const clean=(s:string)=>s.replace(/\[LEGATO_(END|NEXT:[A-D])\]\s*$/,"").trim();
const stat=(s:string)=>{const lines=s.split("\n").slice(2);return "+"+lines.filter(l=>l.startsWith("+")).length+"  −"+lines.filter(l=>l.startsWith("-")).length;};

function Link(p:{label:string;action:()=>void;accent?:boolean;id?:string}){
  return <View testID={p.id} role="button" accessibilityLabel={p.label} onPress={()=>p.action()}
    style={{paddingVertical:5,paddingHorizontal:6,borderRadius:7}} hoverStyle={{backgroundColor:t().hover}}>
    <Text style={text(12,500,p.accent?t().blue:t().muted)}>{p.label}</Text>
  </View>;
}
export function TeamBar(p:Props){
  const {c}=p;
  return <View style={{gap:6,paddingHorizontal:3}}>
    <View style={{...row,gap:4,flexWrap:"wrap"}}>
      <Each of={c.team()} key="index">{(m,i)=>
        <View style={{...row,borderRadius:9,height:29,backgroundColor:c.index()===i()?t().faint:t().fill,paddingLeft:8}}
          tooltip={nameOf(m().harness)+" · "+(m().model||"默认模型")+" · "+(m().effort||"默认强度")+" · "+(c.mode()==="talk"?"只读":accessName[m().access])}>
          <View role="button" testID={"instance-"+i()} onPress={()=>c.editInstance(i())} style={{...row,gap:5,height:28}}>
            <Icon name={m().harness} size={15}/>
            <Text style={text(12,550,c.index()===i()?t().blue:t().copy)}>{letter(i())} {nameOf(m().harness)}{c.mode()==="talk"&&i()===0?" · 主持":""}</Text>
          </View>
          <IconButton icon="x" label={"移除实例 "+letter(i())} size={11} action={()=>c.remove(i())}/>
        </View>
      }</Each>
    </View>
    <View style={{...row,gap:3}}>
      <Each of={["compare","talk"] as const}>{m=>
        <Link id={"mode-"+m()} label={modeName[m()]} accent={c.mode()===m()} action={()=>c.mode.set(m())}/>
      }</Each>
      <View style={{flex:1}}/>
      <If when={c.mode()==="talk"&&c.index()>0} else={<Text style={muted(11)}>{c.mode()==="talk"?"只读 · 最多 "+(c.team().length*2+1)+" 次发言":c.cwd()?"独立副本":"独立回答"}</Text>}>
        <Link label={"由 "+letter(c.index())+" 主持"} action={c.host}/>
      </If>
    </View>
  </View>;
}

function Tabs(p:{members:Member[];selected:number;choose:(m:Member)=>void}){
  return <View style={{...row,flexWrap:"wrap",gap:5}}>
    <Each of={p.members} key={m=>m.session}>{m=>
      <View role="button" testID={"candidate-tab-"+m().slot} onPress={()=>p.choose(m())}
        style={{...row,paddingHorizontal:9,height:29,gap:5,borderRadius:8,backgroundColor:p.selected===m().session?t().faint:t().fill}}>
        <Icon name={m().prefs.harness} size={14}/>
        <Text style={text(12,500,p.selected===m().session?t().blue:t().copy)}>{letter(m().slot)} {m().kind==="fuse"?"融合":m().kind==="review"?"审查":nameOf(m().prefs.harness)}</Text>
      </View>
    }</Each>
  </View>;
}

function Answer(p:{body:string}){
  return <TextView markdown={p.body} selectable links="report" options={{html:false,links:false,images:false,preserveLineBreaks:true}}
    codeBlockLanguageLabel codeBlockScrollbar tableScrollbar
    styles={{root:{...text(14,400,t().copy),lineHeight:22},paragraph:{...text(14,400,t().copy),lineHeight:22},
    heading:{...text(15,600),lineHeight:23},code:{fontFamily:"Menlo",fontSize:12,color:t().blue},
    codeBlock:{backgroundColor:t().fill,padding:10,borderRadius:10},codeBlockCode:{...text(12),fontFamily:"Menlo",lineHeight:19}}}/>;
}

function ActionInput(p:{value:string;set:(s:string)=>void;placeholder:string}){
  return <Input testID="round-input" multiline submitBehavior="newline" value={p.value} onChange={e=>p.set(e.value)}
    style={{...text(14),height:60,borderRadius:10,borderWidth:1,borderColor:t().border,padding:10,placeholderColor:t().muted,backgroundColor:t().paper}}
    focusStyle={{borderColor:t().blue}} placeholder={p.placeholder}/>;
}

function Discussion(p:GroupProps){
  const {c}=p;
  const note=signal(""),who=signal(0),inviting=signal(false);
  const active=computed(()=>p.g.members.find(m=>["running","queued","waiting"].includes(m.state)));
  const send=(action:string)=>c.decide(p.g,{action,member:who(),text:note()},()=>note.set(""));
  return <View style={{gap:12}}>
    <Each of={p.g.lines} key="index">{line=>
      <View style={{gap:6,borderLeftWidth:2,borderColor:line().slot===0?t().blue:t().border,paddingLeft:12}}>
        <View style={{...row,gap:6}}>
          <If when={line().harness}><Icon name={line().harness!} size={16}/></If>
          <Text style={text(12,550)}>{line().slot<0?"你的补充":slotName(p.g.members[line().slot])+(line().slot===0?" · 主持":"")}</Text>
        </View>
        <Answer body={clean(line().body)||"讨论结束"}/>
      </View>
    }</Each>
    <If when={active()}>{m=>
      <View style={{gap:6}}>
        <Text style={text(12,500,t().blue)}>{slotName(m())} · {m().state==="waiting"?"等待你的回答":"正在发言…"}</Text>
        <If when={m().reply}><Text style={{...text(14),lineHeight:22}}>{m().reply}</Text></If>
      </View>
    }</If>
    <If when={p.g.state==="running"||p.g.state==="paused"}>
      <View style={{...row,gap:4,flexWrap:"wrap"}}>
        <Text style={muted(12)}>下一位</Text>
        <Each of={p.g.members} key={m=>m.session}>{m=>
          <Link label={letter(m().slot)+" "+nameOf(m().prefs.harness)} action={()=>who.set(m().session)} accent={(who()||p.g.members[0]?.session)===m().session}/>
        }</Each>
        <If when={p.g.members.length<4}><Link label="邀请" action={()=>inviting.update(v=>!v)}/></If>
      </View>
      <If when={inviting()}>
        <View style={{...row,gap:6}}><Each of={c.agents()}>{h=>
          <Button label={nameOf(h())} icon={h()} disabled={!!c.unavailable(h())} action={()=>c.decide(p.g,{action:"invite",prefs:{harness:h(),access:"read",model:"",effort:""}},()=>inviting.set(false))}/>
        }</Each></View>
      </If>
      <If when={p.g.state==="paused"}><Text style={muted(12)}>讨论已暂停。可指定下一位发言者，也可以直接结束。</Text></If>
      <ActionInput placeholder="补充约束或提出异议…" value={note()} set={s=>note.set(s)}/>
      <View style={{...row,gap:7,flexWrap:"wrap"}}>
        <Link label="结束讨论" action={()=>send("end")}/>
        <Link id="pause-talk" label={p.g.state==="paused"?"继续讨论":"暂停讨论"} action={()=>send(p.g.state==="paused"?"resume":"pause")}/>
        <View style={{flex:1}}/>
        <Button primary label="插话" id="intervene" disabled={!note().trim()} action={()=>send("intervene")}/>
      </View>
    </If>
  </View>;
}

import {Mixed} from "./mixed";
function Compare(p:GroupProps){
  const mixing=signal(false);
  const {c}=p;
  const focus=signal(0),accept=signal(0),picked=signal<number[]>([]),detail=signal(0);
  const tool=signal<"fuse"|"review"|"follow"|null>(null),note=signal(""),handler=signal(0);
  const executor=signal<Harness|null>(null),write=signal(false),history=signal(false);
  const project=computed(()=>!!c.data().sessions.find(s=>s.session===p.g.session)?.cwd);
  const synced=()=>!p.inbox&&c.compareId()===p.g.anchor&&c.panel()&&c.tab()==="diff";
  const main=computed(()=>p.g.members.find(m=>m.session===(synced()?c.compareMember():focus()))??
    p.g.members.find(m=>m.session===p.g.picked)??p.g.members.at(-1));
  function selectMember(m:Member){
    focus.set(m.session);
    if(synced())c.compareMember.set(m.session);
  }
  function blocked(m:Member){
    if(!p.g.flow)return "";
    if(m.kind==="review")return "审查意见仅供参考";
    if(p.g.meta.team.some(a=>a.access==="ask")&&!m.patches.length)return "还没有可合入的补丁";
    if(p.g.meta.strict&&!m.checks.some(ch=>ch.turn===m.turn&&ch.check&&ch.ok))return "需通过本次检查才能合入";
    return "";
  }
  const ready=computed(()=>p.g.members.filter(m=>m.state==="done"));
  const sources=computed(()=>ready().filter(m=>picked().includes(m.session)));
  const confirm=computed(()=>p.g.members.find(m=>m.session===accept()));
  const short=computed(()=>p.g.members.length<=2 && (p.inbox||!c.visiblePanel()) &&
    windowSize().width-(c.visibleSide()?244:0)>698 &&
    p.g.members.every(m=>m.reply.length<300&&m.reply.split("\n").length<=7&&!m.reply.includes("```")));
  const action=(op:"fuse"|"review"|"follow")=>{
    tool.set(op);accept.set(0);note.set("");handler.set(0);executor.set(null);write.set(project()&&p.g.members[0]?.prefs.access!=="read");
    picked.set(op==="follow"?[main()!.session]:ready().map(m=>m.session));
  };
  function execute(){
    const m=p.g.members[handler()]||main()!;
    const prefs=executor()?{harness:executor(),model:"",effort:""}:m.prefs;
    const settings={...prefs,access:tool()==="fuse"&&project()&&write()?"ask":"read"};
    c.decide(p.g,{action:tool(),member:tool()==="follow"?sources()[0]?.session:undefined,prefs:settings,sources:sources().map(m=>m.session),text:note()},
      ()=>{if(tool()!=="follow"){
        focus.set(0);if(synced()){c.compareId.set(0);c.panel.set(false);}
      }tool.set(null);note.set("");});
  }
  function choose(m:Member){
    selectMember(m);
    if(m.patches.length){accept.set(m.session);tool.set(null);return;}
    c.decide(p.g,{action:"adopt",member:m.session,turn:m.turn});
  }
  return <View style={{gap:10}}>
    <If when={p.g.lines.some(l=>l.slot<0)}>
      <View style={{...row,gap:6}}>
        <Text style={{...muted(12),flex:1,numberOfLines:2}}>追问 · {p.g.lines.filter(l=>l.slot<0).at(-1)?.body}</Text>
        <Link label={history()?"收起记录":"查看记录"} action={()=>history.set(!history())}/>
      </View>
      <If when={history()}>
        <Each of={p.g.lines} key="index">{l=>
          <View style={{gap:5,paddingLeft:10,borderLeftWidth:2,borderColor:t().border}}>
            <Text style={muted(12)}>{l().slot<0?"你的追问":slotName(p.g.members[l().slot])}</Text>
            <Answer body={l().body}/>
          </View>
        }</Each>
      </If>
    </If>
    <If when={!short()&&main()}><Tabs members={p.g.members} selected={main()!.session} choose={selectMember}/></If>
    <View style={{flexDirection:short()?"row":"column",gap:10}}>
      <Each of={short()?p.g.members:p.g.members.filter(m=>m.session===main()?.session)} key={m=>m.session}>{m=>
        <View style={{...card(),padding:14,gap:9,borderRadius:14,minWidth:0,flex:short()?1:undefined,
          borderColor:p.g.picked===m().session?t().blue:t().border}}>
          <View style={{...row,gap:6}}>
            <Icon name={m().prefs.harness} size={18}/>
            <Text style={{...text(13,580),flex:1,numberOfLines:1}}>{slotName(m())}</Text>
            <Text style={text(11,500,p.g.picked===m().session?t().green:t().muted)}>{p.g.picked===m().session?"已采纳":m().state==="idle"?"待开始":states[m().state as keyof typeof states]}</Text>
          </View>
          <If when={m().prefs.model||m().prefs.effort||m().kind!=="original"}>
            <Text style={{...muted(11),numberOfLines:1}}>{[m().kind==="fuse"?"融合方案":m().kind==="review"?"交叉审查":"",m().prefs.model,m().prefs.effort].filter(Boolean).join(" · ")}</Text>
          </If>
          <If when={m().reply}><Answer body={m().reply}/></If>
          <If when={m().error}><Text style={text(12,400,t().orange)}>{m().error}</Text></If>
          <If when={m().state!=="done"&&m().activity}><Text style={muted(12)}>{m().activity}</Text></If>
          <If when={p.g.state==="running"&&["waiting","running","queued"].includes(m().state)}>
            <Link label={"停止 "+letter(m().slot)} action={()=>void c.act("cancel",{id:m().turn})}/>
          </If>
          <If when={m().state==="waiting"}><Link label="前往收件箱" accent action={()=>c.go("inbox")}/></If>
          <If when={m().checks.length}>
            <Each of={m().checks}>{check=>
              <View style={{gap:4}}>
                <Text style={text(12,500,check().ok?t().green:t().orange)}>{check().label} · {check().ok?"通过":"未通过"}</Text>
                <If when={p.g.flow&&check().body}><Answer body={check().body}/></If>
              </View>
            }</Each>
          </If>
          <If when={m().patches.length}>
            <View role="button" testID={"round-diff-"+m().slot} style={{...row,gap:5,paddingVertical:5}} onPress={()=>{
              if(p.inbox)detail.set(detail()===m().session?0:m().session);else {focus.set(m().session);c.compareFiles(p.g,m());}
            }}>
              <Icon name="file_diff" size={14} color={t().blue}/>
              <Text style={text(12,500,t().blue)}>{m().patches.length} 个文件 · 查看变更</Text>
              <Icon name="chevron_right" color={t().blue} size={12}/>
            </View>
            <If when={detail()===m().session}><InlineDiff m={m()}/></If>
          </If>
          <If when={m().state==="done"}>
            <View style={{...row,marginTop:"auto",gap:4,flexWrap:"wrap"}}>
              <If when={p.g.state==="choice"}>
              <If when={blocked(m())} else={<Button id={"adopt-"+m().slot} label={m().patches.length?"采纳并合入…":"采用此回答"} action={()=>choose(m())}/>}>
                <Text style={muted(12)}>{blocked(m())}</Text>
              </If>
              <Link label="追问" action={()=>{selectMember(m());action("follow")}}/>
              </If>
              <If when={!p.inbox&&!!m().reply}>
                <Pin c={c} label="引用" source={{kind:"result",session:c.sid(),id:m().turn}}/>
              </If>
            </View>
          </If>
        </View>
      }</Each>
    </View>
    <If when={p.g.meta.mix?.length}><Text style={muted(12)}>已组合 · {p.g.meta.mix?.join(" / ")}</Text></If>
    <If when={p.g.state==="choice"}>
      <View style={{...row,gap:5,flexWrap:"wrap"}}>
        <If when={!p.g.meta.strict&&ready().some(m=>m.patches.length>0)}><Button label="组合变更" id="mix-open" action={()=>{mixing.update(v=>!v);accept.set(0);tool.set(null)}}/></If>
        <If when={ready().length>=2}><Button label="融合方案" id="fusion" action={()=>action("fuse")}/></If>
        <Button label="交叉审查" id="cross-review" action={()=>action("review")}/>
        <View style={{flex:1}}/>
        <Link label="暂不采纳" action={()=>c.decide(p.g,{action:"dismiss"})}/>
      </View>
      <If when={mixing()&&!confirm()&&!tool()}><Mixed c={c} g={p.g} close={()=>mixing.set(false)}/></If>
      <If when={confirm()}>{m=>
        <View style={{...card(),gap:10}}>
          <Text style={text(14,550)}>合入 {letter(m().slot)} 的 {m().patches.length} 个文件</Text>
          <Text style={muted(12)}>{p.g.cwd}</Text>
          <InlineDiff m={m()}/>
          <Text style={muted(12)}>仅合入以上补丁。文件已改变时会停止合入。</Text>
          <View style={{...row,gap:7,justifyContent:"flex-end"}}>
            <Button label="取消" action={()=>accept.set(0)}/>
            <Button primary id="confirm-merge" label="确认合入" disabled={c.pending()} action={()=>c.decide(p.g,{action:"adopt",member:m().session,turn:m().turn,merge:true})}/>
          </View>
        </View>
      }</If>
      <If when={tool()}>
        <View style={{...card(),gap:10}}>
          <View style={{...row,gap:6,flexWrap:"wrap"}}>
            <Text style={muted(12)}>{tool()==="follow"?"追问对象":"选择材料"}</Text>
            <Each of={ready()} key={m=>m.session}>{m=>
              <View role="button" onPress={()=>picked.update(a=>tool()==="follow"?[m().session]:a.includes(m().session)?a.filter(s=>s!==m().session):[...a,m().session])}
                style={{...row,gap:5,padding:6,borderRadius:7,backgroundColor:picked().includes(m().session)?t().faint:t().fill}}>
                <If when={picked().includes(m().session)}><Icon name="check" size={13} color={t().blue}/></If>
                <Text style={text(12,500)}>{letter(m().slot)}</Text>
              </View>
            }</Each>
          </View>
          <If when={tool()!=="follow"}>
            <Text style={muted(12)}>执行配置 · {tool()==="review"||!write()?"只读":"写入前询问"}</Text>
            <Tabs members={p.g.members} selected={executor()?0:p.g.members[handler()]?.session} choose={m=>{handler.set(m.slot);executor.set(null)}}/>
            <View style={{...row,flexWrap:"wrap",gap:3}}>
              <Each of={c.agents()}>{h=>
                <If when={!c.unavailable(h())}><Link label={nameOf(h())+" 默认"} accent={executor()===h()} action={()=>executor.set(h())}/></If>
              }</Each>
              <If when={tool()==="fuse"&&project()}>
                <Link label={write()?"改为只读":"允许申请写入"} action={()=>write.set(!write())}/>
              </If>
            </View>
          </If>
          <ActionInput value={note()} set={s=>note.set(s)} placeholder={tool()==="follow"?"想继续问它什么？":tool()==="fuse"?"例如，采用 A 的架构和 B 的测试，在新副本中实现…":"说明需要特别关注的问题…"}/>
          <View style={{...row,gap:7,justifyContent:"flex-end"}}>
            <Button label="取消" action={()=>tool.set(null)}/>
            <Button primary id="run-extra" disabled={c.pending()||sources().length<(tool()==="fuse"?2:1)||(tool()==="follow"&&!note().trim())}
              label={tool()==="fuse"?"生成新候选":tool()==="review"?"开始审查":"发送追问"} action={execute}/>
          </View>
        </View>
      </If>
    </If>
  </View>;
}
function InlineDiff(p:{m:Member}){
  return <Each of={p.m.patches} key={d=>d.path}>{d=>
    <View style={{gap:5}}><Text style={muted(12)}>{d().path}　{stat(d().patch)}</Text>
      <DiffView patch={d().patch} language={d().path} fontSize={12} layout="unified" softWrap lineNumbers style={{height:Math.min(235,Math.max(86,d().patch.split("\n").length*19))}}/>
    </View>
  }</Each>;
}

export function RoundView(p:GroupProps){
  const {c}=p;
  return <View testID={"round-"+p.g.anchor} style={{gap:12}}>
    <If when={p.inbox}>
      <View style={{...row,gap:8}}>
        <Text style={{...text(14,600),flex:1,numberOfLines:1}}>{p.g.title}</Text>
        <Link label="查看会话" accent action={()=>c.switchTo(p.g.session)}/>
      </View>
      <Text style={{...text(14),lineHeight:21,numberOfLines:4}}>{p.g.prompt}</Text>
    </If>
    <View style={{...row,gap:7}}>
      <Icon name={p.g.mode==="talk"?"circle_help":"activity"} size={15} color={t().blue}/>
      <Text style={text(13,550)}>{modeName[p.g.mode]}</Text>
      <Text style={muted(12)}>{phase[p.g.state]}{p.g.mode==="talk"?" · "+p.g.meta.steps+"/"+p.g.meta.limit+" 次发言":""}</Text>
      <View style={{flex:1}}/>
      <If when={p.g.state==="queued"||(p.g.mode!=="talk"&&p.g.state==="running")}>
        <Link label="停止本组" action={()=>c.decide(p.g,{action:"dismiss"})}/>
      </If>
    </View>
    <If when={p.g.problem}><Text style={text(13,450,t().orange)}>{p.g.problem}</Text></If>
    <If when={p.g.members.length&&p.g.mode==="talk"}><Discussion c={c} g={p.g}/></If>
    <If when={p.g.members.length&&p.g.mode!=="talk"}><Compare c={c} g={p.g} inbox={p.inbox}/></If>
  </View>;
}

export function ComparisonPanel(p:{c:Client;g:Group}){
  const {c}=p;
  const file=signal(""),which=computed(()=>p.g.members.find(m=>m.session===c.compareMember())??p.g.members[0]);
  const diff=computed(()=>which()?.patches.find(d=>d.path===file())??which()?.patches[0]);
  return <View style={{flex:1,gap:9,paddingTop:12}}>
    <View style={{...row,marginHorizontal:12}}>
      <Text style={{...text(13,550),flex:1}}>候选变更 · 同一快照</Text>
      <Link label="已合入的变更" action={()=>c.compareId.set(0)}/>
    </View>
    <View style={{paddingHorizontal:12}}><Tabs members={p.g.members} selected={which().session} choose={m=>c.compareMember.set(m.session)}/></View>
    <Scroll style={{maxHeight:130,flexShrink:0}} contentStyle={{paddingHorizontal:10,gap:3}}>
      <Each of={which().patches} key={d=>d.path}>{d=>
        <View role="button" onPress={()=>file.set(d().path)} style={{...row,borderRadius:7,padding:9,backgroundColor:d().path===diff()?.path?t().fill:"transparent"}}>
          <Text style={{...text(12,500),flex:1,numberOfLines:1}}>{d().path}</Text>
          <Text style={text(11,550,t().green)}>{stat(d().patch)}</Text>
        </View>
      }</Each>
    </Scroll>
    <If when={diff()} else={<Text style={{...muted(13),padding:15}}>这份候选没有文件修改。</Text>}>{d=>
      <DiffView patch={d().patch} language={d().path} fontFamily="Menlo" fontSize={12} lineHeight={21} layout="unified" lineNumbers softWrap style={{flex:1}}/>
    }</If>
    <View style={{paddingHorizontal:14,paddingBottom:16}}>
      <Text style={muted(12)}>{p.g.picked===which().session?"已采纳此方案":"独立副本 · 未写入项目"}</Text>
    </View>
  </View>;
}
