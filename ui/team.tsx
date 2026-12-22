import { Card, Button as ActionButton, Textarea } from "nsh-longbridge";
import { actionLayout, markdownOptions, markdownStyles, codeMetrics, diffStyles } from "./design";

import { formField, QuietButton as Link } from "./formControls";
import {Identity} from "./patterns";
import {Evidence,FailureDetail} from "./executionView";
import {commandRetries,progressLabel} from "./execution";
import {Segments} from "./controls";
import {Pin} from "./references";
import { View, Text, Scroll, signal, computed, windowSize } from "nsh";
import { TextView, DiffView } from "nsh/base";
import {type Client,type Harness,type Group,type Member,nameOf,states,letter} from "./client";
import { Icon, Button, muted, text, theme as t, row } from "./common";

type Props={c:Client};
type GroupProps=Props&{g:Group;inbox?:boolean};
const slotName=(m:Member)=>letter(m.slot)+" · "+nameOf(m.prefs.harness);
const modeName={compare:"并行比较",side:"即时分支",talk:"协作讨论"};
const phase={get interrupted(){return states.interrupted},running:"进行中",choice:"等待选择",done:"已完成",dismissed:"已保留",queued:"等待开始",failed:"未完成",paused:"已暂停"};
const clean=(s:string)=>s.replace(/\[LEGATO_(END|NEXT:[A-D])\]\s*$/,"").trim();
const stat=(s:string)=>{const lines=s.split("\n").slice(2);return "+"+lines.filter(l=>l.startsWith("+")).length+"  −"+lines.filter(l=>l.startsWith("-")).length;};

function Tabs(p:{anchor:number;prefix?:string;members:Member[];selected:number;choose:(m:Member)=>void}){
  const prefix=()=>p.prefix||"candidate-tab-";
  return <Segments id={prefix()+p.anchor} label="查看候选回答" tabs compact
    options={p.members.map(m=>letter(m.slot)+" · "+(m.kind==="fuse"?"融合":m.kind==="review"?"审查":nameOf(m.prefs.harness)))}
    selected={p.members.findIndex(m=>m.session===p.selected)} testId={i=>prefix()+p.members[i].slot}
    change={i=>{if(p.members[i])p.choose(p.members[i])}}/>;
}

export function Answer(p:{body:string;streaming?:boolean}){
  return <TextView markdown={p.body} selectable links="report" options={markdownOptions(!!p.streaming)}
    codeBlockLanguageLabel codeBlockScrollbar tableScrollbar
    styles={markdownStyles(true)}/>;
}

function ActionInput(p:{value:string;set:(s:string)=>void;placeholder:string}){
  return <Textarea accessibilityLabel={p.placeholder} testID="round-input" submitBehavior="newline" value={p.value} onChange={e=>p.set(e.value)}
    style={formField(60,true)}
    placeholder={p.placeholder}/>;
}

