import { windowSize, batch, cleanup, computed, signal, untracked } from "nsh";
import {flowState,emptyWork,plannerText,type Work} from "./flow";
import type { AutomationData } from "./automation";
import { Runtime } from "legato-native";

export type Harness = "codex" | "claude";
export type Access="read"|"ask"|"auto"|"full";
export type Model={id:string;title:string;levels:string[]};
export type Tab="diff"|"files"|"log"|"git";
export type Activity={id:number;turn:number;kind:"action"|"tool"|"diff";data:{label:string;path:string;key:string;ok:boolean;body:string}};
export const accessName={read:"只读",ask:"询问",auto:"自动",full:"完全访问"};
type Page = "automation" | "notifications" | "chat" | "inbox" | "running" | "personal" | "project";
export type Scope="user"|"project"|"session"|"instruction";
export type MemoryEntry={id:number;rev:number;scope:Scope;state:"active"|"pending"|"deleted";body:string;source:{automation?:number;manual?:boolean;edited?:boolean;session?:number;turn?:number;quote?:string;extractor?:Harness;conflict?:boolean};undo?:boolean;updated?:number;root?:string};
export type InputItem={key:string;rev:number;seq:number;role:string;harness:string;body:string;title?:string;flow?:number;run?:number;node?:string;id?:number};
export type MemoryData={root:string;policy?:Harness;bytes:number;compressed:boolean;entries:MemoryEntry[];materials:InputItem[];native:{name:string;body?:string;error?:string}[];jobs:{turn:number;original:number;status:string;harness:Harness;detail?:string;state:string}[];flows:{id:number;session:number;active:number;title:string;runs:number}[]};
export type Receipt={sent:InputItem[];compressed:boolean;resumed:boolean;turn:number;state:string;prompt:string;target:Harness;excluded:string[]};
const blank:MemoryData={root:"",entries:[],materials:[],native:[],jobs:[],flows:[],bytes:0,compressed:false};
export type State = "queued" | "running" | "waiting" | "done" | "cancelled" | "failed" | "unknown" | "blocked";
export type Session = { hidden?:boolean; archived:number;access:Access; session: number; title: string; cwd: string | null; last_state: State | null };
export type Instance={harness:Harness;model:string;effort:string;access:Access};
export type Member={session:number;slot:number;prefs:Instance;kind:"original"|"guest"|"review"|"fuse";state:State|"idle";turn:number;reply:string;activity:string|null;error:string|null;patches:{path:string;patch:string}[];checks:{turn?:number;check?:number;label:string;ok:number;body:string}[]};
export type Group={flow?:number;anchor:number;session:number;title:string;cwd:string;mode:"side"|"compare"|"talk";state:"queued"|"running"|"choice"|"done"|"paused"|"dismissed"|"failed";problem?:string;picked?:number;prompt:string;meta:{strict?:boolean;team:Instance[];limit:number;steps:number;immediate:boolean};members:Member[];lines:{slot:number;body:string;turn:number;harness?:Harness}[]};
export const letter=(i:number)=>String.fromCharCode(65+i);
export type Job = { extract?:boolean;flow?:number;run?:number;node?:string;slot?:number;anchor?:number; turn: number; session: number; state: State; harness: Harness };
export type CodexStatus = {
  phase:"connecting"|"handoff"|"waiting"|"thinking"|"tool"|"retrying"|"fallback"|"replying"|"done";
  transport:"http"|"fallback"|"native"; reused:boolean; forked:boolean;
  readyMs:number|null; firstMs:number|null; elapsedMs:number; retries:number;
};
export type Turn = Omit<Job, "session"> & {
  round?:Group;codex?:CodexStatus|null;
  options:{access?:Access;model?:string;effort?:string};prompt: string; error: string | null; partial?: string; cancel_requested: number; plan_mode: number;
  handoff: { mode: "new" | "resume" | "verbatim" | "compressed"; items?:number; transferred: number[] } | null;
};
type Message = { turn: number; seq: number; role: "user" | "assistant" | "question" | "answer" | "tool"; body: string };
type Detail = Session & { activity:Activity[]; turns: Turn[]; messages: Message[]; bindings: { harness: Harness; cursor: number }[] };
export type Field = { kind?:"command"|"write";cwd?:string;patch?:string; id: string; question: string; options?: { label: string; description?: string }[]; multi: boolean; free: boolean };
export type Question = Job & { id: number; title: string; prompt: string; fields: Field[] };
type Snapshot = { opened?:string;automation:AutomationData; pendingMemory:MemoryEntry[];work:Work;decisions:Group[];
  sessions: Session[]; active: Job[]; current: Detail | null; inbox: Question[];
  worker: boolean; draining: boolean; tools: Record<Harness | "node" | "sdk" | "runtime", boolean>;
};
export type Choice = { harness: Harness; plan: boolean };

