import { windowSize, batch, cleanup, computed, signal, untracked } from "nsh";
import { Runtime } from "legato-native";

export type Harness = "codex" | "claude";
export type Access="read"|"ask"|"auto"|"full";
export type Model={id:string;title:string;levels:string[]};
export type Tab="diff"|"files"|"log"|"git";
export type Activity={id:number;turn:number;kind:"action"|"tool"|"diff";data:{label:string;path:string;key:string;ok:boolean;body:string}};
export const accessName={read:"只读",ask:"询问",auto:"自动",full:"完全访问"};
type Page = "chat" | "inbox" | "running";
export type State = "queued" | "running" | "waiting" | "done" | "cancelled" | "failed" | "unknown" | "blocked";
export type Session = { archived:number;access:Access; session: number; title: string; cwd: string | null; last_state: State | null };
export type Job = { turn: number; session: number; state: State; harness: Harness };
export type CodexStatus = {
  phase:"connecting"|"handoff"|"waiting"|"thinking"|"tool"|"retrying"|"fallback"|"replying"|"done";
  transport:"http"|"fallback"|"native"; reused:boolean; forked:boolean;
  readyMs:number|null; firstMs:number|null; elapsedMs:number; retries:number;
};
export type Turn = Omit<Job, "session"> & {
  codex?:CodexStatus|null;
  options:{access?:Access;model?:string;effort?:string};prompt: string; error: string | null; partial?: string; cancel_requested: number; plan_mode: number;
  handoff: { mode: "new" | "resume" | "verbatim" | "compressed"; transferred: number[] } | null;
};
type Message = { turn: number; seq: number; role: "user" | "assistant" | "question" | "answer" | "tool"; body: string };
type Detail = Session & { activity:Activity[]; turns: Turn[]; messages: Message[]; bindings: { harness: Harness; cursor: number }[] };
export type Field = { kind?:"command"|"write";cwd?:string;patch?:string; id: string; question: string; options?: { label: string; description?: string }[]; multi: boolean; free: boolean };
export type Question = Job & { id: number; title: string; prompt: string; fields: Field[] };
type Snapshot = {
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
const initial: Snapshot = { sessions: [], active: [], current: null, inbox: [], worker: false, draining: false,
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
  const draft = signal(""), queue = signal(false);
  const drafts = new Map<number,string>(), targets = new Map<number,Choice>();
  const current = computed(() => data().current?.session === sid() ? data().current : null);
  const jobs = computed(() => data().active.filter(j => j.session === sid()));
  const selected = computed(() => data().sessions.find(s => s.session === sid()));
  const busy = computed(() => jobs().length > 0);
  const target = computed(() => choice().harness);
  const tools = computed(() => data().tools);
  const unavailable = (h: Harness) => !tools()[h] ? "未找到 CLI" :
    h === "claude" && !tools().node ? "缺少 Node.js" :
    h === "claude" && !tools().sdk ? "缺少 Agent SDK" : "";
  const missing = computed(() => !ready() ? "" : unavailable(target()) ||
    (!data().worker && !tools().runtime ? "未找到 Runtime" : ""));
  const transfer = computed(() => {
    const detail = current();
    const cursor = detail?.bindings.find(b => b.harness === target())?.cursor ?? 0;
    return detail?.messages.filter(m => m.seq > cursor).length ?? 0;
  });
  const willCompact=computed(()=>{
    const detail=current(),cursor=detail?.bindings.find(b=>b.harness===target())?.cursor??0;
    return (detail?.messages.filter(m=>m.seq>cursor).reduce((n,m)=>n+encodeURIComponent(m.body).replace(/%[0-9A-F]{2}/g,"_").length,0)??0)>192*1024;
  });
  const cwd=computed(()=>sid()?(selected()?.cwd??null):project());
  const editors=signal<Record<string,{path:string;original:string;value:string}|undefined>>({});
  const focusEvent=signal(0);
  const panel=signal(false), floating=signal(false), tab=signal<Tab>("diff"), archives=signal(false);
  const visiblePanel=computed(()=>panel()&&!!cwd()&&page()==="chat"&&!floating());
  const visibleSide=computed(()=>side()&&(!visiblePanel()||windowSize().width>=1090));
  const changes=computed(()=>current()?.activity.filter(a=>a.kind==="diff")??[]);
  const events=computed(()=>{
    const a=current()?.activity||[];
    const done=new Set(a.filter(v=>v.kind!=="action").map(v=>v.turn+":"+v.data.key));
    return a.filter(v=>v.kind!=="action"||!done.has(v.turn+":"+v.data.key));
  });
  const show=(next:Tab)=>{tab.set(next);panel.set(true)};
  const key=()=>[sid(),cwd(),target()].join(":");
  const projectPrefs=signal<Record<string,Access>>({});
  const overrides=signal<Record<string,Access>>({});
  const access=computed<Access>(()=>!cwd()||choice().plan?"read":
    overrides()[key()]??projectPrefs()[cwd()!]??data().sessions.find(s=>s.cwd===cwd())?.access??"read");
  const permission=(a:Access)=>overrides.set({...overrides(),[key()]:a});
  const remember=()=>{
    const path=cwd(); if(!path||access()==="full")return;
    void act("defaults",{session:sid(),cwd:path,access:access()},(a:Access)=>{
      projectPrefs.set({...projectPrefs(),[path]:a});
    });
  };
  const configs=signal<Record<string,{model:string;effort:string}>>({});
  const config=computed(()=>configs()[key()]??{model:"",effort:""});
  const configure=(model:string,effort="")=>configs.set({...configs(),[key()]:{model,effort}});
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
    return data().sessions.filter(s => !!s.archived===archives() && (!q || (s.title+" "+(s.cwd||"")).toLowerCase().includes(q)));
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
        if (!ready() && !snapshot.tools.codex && snapshot.tools.claude && !targets.has(0))
          choice.set({harness:"claude",plan:false});
        if (session && !targets.has(session)) {
          const last=snapshot.current?.turns.at(-1);
          if (last) choice.set({harness:last.harness,plan:!!last.plan_mode});
        }
        if (!snapshot.active.some(j=>j.session===session)) queue.set(false);
        ready.set(true);
      });
    } catch(e) {
      error.set((e as Error).message);
    } finally {
      reading=false;
      if (!stopped) {
        const soon=refreshAgain;
        refreshAgain=false;
        timer=setTimeout(()=>refresh(soon),soon?0:data().active.length?160:1300);
      }
    }
  }
  // The first read must not subscribe the window factory to the selected ID.
  untracked(() => void refresh(true));
  cleanup(()=>{stopped=true;clearTimeout(timer);});

  function switchTo(id:number, cwd?:string|null) {
    if (pending()) return;
    drafts.set(sid(),draft());
    savedFiles.set(sid(),materials());
    if(access()==="full") permission("ask");
    targets.set(sid(),choice());
    batch(()=>{
      panel.set(false);floating.set(false);focusEvent.set(0);
      materials.set(savedFiles.get(id)??[]);
      sid.set(id); page.set("chat"); queue.set(false);
      error.set(""); query.set(""); searching.set(false);
      if (id===0 && cwd!==undefined) {if(project()!==cwd){materials.set([]);savedFiles.delete(0);}project.set(cwd);}
      choice.set(targets.get(id) ?? {harness:target(),plan:false});
      draft.set(drafts.get(id)??"");
    });
    void refresh(true);
  }
  function select(harness:Harness,plan=false) {
    if (pending()) return;
    if(access()==="full")permission("ask");
    targets.set(sid(),{harness,plan});
    choice.set({harness,plan});
    error.set(""); queue.set(false);
  }
  function go(next:Page) {
    if(pending()) return;
    floating.set(false);page.set(next); queue.set(false); error.set("");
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
  function send(confirmed=false) {
    if(pending()||!draft().trim()||missing()||!ready()||page()!=="chat"||data().draining||
        (sid()!==0 && !current())) return;
    if (jobs().some(j=>j.state==="blocked")) {error.set("请先核对并恢复暂停的队列");return;}
    if (busy() && !confirmed) {queue.set(true);return;}
    const session=sid(),destination=choice(),mode=access(),prefs=config();
    const text=draft()+materials().map(f=>"\n\n[Legato 附件 · "+f.name+"]\n"+f.text).join("");
    const previous=key();
    queue.set(false);
    void act("send",{session,text,...destination,...prefs,access:mode,cwd:project(),queue:confirmed},(v:{session:number})=>{
      targets.set(v.session,destination);
      drafts.delete(session);savedFiles.delete(session);materials.set([]);
      if(!session||mode==="full"){
        const next={...overrides()};
        delete next[previous];
        next[[v.session,cwd(),target()].join(":")]=mode==="full"?"ask":mode;
        overrides.set(next);
        configs.set({...configs(),[[v.session,cwd(),target()].join(":")]:prefs});
      }
      batch(()=>{sid.set(v.session);draft.set("");if (!session) project.set(null);});
    });
  }
  function pick() {
    void act("pickFolder",{},(path:string|null)=>{
      if (path) chooseProject(path);
    });
  }
  function chooseProject(path:string|null){
    if(cwd()!==path){materials.set([]);panel.set(false);floating.set(false);}
    project.set(path);page.set("chat");
    if(path)void request<Access>("defaults",{session:0,cwd:path}).then(value=>projectPrefs.set({...projectPrefs(),[path]:value})).catch(()=>{});
  }
  function compose(text:string,h:Harness){
    if(draft().trim()){error.set("请先处理输入框里的草稿");return;}
    select(h);draft.set(text);
  }
  return {focusEvent,willCompact,editors,cwd,chooseProject,compose,archives,config,configure,catalog,loading,loadModels,overrides,access,permission,remember,
    materials,attach,events,changes,panel,floating,visiblePanel,visibleSide,tab,show,data,ready,error,pending,page,sid,project,side,searching,query,choice,draft,queue,
    current,jobs,selected,busy,target,tools,missing,transfer,sessions,projects,stream,unavailable,
    refresh, switchTo,select,go,act,send,pick};
}
export type Client = ReturnType<typeof client>;