function Discussion(p:GroupProps){
  const {c}=p;
  const note=signal(""),inviting=signal(false);
  const primary=computed(()=>!p.inbox&&c.inDiscussion()&&p.g.anchor===c.latest()?.anchor);
  const active=computed(()=>p.g.members.find(m=>["running","queued","waiting"].includes(m.state)));
  const send=(action:string)=>c.decide(p.g,{action,member:c.speaker(p.g)?.session||0,text:action==="intervene"?note():""},()=>{
    if(action==="intervene")note.set("");
    if(action!=="pause")c.chooseSpeaker(p.g,0);
  });
  return <View style={{gap:12}}>
    <Each of={p.g.lines} key="index">{line=>
      <View style={{gap:6,borderLeftWidth:2,borderColor:line().slot===0?t().primary:t().border,paddingLeft:12}}>
        <View style={{...row,gap:6}}>
          <If when={line().harness}><Icon name={line().harness!} size={16}/></If>
          <Text style={text(12,550)}>{line().slot<0?"你的补充":slotName(p.g.members[line().slot])+(line().slot===0?" · 主持":"")}</Text>
        </View>
        <Answer body={clean(line().body)||"讨论结束"}/>
      </View>
    }</Each>
    <If when={active()}>{m=>
      <View style={{gap:6,borderLeftWidth:2,borderColor:t().primary,paddingLeft:12}}>
        <View style={{...row,gap:6}}>
          <Icon name={m().prefs.harness} size={16}/>
          <Text style={text(12,550)}>{slotName(m())} · {m().state==="waiting"?"等待你的回答":"正在发言…"}</Text>
        </View>
        <If when={clean(m().reply)}><Answer body={clean(m().reply)} streaming/></If>
      </View>
    }</If>
    <If when={p.g.state==="running"||p.g.state==="paused"}>
      <View style={{...row,gap:4,flexWrap:"wrap"}}>
        <Text style={muted(12)}>下一位</Text>
        <Each of={p.g.members} key={m=>m.session}>{m=>
          <Link compact id={"speaker-"+m().slot} label={letter(m().slot)+" "+nameOf(m().prefs.harness)} action={()=>c.chooseSpeaker(p.g,m().session)} accent={c.speaker(p.g)?.session===m().session}/>
        }</Each>
        <If when={p.g.members.length<4}><Link compact label="邀请" action={()=>inviting.update(v=>!v)}/></If>
      </View>
      <If when={inviting()}>
        <View style={{...row,gap:6}}><Each of={c.agents()}>{h=>
          <Button label={nameOf(h())} icon={h()} disabled={!!c.unavailable(h())} action={()=>c.decide(p.g,{action:"invite",prefs:{harness:h(),access:"read",model:"",effort:""}},()=>inviting.set(false))}/>
        }</Each></View>
      </If>
      <If when={p.g.state==="paused"}><Text style={muted(12)}>讨论已暂停。可指定下一位发言者，也可以直接结束。</Text></If>
      <If when={!primary()}><ActionInput placeholder="补充约束或提出异议…" value={note()} set={s=>note.set(s)}/></If>
      <View style={{...row,gap:7,flexWrap:"wrap"}}>
        <Link compact label="结束讨论" action={()=>send("end")}/>
        <Link compact id="pause-talk" label={p.g.state==="paused"?"继续讨论":"暂停讨论"} action={()=>send(p.g.state==="paused"?"resume":"pause")}/>
        <View style={{flex:1}}/>
        <If when={!primary()}><Button primary label="插话" id="intervene" disabled={!note().trim()} action={()=>send("intervene")}/></If>
      </View>
    </If>
  </View>;
}