export const nameOf = (h: Harness) => h === "claude" ? "Claude Code" : "Codex";
export const folderName = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() || path;
export const states: Record<State, string> = {
  queued:"排队中", running:"正在执行", waiting:"等待回答", done:"已完成", failed:"执行失败",
  unknown:"结果待核实", blocked:"队列已暂停", cancelled:"已停止",
};
const initial: Snapshot = { automation:{rules:[],notes:[],login:false,notify:0,paused:0}, pendingMemory:[],work:emptyWork,decisions:[], sessions: [], active: [], current: null, inbox: [], worker: false, draining: false,
  tools:{codex:false,claude:false,node:false,sdk:false,runtime:false} };

export async function request<T>(op: string, args: object = {}): Promise<T> {
  const raw = await Runtime.request(op === "pickFolder" ? op : JSON.stringify({op,...args}));
  const answer = JSON.parse(raw);
  if (answer.error) throw new Error(answer.error);
  return answer.data as T;
}

export function client() {
  const data = signal(initial), ready = signal(false), error = signal(""), pending = signal(false);
  const page = signal<Page>("chat"), sid = signal(0), project = signal<string|null>(null);
  const side = signal(true), searching = signal(false), query = signal("");
  const choice = signal<Choice>({harness:"codex", plan:false});
  const teams=signal<Record<number,Instance[]>>({}),mode=signal<"compare"|"talk">("compare"),index=signal(0);
  const team=computed(()=>teams()[sid()]??[]),multi=computed(()=>team().length>1);
  const instance=computed(()=>team()[index()]);
  const modes=new Map<number,"compare"|"talk">();
  const wf=flowState(()=>data().work,()=>sid());
  const badge=computed(()=>data().pendingMemory.length+data().inbox.length+data().decisions.length+data().work.inbox.length);
  const runningCount=computed(()=>data().active.filter(j=>!j.flow).length+data().work.running.length);
  const compareId=signal(0),compareMember=signal(0);
  const draft = signal(""), queue = signal(false);
  const drafts = new Map<number,string>(), targets = new Map<number,Choice>();
  const current = computed(() => data().current?.session === sid() ? data().current : null);
  const jobs = computed(() => data().active.filter(j => j.session === sid()&&!j.flow&&!j.extract));
  const selected = computed(() => data().sessions.find(s => s.session === sid()));
  const busy = computed(() => jobs().length > 0 || !!current()?.turns.some(t=>t.round && ["queued","running"].includes(t.round.state)));
  const latest=computed(()=>current()?.turns.at(-1)?.round);
  const compareGroup=computed(()=>current()?.turns.find(t=>t.turn===compareId())?.round);
  function compareFiles(g:Group,m:Member){compareId.set(g.anchor);compareMember.set(m.session);tab.set("diff");panel.set(true);}
  const target = computed(() => choice().harness);
  const tools = computed(() => data().tools);
  const unavailable = (h: Harness) => !tools()[h] ? "未找到 CLI" :
    h === "claude" && !tools().node ? "缺少 Node.js" :
    h === "claude" && !tools().sdk ? "缺少 Agent SDK" : "";
  const missing = computed(() => !ready() ? "" : team().map(x=>unavailable(x.harness)).find(Boolean)||unavailable(target()) ||
    (!data().worker && !tools().runtime ? "未找到 Runtime" : ""));
  const transfer = computed(() => {
    const detail = current();
    if(multi())return detail?.messages.length??0;
    const cursor = detail?.bindings.find(b => b.harness === target())?.cursor ?? 0;
    return detail?.messages.filter(m => m.seq > cursor).length ?? 0;
  });
  const willCompact=computed(()=>{
    const detail=current(),cursor=multi()?0:detail?.bindings.find(b=>b.harness===target())?.cursor??0;
    return (detail?.messages.filter(m=>m.seq>cursor).reduce((n,m)=>n+encodeURIComponent(m.body).replace(/%[0-9A-F]{2}/g,"_").length,0)??0)>192*1024;
  });
  const cwd=computed(()=>sid()?(selected()?.cwd??null):project());
  const editors=signal<Record<string,{path:string;original:string;value:string}|undefined>>({});
  const focusEvent=signal(0);
  const panel=signal(false), floating=signal(false), tab=signal<Tab>("diff"), archives=signal(false);
  const library=signal(blank),projectRoot=signal(""),inspect=signal(false),excluded=signal<string[]>([]),receipt=signal<Receipt|null>(null);
  const inspectVisible=computed(()=>inspect()&&page()==="chat"&&!panel());
  const flowVisible=computed(()=>!inspectVisible()&&wf.open()&&page()==="chat"&&!panel());
  const planning=computed(()=>wf.intent()>=0||(wf.intent()===-1&&!multi()&&!choice().plan&&plannerText(draft())));
  const visiblePanel=computed(()=>panel()&&!!cwd()&&page()==="chat"&&!floating());
  const visibleSide=computed(()=>side()&&(!inspectVisible()||windowSize().width>=1150)&&(flowVisible()?windowSize().width>=wf.width()+704:(!visiblePanel()||windowSize().width>=1090)));
  const changes=computed(()=>current()?.activity.filter(a=>a.kind==="diff")??[]);
  const events=computed(()=>{
    const a=current()?.activity||[];
    const done=new Set(a.filter(v=>v.kind!=="action").map(v=>v.turn+":"+v.data.key));
    return a.filter(v=>v.kind!=="action"||!done.has(v.turn+":"+v.data.key));
  });
  const show=(next:Tab)=>{compareId.set(0);tab.set(next);panel.set(true)};
  const key=()=>[sid(),cwd(),target()].join(":");
  const projectPrefs=signal<Record<string,Access>>({});
  const overrides=signal<Record<string,Access>>({});
  const access=computed<Access>(()=>!cwd()||choice().plan||(multi()&&mode()==="talk")?"read":instance()?.access??
    overrides()[key()]??projectPrefs()[cwd()!]??data().sessions.find(s=>s.cwd===cwd())?.access??"read");
  const permission=(a:Access)=>multi()?tune({access:a}):overrides.set({...overrides(),[key()]:a});
  const remember=()=>{
    const path=cwd(); if(!path||access()==="full")return;
    void act("defaults",{session:sid(),cwd:path,access:access()},(a:Access)=>{
      projectPrefs.set({...projectPrefs(),[path]:a});
    });
  };
  const configs=signal<Record<string,{model:string;effort:string}>>({});
  const config=computed(()=>({model:instance()?.model??configs()[key()]?.model??"",effort:instance()?.effort??configs()[key()]?.effort??""}));
  const configure=(model:string,effort="")=>multi()?tune({model,effort}):configs.set({...configs(),[key()]:{model,effort}});
  function tune(changes:Partial<Instance>){
    teams.set({...teams(),[sid()]:team().map((m,i)=>i===index()?{...m,...changes}:m)});
  }
  function editInstance(i:number){
    const p=team()[i];if(!p||pending())return;
    index.set(i);choice.set({harness:p.harness,plan:false});queue.set(false);
  }
  function add(h:Harness){
    if(pending()||team().length>=4)return;
    const first:Instance={...config(),harness:target(),access:access()==="full"?"ask":access()};
    if(access()==="full")permission("ask");
    const next=[...(multi()?team():[first]),{harness:h,model:"",effort:"",access:first.access==="ask"?"ask" as const:"read" as const}];
    teams.set({...teams(),[sid()]:next});editInstance(next.length-1);
  }
  function remove(i:number){
    if(pending())return;
    const rest=team().filter((_,n)=>i!==n);
    if(rest.length===1){select(rest[0].harness);configure(rest[0].model,rest[0].effort);permission(rest[0].access);return;}
    teams.set({...teams(),[sid()]:rest});editInstance(0);
  }
  function host(){
    const next=[instance(),...team().filter((_,i)=>i!==index())];
    teams.set({...teams(),[sid()]:next});editInstance(0);
  }
  function decide(g:Group,args:object,done?:()=>void){
    void act("round",{anchor:g.anchor,...args},(r:{selected?:Instance})=>{
      if(r.selected&&!g.flow){
        const selected=r.selected;
        targets.set(g.session,{harness:selected.harness,plan:false});
        teams.set({...teams(),[g.session]:[]});
        const k=[g.session,data().sessions.find(s=>s.session===g.session)?.cwd??null,selected.harness].join(":");
        configs.set({...configs(),[k]:{model:selected.model||"",effort:selected.effort||""}});
        overrides.set({...overrides(),[k]:selected.access==="auto"?"ask":selected.access||"read"});
        if(sid()===g.session){index.set(0);choice.set({harness:selected.harness,plan:false});compareId.set(0);}
      }
      done?.();
    });
  }
  const catalog=signal<Partial<Record<Harness,Model[]>>>({}),loading=signal(false);
  async function loadModels(){
    if(loading())return;
    const h=target();loading.set(true);
    try{
      const rows=await request<Model[]>("models",{harness:h});
      catalog.set({...catalog(),[h]:rows.filter(x=>x.id&&x.title)});
    }catch(e){error.set((e as Error).message)}finally{loading.set(false)}
  }
  const materials=signal<{name:string;text:string}[]>([]);
  const savedFiles=new Map<number,ReturnType<typeof materials>>();
  function attach(name:string,value:string){
    const list=materials().filter(f=>f.name!==name);
    if(list.reduce((n,x)=>n+x.text.length,0)+value.length>260000){error.set("引用内容过长，请减少文件或修改数量");return;}
    materials.set([...list,{name,text:value}]);
  }
  const sessions = computed(() => {
    const q = query().trim().toLowerCase();
    return data().sessions.filter(s => !s.hidden && !!s.archived===archives() && (!q || (s.title+" "+(s.cwd||"")).toLowerCase().includes(q)));
  });
  const projects = computed(() => [...new Set(sessions().map(s => s.cwd).filter((s):s is string => !!s))]);
  const stream = computed(() => {
    const detail=current();
    const byTurn = new Map<number,Message[]>();
    for (const m of detail?.messages ?? []) {
      if (!byTurn.has(m.turn)) byTurn.set(m.turn,[]);
      byTurn.get(m.turn)!.push(m);
    }
    return (detail?.turns ?? []).map(t => ({...t, messages: byTurn.get(t.turn) ?? []}));
  });
  // Keep at most one read outstanding. A slow snapshot must never replace the
  // newly selected session, even when selection changes during a native call.
  let stopped=false, reading=false, refreshAgain=false, timer:number|undefined;
  async function refresh(force=false) {
    if (stopped) return;
    if (reading) { refreshAgain=true; return; }
    reading=true;
    clearTimeout(timer);
    const session=sid();
    try {
      const snapshot=await request<Snapshot|null>("snapshot",{session,force});
      if (stopped || sid()!==session) return;
      if (snapshot) batch(() => {
        data.set(snapshot);
        if(snapshot.opened){
          const [place,num]=snapshot.opened.split(":");
          if(place==="inbox")go("inbox");
          else if(place==="run"&&Number(num)>0)switchTo(Number(num));
        }
        if (!ready() && !snapshot.tools.codex && snapshot.tools.claude && !targets.has(0))
          choice.set({harness:"claude",plan:false});
        if (session && !targets.has(session)) {
          const last=snapshot.current?.turns.at(-1);
          if(last){
            const g=last.round;
            if(g&&g.mode!=="side"&&["queued","running","choice","paused"].includes(g.state)){
              teams.set({...teams(),[session]:g.meta.team});mode.set(g.mode);index.set(0);
            }
            choice.set({harness:last.harness,plan:!!last.plan_mode});
            targets.set(session,choice());
            if(last.options.model)configure(last.options.model,last.options.effort||"");
          }
        }
        if (!busy()) queue.set(false);
        ready.set(true);
      });
      if(snapshot&&(inspectVisible()||page()==="personal"||page()==="project"))void readLibrary();
    } catch(e) {
      error.set((e as Error).message);
    } finally {
      reading=false;
      if (!stopped) {
        const soon=refreshAgain;
        refreshAgain=false;
        timer=setTimeout(()=>refresh(soon),soon?0:data().active.length?160:data().work.running.length?500:1300);
      }
    }
  }
  // The first read must not subscribe the window factory to the selected ID.
  untracked(() => void refresh(true));
  cleanup(()=>{stopped=true;clearTimeout(timer);});

  function switchTo(id:number, cwd?:string|null) {
    if (pending()) return;
    inspect.set(false);excluded.set([]);receipt.set(null);wf.stash();wf.fid.set(0);wf.open.set(false);modes.set(sid(),mode());drafts.set(sid(),draft());
    savedFiles.set(sid(),materials());
    if(access()==="full") permission("ask");
    targets.set(sid(),choice());
    batch(()=>{
      panel.set(false);floating.set(false);focusEvent.set(0);
      materials.set(savedFiles.get(id)??[]);
      sid.set(id);index.set(0);mode.set(modes.get(id)??"compare");compareId.set(0); page.set("chat"); queue.set(false);
      error.set(""); query.set(""); searching.set(false);
      if (id===0 && cwd!==undefined) {if(project()!==cwd){materials.set([]);savedFiles.delete(0);}project.set(cwd);}
      choice.set(targets.get(id) ?? {harness:target(),plan:false});
      if(team().length)editInstance(0);draft.set(drafts.get(id)??"");
    });
    void refresh(true);
  }
  function select(harness:Harness,plan=false) {
    if (pending()) return;
    if(access()==="full")permission("ask");
    teams.set({...teams(),[sid()]:[]});index.set(0);mode.set("compare");targets.set(sid(),{harness,plan});
    choice.set({harness,plan});
    error.set(""); queue.set(false);
  }
  let readSerial=0;
  function loc(){
    if(page()==="project")return {session:0,cwd:projectRoot()};
    if(page()==="personal")return {session:0,cwd:null};
    return {session:sid(),cwd:cwd()};
  }
  async function readLibrary(){
    const seq=++readSerial,where=loc(),key=JSON.stringify(where);
    try{
      const value=await request<MemoryData>("memory",{action:"list",...where,exclude:excluded()});
      if(seq===readSerial&&key===JSON.stringify(loc())&&!stopped)library.set(value);
    }catch(e){if(seq===readSerial)error.set((e as Error).message)}
  }
  function memory(action:string,args:object={},done?:()=>void){
    void act("memory",{...loc(),action,...args},()=>{done?.();void readLibrary()});
  }
  function openProject(root:string){
    if(pending())return;
    projectRoot.set(root);go("project");
  }
  function inspector(){
    if(pending())return;
    if(inspectVisible()){inspect.set(false);return;}
    library.set(blank);page.set("chat");panel.set(false);floating.set(false);receipt.set(null);inspect.set(true);
    void readLibrary();
  }
  async function inspectTurn(turn:number){
    const session=sid();
    if(!inspectVisible())inspector();
    try{
      const value=await request<Receipt>("receipt",{turn});
      if(sid()===session)receipt.set(value);
    }catch(e){error.set((e as Error).message)}
  }
  function exclude(k:string){
    excluded.update(a=>a.includes(k)?a.filter(x=>x!==k):[...a,k]);
    void readLibrary();
  }
  const autoSeed=signal<string|null>(null);
  const autoBypass=signal("");
  const autoIntent=computed(()=>draft()!==autoBypass()&&(/^\s*(\/auto(?:mation)?\b|创建自动化|新建自动化)/i.test(draft())||(/^\s*(每天|每周|每次提交|每隔)/.test(draft())&&!materials().length)));
  function createRule(){
    if(pending())return;
    autoSeed.set(draft().replace(/^\s*(\/auto(?:mation)?\b|创建自动化|新建自动化)\s*/i,""));
    go("automation");
  }
  function go(next:Page) {
    if(next!=="automation")autoSeed.set(null);
    if(pending()) return;
    inspect.set(false);library.set(blank);floating.set(false);page.set(next); queue.set(false); error.set("");
    void refresh(true);
  }
  async function act(op:string,args:object={},done?:(v:any)=>void) {
    if (pending()) return;
    pending.set(true);error.set("");
    try {
      const result=await request<unknown>(op,args);
      if (!stopped) done?.(result);
    } catch(e) {
      error.set((e as Error).message);
    } finally {
      pending.set(false);
      void refresh(true);
    }
  }
  function openFlow(id?:number,run=0,v=0){
    panel.set(false);floating.set(false);page.set("chat");
    inspect.set(false);wf.select(id??(wf.fid()||wf.items()[0]?.id||0),run,v);
  }
  function toggleFlow(){
    if(flowVisible()){wf.open.set(false);wf.intent.set(-1);}
    else openFlow();
  }
  function planWith(id:number){
    if(multi())select(target());
    if(!flowVisible()||wf.fid()!==id)openFlow(id);
    wf.intent.set(id);queue.set(false);
  }
  function workflow(action:string,args:Record<string,unknown>={},done?:(r:any)=>void){
    const f=wf.current();
    void act("flow",{action,flow:wf.fid(),session:sid(),rev:f?.rev??0,cwd:cwd(),base:wf.base(),run:wf.run()?.id,node:wf.selection(),...args},r=>{
      if(action==="save"||action==="plan"){
        if(action==="save")wf.clear();
        if(!sid()){targets.set(r.session,choice());sid.set(r.session);project.set(null);}
        if(action==="plan"){excluded.set([]);draft.set("");materials.set([]);drafts.delete(0);savedFiles.delete(0);}
        wf.intent.set(-1);openFlow(r.flow);
      }
      if(action==="run"||action==="restart"){wf.runId.set(0);wf.version.set(0);wf.tab.set("map");wf.selection.set("");}
      done?.(r);
    });
  }
  function addMaterial(title:string,body:string){
    if(!flowVisible())openFlow();
    if(wf.node())wf.update(wf.selection(),{input:[wf.node()?.input,"["+title+"]\n"+body].filter(Boolean).join("\n")});
    else wf.add("["+title+"]\n"+body,title,target());
    wf.tab.set("map");
  }
  function send(confirmed=false,immediate=false) {
    if(pending()||!draft().trim()||missing()||!ready()||page()!=="chat"||data().draining||
        (sid()!==0 && !current())) return;
    if(autoIntent()&&!wf.open()&&!materials().length){createRule();return;}
    if(planning()){
      const id=Math.max(0,wf.intent());
      const f=wf.items().find(f=>f.id===id);
      if(wf.draft()&&wf.fid()===id){error.set("请先保存或放弃画布上的未保存修改");return;}
      const text=draft()+materials().map(f=>"\n\n[引用 · "+f.name+"]\n"+f.text).join("");
      workflow("plan",{exclude:excluded(),flow:id,base:f?.versions.length||0,harness:target(),...config(),text});
      return;
    }
    if (jobs().some(j=>j.state==="blocked")) {error.set("请先核对并恢复暂停的队列");return;}
    if (busy() && !confirmed) {queue.set(true);return;}
    const session=sid(),destination=choice(),perm=access(),prefs=config();
    const text=draft()+materials().map(f=>"\n\n[Legato 附件 · "+f.name+"]\n"+f.text).join("");
    const previous=key();
    queue.set(false);
    const previousGroup=latest();
    if(!excluded().length&&!immediate&&previousGroup?.state==="choice"&&previousGroup.mode==="compare"&&multi()&&mode()==="compare"&&
      JSON.stringify(previousGroup.meta.team.map(p=>[p.harness,p.access,p.model,p.effort]))===JSON.stringify(team().map(p=>[p.harness,p.access,p.model,p.effort]))){
      decide(previousGroup,{action:"follow",text},()=>{draft.set("");materials.set([])});return;
    }
    if(!immediate&&!multi()&&current()?.turns.some(t=>t.round?.state==="choice"||t.round?.state==="paused")){
      error.set("请先采纳、结束或保留上轮结果，再单独发送");return;
    }
    const batchTeam=multi()?team().map(p=>({...p,access:cwd()&&mode()!=="talk"?p.access:"read"})):immediate?[{...prefs,harness:target(),access:perm==="full"?"ask":perm}]:undefined;
    void act("send",{session,text,exclude:excluded(),...destination,...prefs,access:perm,cwd:project(),queue:confirmed,immediate,team:batchTeam,mode:multi()?mode():"side"},(v:{session:number})=>{
      excluded.set([]);receipt.set(null);wf.intent.set(-1);targets.set(v.session,destination);
      drafts.delete(session);savedFiles.delete(session);materials.set([]);
      if(!session&&multi()){
        teams.set({...teams(),[v.session]:team(),0:[]});modes.set(v.session,mode());
      }
      if(!session||perm==="full"){
        const next={...overrides()};
        delete next[previous];
        next[[v.session,cwd(),target()].join(":")]=perm==="full"?"ask":perm;
        overrides.set(next);
        configs.set({...configs(),[[v.session,cwd(),target()].join(":")]:prefs});
      }
      batch(()=>{sid.set(v.session);autoBypass.set("");draft.set("");if (!session) project.set(null);});
    });
  }
  function pick() {
    void act("pickFolder",{},(path:string|null)=>{
      if (path) chooseProject(path);
    });
  }
  function chooseProject(path:string|null){
    if(cwd()!==path){excluded.set([]);inspect.set(false);teams.set({...teams(),0:[]});materials.set([]);panel.set(false);floating.set(false);}
    project.set(path);page.set("chat");
    if(path)void request<Access>("defaults",{session:0,cwd:path}).then(value=>projectPrefs.set({...projectPrefs(),[path]:value})).catch(()=>{});
  }
  function compose(text:string,h:Harness){
    if(draft().trim()){error.set("请先处理输入框里的草稿");return;}
    select(h);draft.set(text);
  }
  return {autoBypass,autoSeed,autoIntent,createRule,library,readLibrary,memory,projectRoot,openProject,inspect,inspectVisible,inspector,excluded,exclude,receipt,inspectTurn,wf,flowVisible,workflow,planWith,planning,openFlow,toggleFlow,addMaterial,runningCount,team,multi,mode,index,editInstance,add,remove,host,decide,compareFiles,compareGroup,compareMember,compareId,badge,latest,focusEvent,willCompact,editors,cwd,chooseProject,compose,archives,config,configure,catalog,loading,loadModels,overrides,access,permission,remember,
    materials,attach,events,changes,panel,floating,visiblePanel,visibleSide,tab,show,data,ready,error,pending,page,sid,project,side,searching,query,choice,draft,queue,
    current,jobs,selected,busy,target,tools,missing,transfer,sessions,projects,stream,unavailable,
    refresh, switchTo,select,go,act,send,pick};
}
export type Client = ReturnType<typeof client>;