import {Mixed} from "./mixed";
function Compare(p:GroupProps){
  const mixing=signal(false);
  const {c}=p;
  const accept=signal(0),picked=signal<number[]>([]),detail=signal(0);
  const tool=signal<"fuse"|"review"|"invite"|"follow"|null>(null),note=signal(""),handler=signal(0);
  const executor=signal<Harness|null>(null),write=signal(false),history=signal(false);
  const project=computed(()=>!!c.data().sessions.find(s=>s.session===p.g.session)?.cwd);
  const synced=()=>!p.inbox&&c.compareId()===p.g.anchor&&c.panel()&&c.tab()==="diff";
  const main=computed(()=>p.g.members.find(m=>m.session===(synced()?c.compareMember():c.selectedAnswers()[p.g.anchor]))??
    p.g.members.find(m=>m.session===p.g.picked)??p.g.members.at(-1));
  function selectMember(m:Member){
    c.selectAnswer(p.g,m.session);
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
    windowSize().width-(c.visibleSide()?244:0)>(p.inbox?952:698) &&
    p.g.members.every(m=>m.reply.length<300&&m.reply.split("\n").length<=7&&!m.reply.includes("```")));
  const action=(op:"fuse"|"review"|"invite"|"follow")=>{
    tool.set(op);accept.set(0);note.set("");handler.set(0);executor.set(null);write.set(project()&&p.g.members[0]?.prefs.access!=="read");
    picked.set(op==="follow"?[main()!.session]:ready().map(m=>m.session));
  };
  function execute(){
    const m=p.g.members[handler()]||main()!;
    const prefs=executor()?{harness:executor(),model:"",effort:""}:m.prefs;
    const settings={...prefs,access:tool()==="fuse"&&project()&&write()?"ask":"read"};
    c.decide(p.g,{action:tool(),member:tool()==="follow"?sources()[0]?.session:undefined,prefs:settings,sources:sources().map(m=>m.session),text:note()},
      ()=>{if(tool()!=="follow"){
        c.selectAnswer(p.g,0);if(synced()){c.compareId.set(0);c.panel.set(false);}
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
        <Link compact label={history()?"收起记录":"查看记录"} action={()=>history.set(!history())}/>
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
    <If when={!short()&&main()}><Tabs anchor={p.g.anchor} members={p.g.members} selected={main()!.session} choose={selectMember}/></If>
    <View style={{flexDirection:short()?"row":"column",gap:10}}>
      <Each of={short()?p.g.members:p.g.members.filter(m=>m.session===main()?.session)} key={m=>m.session}>{m=>{
        const retried=computed(()=>commandRetries(m().checks,m().state==="done"));
        return <Card style={{padding:16,gap:8,minWidth:0,flex:short()?1:undefined,
          borderColor:p.g.picked===m().session?t().primary:t().border}}>
          <Identity icon={m().prefs.harness} title={slotName(m())} accepted={p.g.picked===m().session}
            state={m().state} label={p.g.picked===m().session?"已采纳":m().state==="idle"?"待开始":states[m().state as keyof typeof states]}/>
          <If when={m().prefs.model||m().prefs.effort||m().kind!=="original"}>
            <Text style={{...muted(11),numberOfLines:1}}>{[m().kind==="fuse"?"融合方案":m().kind==="review"?"交叉审查":m().kind==="guest"?"受邀回答":"",m().prefs.model,m().prefs.effort].filter(Boolean).join(" · ")}</Text>
          </If>
          <If when={m().reply}><Answer body={m().reply} streaming={["running","queued","waiting","blocked"].includes(m().state)}/></If>
          <If when={m().error}><FailureDetail error={m().error||""}/></If>
          <If when={m().state==="running"&&m().activity}><Evidence label={m().activity||""} summary={progressLabel(m().activity||"")}/></If>
          <If when={p.g.state==="running"&&["waiting","running","queued"].includes(m().state)}>
            <Link compact label={"停止 "+letter(m().slot)} action={()=>void c.act("cancel",{id:m().turn})}/>
          </If>
          <If when={m().state==="waiting"}><Link compact label="前往收件箱" accent action={()=>c.openInbox({turn:m().turn})}/></If>
          <If when={m().checks.length}>
            <Each of={m().checks} key="index">{(check,i)=>
              <Evidence id={"candidate-check-"+m().slot+"-"+i()} label={check().label} body={check().body} retried={retried().has(i())} ok={!!check().ok} status={check().ok?"通过":"未通过"}/>
            }</Each>
          </If>
          <If when={m().patches.length}>
            <ActionButton variant="ghost" size="sm" testID={"round-diff-"+m().slot} onPress={()=>{
              if(p.inbox)detail.set(detail()===m().session?0:m().session);else {c.compareFiles(p.g,m());}
            }}
      style={[actionLayout.row, {...row,gap:5,padding:5}]}>
              <Icon name="file_diff" size={14} color={t().primary}/>
              <Text style={text(12,500,t().primary)}>{m().patches.length} 个文件 · 查看变更</Text>
              <Icon name="chevron_right" color={t().primary} size={12}/>
            </ActionButton>
            <If when={detail()===m().session}><InlineDiff m={m()}/></If>
          </If>
          <If when={m().state==="done"}>
            <View style={{...row,marginTop:"auto",gap:4,flexWrap:"wrap"}}>
              <If when={p.g.state==="choice"}>
              <If when={blocked(m())} else={<Button id={"adopt-"+m().slot} label={m().patches.length?"采纳并合入…":"采用此回答"} action={()=>choose(m())}/>}>
                <Text style={muted(12)}>{blocked(m())}</Text>
              </If>
              <Link compact label="追问" action={()=>{selectMember(m());action("follow")}}/>
              </If>
              <If when={!p.inbox&&!!m().reply}>
                <Pin c={c} label="引用" source={{kind:"result",session:c.sid(),id:m().turn}}/>
              </If>
            </View>
          </If>
        </Card>
      }}</Each>
    </View>
    <If when={p.g.meta.mix?.length}><Text style={muted(12)}>已组合 · {p.g.meta.mix?.join(" / ")}</Text></If>
    <If when={p.g.state==="choice"}>
      <View style={{...row,gap:5,flexWrap:"wrap"}}>
        <If when={!p.g.meta.strict&&ready().some(m=>m.patches.length>0)}><Button label="组合变更" id="mix-open" action={()=>{mixing.update(v=>!v);accept.set(0);tool.set(null)}}/></If>
        <If when={ready().length>=2}><Button label="融合方案" id="fusion" action={()=>action("fuse")}/></If>
        <Button label="交叉审查" id="cross-review" action={()=>action("review")}/>
        <View style={{flex:1}}/>
        <If when={p.g.mode==="compare"&&!p.g.flow&&!p.g.meta.flow&&p.g.members.length<12}><Link compact id="invite-answer" label="邀请回答…" action={()=>action("invite")}/></If>
        <If when={p.g.mode!=="compare"||c.data().decisions.some(g=>g.anchor===p.g.anchor)}>
          <Link compact label="结束且不采纳" action={()=>c.decide(p.g,{action:"dismiss"})}/>
        </If>
      </View>
      <If when={mixing()&&!confirm()&&!tool()}><Mixed c={c} g={p.g} close={()=>mixing.set(false)}/></If>
      <If when={confirm()}>{m=>
        <Card style={{padding:16,gap:10}}>
          <Text style={text(14,550)}>合入 {letter(m().slot)} 的 {m().patches.length} 个文件</Text>
          <Text style={muted(12)}>{p.g.cwd}</Text>
          <InlineDiff m={m()}/>
          <Text style={muted(12)}>仅合入以上补丁。文件已改变时会停止合入。</Text>
          <View style={{...row,gap:7,justifyContent:"flex-end"}}>
            <Button label="取消" action={()=>accept.set(0)}/>
            <Button primary id="confirm-merge" label="确认合入" disabled={c.pending()} action={()=>c.decide(p.g,{action:"adopt",member:m().session,turn:m().turn,merge:true})}/>
          </View>
        </Card>
      }</If>
      <If when={tool()}>
        <Card style={{padding:16,gap:10}}>
          <View style={{...row,gap:6,flexWrap:"wrap"}}>
            <Text style={muted(12)}>{tool()==="follow"?"追问对象":tool()==="invite"?"勾选随原问题转交的回答、变更与检查结果":"选择材料"}</Text>
            <Each of={ready()} key={m=>m.session}>{m=>
              <ActionButton variant="ghost" size="sm" onPress={()=>picked.update(a=>tool()==="follow"?[m().session]:a.includes(m().session)?a.filter(s=>s!==m().session):[...a,m().session])} selected={picked().includes(m().session)}
      style={[actionLayout.row, {...row,gap:5,padding:6,backgroundColor:picked().includes(m().session)?t().faint:t().fill}]}>
                <If when={picked().includes(m().session)}><Icon name="check" size={13} color={t().primary}/></If>
                <Text style={text(12,500)}>{slotName(m())}</Text>
              </ActionButton>
            }</Each>
          </View>
          <If when={tool()!=="follow"}>
            <Text style={muted(12)}>{tool()==="invite"?"邀请谁":"执行配置"} · {tool()!=="fuse"||!write()?"只读":"写入前询问"}</Text>
            <If when={tool()!=="invite"}><Tabs anchor={p.g.anchor} prefix="executor-tab-" members={p.g.members} selected={executor()?0:p.g.members[handler()]?.session} choose={m=>{handler.set(m.slot);executor.set(null)}}/></If>
            <View style={{...row,flexWrap:"wrap",gap:3}}>
              <Each of={c.agents()}>{h=>
                <If when={!c.unavailable(h())}><Link compact id={"extra-"+h()} label={nameOf(h())+(tool()==="invite"?"":" 默认")} accent={executor()===h()} action={()=>executor.set(h())}/></If>
              }</Each>
              <If when={tool()==="fuse"&&project()}>
                <Link compact label={write()?"改为只读":"允许申请写入"} action={()=>write.set(!write())}/>
              </If>
            </View>
          </If>
          <ActionInput value={note()} set={s=>note.set(s)} placeholder={tool()==="follow"?"想继续问它什么？":tool()==="invite"?"补充问题，留空会请它独立回答原问题…":tool()==="fuse"?"例如，采用 A 的架构和 B 的测试，在新副本中实现…":"说明需要特别关注的问题…"}/>
          <View style={{...row,gap:7,justifyContent:"flex-end"}}>
            <Button label="取消" action={()=>tool.set(null)}/>
            <Button primary id="run-extra" disabled={c.pending()||(tool()==="invite"&&!executor())||sources().length<(tool()==="fuse"?2:1)||(tool()==="follow"&&!note().trim())}
              label={tool()==="fuse"?"生成新候选":tool()==="review"?"开始审查":tool()==="invite"?"邀请回答":"发送追问"} action={execute}/>
          </View>
        </Card>
      </If>
    </If>
  </View>;
}
function InlineDiff(p:{m:Member}){
  return <Each of={p.m.patches} key={d=>d.path}>{d=>
    <View style={{gap:5}}><Text style={muted(12)}>{d().path}　{stat(d().patch)}</Text>
      <DiffView {...codeMetrics} styles={diffStyles()} patch={d().patch} language={d().path} layout="unified" softWrap lineNumbers style={{height:Math.min(235,Math.max(86,d().patch.split("\n").length*19))}}/>
    </View>
  }</Each>;
}

export function RoundView(p:GroupProps){
  const {c}=p;
  return <View testID={"round-"+p.g.anchor} style={{gap:12}}>
    <If when={p.inbox}>
      <View style={{...row,gap:8}}>
        <Text style={{...text(14,600),flex:1,numberOfLines:1}}>{p.g.title}</Text>
        <Link compact label="查看会话" accent action={()=>c.switchTo(p.g.session)}/>
      </View>
      <Text style={{...text(14),lineHeight:21,numberOfLines:4}}>{p.g.prompt}</Text>
    </If>
    <View style={{...row,gap:7}}>
      <Icon name={p.g.mode==="talk"?"circle_help":"activity"} size={15} color={t().primary}/>
      <Text style={text(13,550)}>{modeName[p.g.mode]}</Text>
      <Text style={muted(12)}>{p.g.mode==="compare"&&p.g.state==="choice"&&!c.data().decisions.some(g=>g.anchor===p.g.anchor)?"可继续提问 · 采纳后带入主线":phase[p.g.state]}{p.g.mode==="talk"?" · "+p.g.meta.steps+"/"+p.g.meta.limit+" 次发言":""}</Text>
      <View style={{flex:1}}/>
      <If when={p.g.state==="queued"||(p.g.mode!=="talk"&&p.g.state==="running")}>
        <Link compact label="停止本组" action={()=>c.decide(p.g,{action:"dismiss"})}/>
      </If>
    </View>
    <If when={p.g.problem}><Text style={text(13,450,t().warning)}>{p.g.problem}</Text></If>
    <If when={p.g.members.length&&p.g.mode==="talk"}><Discussion c={c} g={p.g} inbox={p.inbox}/></If>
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
      <Link compact label="已合入的变更" action={()=>c.compareId.set(0)}/>
    </View>
    <View style={{paddingHorizontal:12}}><Tabs anchor={p.g.anchor} prefix="diff-tab-" members={p.g.members} selected={which().session} choose={m=>c.selectAnswer(p.g,m.session)}/></View>
    <Scroll style={{maxHeight:130,flexShrink:0}} contentStyle={{paddingHorizontal:10,gap:3}}>
      <Each of={which().patches} key={d=>d.path}>{d=>
        <ActionButton variant="ghost" size="sm" onPress={()=>file.set(d().path)} selected={d().path===diff()?.path}
      style={[actionLayout.row, {...row,padding:9,backgroundColor:d().path===diff()?.path?t().fill:"transparent"}]}>
          <Text style={{...text(12,500),flex:1,numberOfLines:1}}>{d().path}</Text>
          <Text style={text(11,550,t().success)}>{stat(d().patch)}</Text>
        </ActionButton>
      }</Each>
    </Scroll>
    <If when={diff()} else={<Text style={{...muted(13),padding:15}}>这份候选没有文件修改。</Text>}>{d=>
      <DiffView {...codeMetrics} styles={diffStyles()} patch={d().patch} language={d().path} layout="unified" lineNumbers softWrap style={{flex:1}}/>
    }</If>
    <View style={{paddingHorizontal:14,paddingBottom:16}}>
      <Text style={muted(12)}>{p.g.picked===which().session?"已采纳此方案":"独立副本 · 未写入项目"}</Text>
    </View>
  </View>;
}
