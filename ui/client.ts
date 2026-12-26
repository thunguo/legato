import {type Policy,type Coordination,needsAction} from "./coordination";
import {composeMessage} from "./composerText";
import {mergeFailureFromError, type MergeFailure} from "./mergeLogic.ts";
import {executionIndex} from "./execution";
import {fadeOut,reflow} from "./common";
import {conversationOrder,runningTotal,revisionPrefs,draftAccess,mergeMaterials,modelFor,requestKey,flowKey,activeAdvice,groupTune,pushTrail,resolveMentions,seatIntent,type Place,type ChangeRef} from "./workbench";
import { linkedSignal, windowSize, effect, batch, cleanup, computed, signal, untracked, Storage } from "nsh";
import {flowState,emptyWork,plannerText,explicitFlow,type Work} from "./flow";
import type { AutomationData } from "./automation";
import {
  onV2Push,
  v2Previews,
  v2AgentInfoForUi,
  v2AttentionForThread,
  v2AttentionSnapshot,
  v2DefaultIsolation,
  v2DiscussionGet,
  v2Request,
  v2RunSteer,
  v2LatestRun,
  v2RunResume,
  v2CheckInterruption,
  v2RunUuidForTurn,
  v2SessionNumForThread,
  v2ThreadQueueMessage,
  v2ThreadUuidForSession,
  v2TurnNumForRun,
  v2WorkflowPlanFromPrompt,
  v2WorkspaceGetHarnessPermissions,
  v2WorkspaceSetHarnessPermission,
} from "./v2Bridge";
import { onSystemNotificationPress, withdrawAllDeliveredNotifications } from "./systemNotify";
import { findOldestBlockingItem } from "./stores/inboxLogic.ts";
import type {
  AgentBinding,
  AgentCapabilities,
  AttentionItem,
  DrawingOptions,
  AuthMethodInfo,
  FailoverOfferEvent,
  HarnessPermissionSchema,
  LivingPlanDraft,
  NativePermissionSelection,
  PermissionContextKind,
  PermissionRiskTier,
  RunWaitingReason,
  ThreadRollbackParams,
  WorkspaceHarnessPermission,
} from "./generated/protocol.ts";
import { errorMessage, tr } from "./i18n/index.ts";
import { DaemonRpcError } from "./transport/daemon.ts";

export type Harness = string;
export type Citation={kind:"session"|"file"|"node"|"answer"|"diff"|"result";session:number;id?:number;root?:string;path?:string;node?:string;run?:number};
export type Material={review?:ReviewRef;selection?:string;originTurn?:number;originFlow?:number;originalName?:string;parent?:string;image?:string;size?:number;mime?:string;url?:string;name:string;text:string;id?:number;source?:Citation;live?:boolean;rev?:string;patch?:string;latest?:string;changed?:boolean};
export type SourceFile={root:string;path:string;value:string;original:string;line?:number;issue?:string;unloaded?:boolean};
export type ReviewPolicy={enabled:boolean;developer:string;reviewer:string;command:string;approveCheck:boolean;autoFix?:boolean;limit:number;rev:number};
export type Review={id:number;revision:number;owner:number;origin:number;state:string;stage:string;round:number;root:string;policy:ReviewPolicy;summary?:string;reason:string;test?:string;ok?:boolean;waiting?:number;issues:{message:string;path:string;line:number;version:number}[];log:{turn:number;round:number;stage:string;harness:string;reply?:string;error?:string;files:{path:string;version:number}[]}[];changes:{turn?:number;patches:{path:string;body:string}[]}[]};
export type ProbeStep={key:string;command:string;ok:boolean;ms:number;result:string;value?:string;output?:Record<string,unknown>};
export type QuotaWindow={minutes:number;remaining:number;reset?:number|string|null;group?:string};
export type Credit={currency:"CNY"|"USD";amount:number};
export type Capabilities={
  state:string;current?:string;version?:string;issue?:string;reason?:string;models?:Model[];checked?:number;steps?:ProbeStep[];accountType?:string;error?:string;
  quota?:QuotaWindow[];balances?:Credit[];balanceAvailable?:boolean|null;quotaSource?:string;quotaAt?:number;quotaNote?:string;
};
export type Agent={id:string;title:string;path?:string;app?:string;args:string[];protocol:string;limited?:boolean;usable:boolean;state:string;custom?:boolean;cap?:Capabilities;authMethods?:AuthMethodInfo[];activeBinding?:AgentBinding|null;agentCapabilities?:AgentCapabilities;permissionSchema?:HarnessPermissionSchema};
export type Route={id:string;reason:string;by?:string;eligible:string[];classifier?:string;fallback?:string;rev:unknown};
const labels:Record<string,string>={codex:"Codex",claude:"Claude Code",kimi:"Kimi Code",dsh:"DSH",pi:"Pi",opencode:"OpenCode",antigravity:"Antigravity",auto:"自动"};
function agentStateName(state?: string) {
  switch (state) {
    case "ready": return tr("已连接", "Connected");
    case "missing": return tr("未安装", "Not installed");
    case "found": return tr("未检查", "Not checked");
    case "client": return tr("已发现客户端", "Client detected");
    case "login": return tr("需要登录", "Sign-in required");
    case "blocked": return tr("连接受限", "Connection restricted");
    default: return tr("执行者不可用", "Agent unavailable");
  }
}
export type Access="read"|"ask"|"smart"|"auto"|"full";
export type Model={window?:number;modalities?:string[];id:string;title:string;levels:string[];isDefault?:boolean;defaultEffort?:string;releaseDate?:string|null};
export type Tab="overview"|"room"|"context"|"flow"|"diff"|"files"|"log"|"git";
export type Activity={id:number;turn:number;kind:"action"|"tool"|"diff";data:{status?:string;via?:string;tail?:string;label:string;root?:string;path:string;key:string;ok:boolean;body:string}};
export const accessName={read:"只读",ask:"询问",smart:"智能风控",auto:"自动",full:"完全访问"};
type Page = "desk" | "automation" | "notifications" | "chat" | "inbox" | "running" | "personal" | "memory" | "project";
export type Scope = "personal" | "workspace";
export type MemoryEntry = {
  id: number;
  memoryId?: string;
  rev: number;
  scope: Scope;
  kind?: "rule" | "memory";
  storage?: "local" | "shared_agents_md";
  state: "active" | "suggested" | "archived";
  body: string;
  source?: { kind: string; agent_id?: string; run_id?: string; thread_id?: string; path?: string };
  lastUsedAt?: number | null;
  useCount?: number;
  updated?: number;
};
export type MemoryCaptureSeed = {
  text: string;
  defaultScope?: Scope;
  defaultKind?: "rule" | "memory";
  source?: "manual" | "selection" | "correction";
  replaceId?: string;
  restoreDraftOnCancel?: string;
};
export type InputItem = { key: string; rev: number; seq: number; role: string; harness: string; body: string; title?: string; flow?: number; run?: number; node?: string; id?: number };
export type MemoryData = {
  root: string;
  bytes: number;
  compressed: boolean;
  entries: MemoryEntry[];
  materials: InputItem[];
  native: { name: string; body?: string; error?: string }[];
  flows: { id: number; session: number; active: number; title: string; runs: number }[];
};
export type Receipt = { sent: InputItem[]; compressed: boolean; resumed: boolean; turn: number; state: string; prompt: string; target: Harness; excluded: string[] };
const blank: MemoryData = { root: "", entries: [], materials: [], native: [], flows: [], bytes: 0, compressed: false };
export type State = "queued" | "running" | "waiting" | "done" | "cancelled" | "failed" | "unknown" | "blocked" | "interrupted";
export type Session = { hidden?:boolean; archived:number;access:Access; session: number; title: string; cwd: string | null; last_state: State | null };
export type Instance={harness:Harness;model:string;effort:string;access:Access;nativePermission?:NativePermissionSelection;smartRiskAssist?:boolean};
export type Member={session:number;slot:number;prefs:Instance;kind:"original"|"guest"|"review"|"fuse";state:State|"idle";turn:number;reply:string;activity:string|null;error:string|null;patches:{path:string;patch:string}[];checks:{turn?:number;check?:number;label:string;ok:number;body:string}[]};
export type Group={flow?:number;anchor:number;session:number;title:string;cwd:string;mode:"side"|"compare"|"talk";state:"queued"|"running"|"choice"|"done"|"paused"|"dismissed"|"failed"|"interrupted";problem?:string;picked?:number;prompt:string;meta:{flow?:number;mix?:string[];strict?:boolean;team:Instance[];limit:number;steps:number;immediate:boolean};members:Member[];lines:{slot:number;body:string;turn:number;harness?:Harness}[]};
export const letter=(i:number)=>String.fromCharCode(65+i);
export type Job = {task?:number;outcome?:string;preview?:string;staged?:boolean;review?:number; extract?:boolean;flow?:number;run?:number;node?:string;slot?:number;anchor?:number; turn: number; session: number; state: State; harness: Harness };
export type CodexStatus = {
  phase:"connecting"|"handoff"|"waiting"|"thinking"|"tool"|"retrying"|"fallback"|"replying"|"done";
  transport:"http"|"fallback"|"native"; reused:boolean; forked:boolean;
  readyMs:number|null; firstMs:number|null; elapsedMs:number; retries:number;
};
export type Todo={id:string;step:string;status:string;source:string;turn?:number;suggestion?:{source:string;status:string;turn:number}};
export type QueueItem={mission?:number;turn:number;prompt:string;harness:string;state:State;pos:number;plan:number;options:Turn["options"]};
export type Rescue={session:number;turn:number;prompt:string;title:string;harness:string;target:string;state:State;reason:string;access?:Access;model?:string};
export type Turn = Omit<Job, "session"> & {
  waitingReason?: RunWaitingReason | null;
  interruptedEpoch?: number;
  deliveryResult?:{ok:number;empty:number;skipped:number};
  assessment?:number;criteria?:number;dispatchOrder?:number;recovery?:{target:string;resolved:number;successor?:number};steps?:{status:string;step:string}[];streamCursor?:number;written?:number;checks?:number;passed?:number;steer?:boolean;round?:Group;codex?:CodexStatus|null;
  elapsed?:number; usage?:number; cuts?:{id:number;at:number}[]; deltaChars?:number; streamText?:string; options:{policy?:Policy;mission?:number;terminal?:string;staged?:boolean;moved?:boolean;exclude?:string[];submitted?:string;images?:string[];refs?:{id:number;live:boolean}[];route?:Route;access?:Access;model?:string;effort?:string};prompt: string; error: string | null; partial?: string; cancel_requested: number; plan_mode: number;
  handoff: {
    mode: "new" | "resume" | "verbatim" | "compressed";
    items?: number;
    transferred: number[];
    summary?: string;
    fromAgent?: string;
    toAgent?: string;
    rulesCount?: number;
    memoryIds?: string[];
    runUuid?: string;
    diffFilesCount?: number;
  } | null;
  failoverOffer?: FailoverOfferEvent | null;
};
type Message = { turn: number; seq: number; role: "user" | "assistant" | "question" | "answer" | "guidance" | "tool"; body: string; tag?: string | null };
export type Variant={original:number;turn:number;session:number};
export type Guidance={id:number;turn:number;body:string;state:"queued"|"sent"|"accepted"|"unknown"|"expired"|"rejected"};
export type InteractionActivity={id:number;turn:number;kind:"interaction";data:{phase:string;request:number|null;label:string}};
type Goal={id:number;title:string;running:number;turns:number[];flows:number[];reviews:number[]};
type GoalView={current:number;epoch:number;items:Goal[];suggestion?:{turn:number;title:string}};
export type ReviewRef={id:string;rev:number;batch:string;snapshot:true};
export type IssuePick={anchor:number;rev:number;group:number;batch:string;id:string;position:number;issue:{path:string;line:number;message:string};harness:string;stale:boolean;state?:string};
type Detail = Session & {goals?:GoalView;queue:{token:string;entries:QueueItem[]};tasks:{rev:number;items:Todo[]};policy:{mode:string;target:string;rev:number};versions:Variant[];guidance:Guidance[];kept:number[];capacities:{model:string;harness:string;usage:{used?:number;window?:number;model?:string}}[]; activity:(Activity|InteractionActivity)[]; turns: Turn[]; messages: Message[]; bindings: { harness: Harness; cursor: number }[] };
export type Field = {
  interaction?:"confirmation"|"form"|"input"|"project";blocking?:boolean;
  message?:string;source?:string;target?:string;computerUse?:boolean;
  type?:"boolean"|"string"|"integer"|"number";required?:boolean;description?:string;
  minimum?:number;maximum?:number;minLength?:number;maxLength?:number;
  kind?:"command"|"write"|"git";cwd?:string;project?:string;argv?:string[];patch?:string; id: string; question: string; options?: { label: string; description?: string }[]; multi: boolean; free: boolean };
export type Question = Job & {goalTitle?:string; id: number; attentionId?: string; title: string; prompt: string; fields: Field[] };
export type Checkpoint={id:number;at:number;kind:string;title:string;seq:number;files:number;roots:string[];skipped:number};
type Desk={id:string;places:{name:string;id:string;waiting:number;questions?:Question[]}[];projects:string[];points:Checkpoint[];links:{session:number;path:string}[];branches:{parent:number;session:number;seq:number;kind:string;point?:number}[];advice:{ask:string;text:string;question:number;state:string}[]};
type Snapshot = {coordination?:Coordination;rescues:Rescue[];reviews:Review[];desk:Desk;hub:Agent[]; opened?:string;automation:AutomationData; pendingMemory:MemoryEntry[];work:Work;decisions:Group[];
  sessions: Session[]; active: Job[]; current: Detail | null; inbox: Question[];
  worker: boolean; draining: boolean; tools: Record<Harness | "node" | "sdk" | "runtime", boolean>;
};
export type Choice = { harness: Harness; plan: boolean };
export type RepoWorktree = { path: string; branch: string; current: boolean };
export type RepoBrief = {
  isRepo: boolean;
  branch?: string;
  head?: string;
  dirty?: boolean;
  isWorktree?: boolean;
  branches?: string[];
  worktreeBranches?: string[];
  worktrees?: RepoWorktree[];
};

export const nameOf = (h: Harness) => h==="auto"?tr("自动","Auto"):Object.prototype.hasOwnProperty.call(labels,h)?labels[h]:h;
const outcomeNames:Record<string,string>={check:"本机验证",extract:"提取标准",review:"分工审查",merge:"汇总意见",fix:"定向修复",discuss:"只读讨论"};
export const jobName=(j:Job)=>j.outcome==="check"?outcomeNames.check:
  (j.outcome?outcomeNames[j.outcome]+" · ":j.review?"持续审查 · ":j.extract?"提取记忆 · ":"")+nameOf(j.harness);
export const jobDestination=(j:Job)=>j.task&&(j.outcome==="review"||j.outcome==="merge")?"审查":
  j.task&&(j.outcome==="extract"||j.outcome==="check")?"验收":"会话";
export const folderName = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() || path;
export const states: Record<State, string> = {
  get queued() { return tr("排队中", "Queued"); },
  running:"正在执行", waiting:"等待回答", done:"已完成", failed:"执行失败",
  unknown:"结果待核实", blocked:"队列已暂停", cancelled:"已停止",
  get interrupted() { return tr("已中断", "Interrupted"); },
};
const initial: Snapshot = {rescues:[],reviews:[],desk:{id:"",places:[],projects:[],points:[],links:[],branches:[],advice:[]},hub:[], automation:{rules:[],notes:[],login:false,notify:0,paused:0}, pendingMemory:[],work:emptyWork,decisions:[], sessions: [], active: [], current: null, inbox: [], worker: false, draining: false,
  tools:{codex:false,claude:false,node:false,sdk:false,runtime:false} };

export async function request<T>(op: string, args: object = {}): Promise<T> {
  return v2Request<T>(op, args);
}

export const epoch=signal(0);
let landing:Page="chat";
export function client() {
  const data = signal(initial), ready = signal(false), error = signal(""), pending = signal(false);
  const mergeFailure = signal<MergeFailure>();
  function handleMergeError(e: unknown, scope: Parameters<typeof mergeFailureFromError>[1]) {
    const failure = mergeFailureFromError(e, scope);
    if (failure) mergeFailure.set(failure);
    else error.set((e instanceof Error ? e.message : String(e)).replace(/token=[a-f0-9]{64}/g, "token=…"));
  }
  const coordination=computed<Coordination>(()=>data().coordination||{runs:[],records:[],pending:[]});
  const attention=computed(()=>coordination().runs.filter(needsAction));
  const missionOpen=signal(false),policy=signal<Policy|null>(null);
  function mission(action:string,args:object={},done?:(value:any)=>void){
    void act("mission",{action,session:sid(),goal:goalId(),...args},value=>{
      if(page()==="inbox")inboxResult.set(action==="clarify"?"已发出追问，收到解释后可继续处理":"已处理");
      done?.(value);
    });
  }
  const explicit=signal(false);
  function clearPolicy(){missionOpen.set(false);policy.set(null)}
  const policyConflict=computed(()=>{
    const s=policy();if(!s)return "";
    if(multi())return "持续任务只能由一位主执行者发起。移除本次设置后可以并行。";
    if(staging()||lineDraft()||choice().plan)return "当前操作无法同时使用本次运行设置。";
    if(!["codex","claude"].includes(target())||!s.allowed.includes(target()))return "当前执行者不在本次允许范围内。";
    if(!["read","ask"].includes(access()))return "持续任务只支持只读或询问权限。";
    if(s.reviewer===target()&&s.independent)return "实施者不能审查自己的修改，请重新指定审查者。";
    if(s.profileRoot&&s.profileRoot!==cwd())return "当前项目已变化，请重新选择项目或移除本次设置。";
    return "";
  });
  function executionPolicy(){
    const p=policy();
    return p?{...p,access:p.depth==="chat"?"read":access()}:undefined;
  }
  const organizer=signal(""),staging=signal(false);
  const calloutKey = "home.harnessCallout.dismissed";
  const showHarnessCallout = signal<boolean | undefined>(undefined);
  void Storage.getItem(calloutKey).catch(()=>null).then(value=>{
    if(showHarnessCallout()===undefined) showHarnessCallout.set(!value);
  });
  function dismissHarnessCallout() {
    showHarnessCallout.set(false);
    void Storage.setItem(calloutKey,"1").catch(e=>console.warn("无法保存引导状态",e));
  }
  const deskTab=signal("项目"),cut=signal(0),point=signal(0);
  const desk=computed(()=>data().desk);
  const here=computed(()=>desk().places.find(p=>p.id===desk().id)?.name||"个人");
  const elsewhere=computed(()=>desk().places.filter(p=>p.id!==desk().id&&p.waiting>0));
  function manage(tab="项目",seq=0,id=0){deskTab.set(tab);cut.set(seq);point.set(id);go("desk");}
  const page = signal<Page>(landing), sid = signal(0), project = signal<string|null>(null);
  const side = signal(true);
  const choice = signal<Choice>({harness:"codex", plan:false});
  const teams=signal<Record<number,Instance[]>>({}),mode=signal<"compare"|"talk">("compare"),index=signal(0);
  const team=computed(()=>teams()[sid()]??[]),multi=computed(()=>team().length>1);
  const instance=computed(()=>team()[index()]);
  const modes=new Map<number,"compare"|"talk">();
  const wf=flowState(()=>data().work,()=>sid());
  const decisions=computed(()=>data().reviews.filter(r=>r.state==="decision"));
  function asking(id:number){return desk().advice.some(a=>a.question===id&&activeAdvice(a.state))}
  const attentionRevision = signal(0);
  const attentionItems = computed<AttentionItem[]>(() => {
    data();
    attentionRevision();
    return v2AttentionSnapshot().items;
  });
  const badge = computed(() => {
    data();
    attentionRevision();
    return v2AttentionSnapshot().actionableCount;
  });
  const unreadActivity = computed(() => {
    data();
    attentionRevision();
    return v2AttentionSnapshot().unreadActivityCount;
  });
  const threadAttention = computed<AttentionItem[]>(() => {
    data();
    attentionRevision();
    return sid() ? v2AttentionForThread(sid()) : [];
  });
  const hasRequests = computed(() => badge() > 0);
  const activeRoomId = signal<string>("");
  const activeCompareRunId = signal<string>("");
  const activeCompareSubTab = signal<number>(0);
  const activeWorkflowRunId = signal<string>("");
  const focusedWorkflowNodeKey = signal<string>("");
  const activeLivingPlan = signal<LivingPlanDraft | null>(null);
  const sandboxAutoAllow = signal<boolean>(true);
  const steerBanner = signal<string>("");
  const flowRevision = signal<number>(0);
  const resumeRequests = signal<Record<string, { epoch: number; pending: boolean; error?: string }>>({});

  async function resumeRun(runId: string, epoch: number, fromInbox: boolean) {
    const run = v2LatestRun(runId);
    if (!run || run.status !== "interrupted" || run.shape === "discuss" ||
        run.run_epoch !== epoch || resumeRequests()[runId]?.pending) return;
    resumeRequests.update((all) => ({ ...all, [runId]: { epoch, pending: true } }));
    let error: string | undefined;
    try {
      await v2RunResume(runId);
      if (fromInbox && page() === "inbox") inboxResult.set(tr("任务已续跑", "Run resumed"));
    } catch (err) {
      if (err instanceof DaemonRpcError) {
        const { code, detail } = err.rpcError;
        switch (detail) {
          case "thread busy or no saved attempts":
            error = tr("会话正忙或没有保存的执行记录。", "This session is busy or has no saved attempts.");
            break;
          case "return the borrowed workflow from chat before resuming":
            error = tr("请先从对话中归还工作流。", "Return the workflow from chat first.");
            break;
          case "missing or obsolete checkpoint":
            error = tr("断点已失效或丢失，请刷新会话。", "The checkpoint is missing or outdated. Refresh the session.");
            break;
          case "workspace directory missing":
          case "missing or unmanaged execution directory":
            error = tr("找不到原工作区或受管工作树，请检查目录。", "Check that the original workspace and managed worktree are available.");
            break;
          case "frozen workflow changed":
          case "missing frozen workflow":
            error = tr("原工作流定义已更改或丢失。", "The saved workflow definition has changed or is missing.");
            break;
          default:
            error = errorMessage(code);
        }
      } else {
        error = err instanceof Error ? err.message : String(err);
      }
      // A second window may have claimed this checkpoint while the request was in flight.
      await v2CheckInterruption(run.thread_id, runId).catch(() => {});
    } finally {
      resumeRequests.update((all) => {
        const next = { ...all };
        if (error) next[runId] = { epoch, pending: false, error };
        else delete next[runId];
        return next;
      });
    }
  }
  const rollbackRequest = signal<ThreadRollbackParams | null>(null);

  function openOverviewPanel() {
    show("overview");
  }

  function openDiscussionRoom(roomId: string) {
    if (!roomId) return;
    activeRoomId.set(roomId);
    show("room");
    void v2DiscussionGet(roomId)
      .then(() => flowRevision.update((n) => n + 1))
      .catch(() => {});
  }

  function openComparePanel(runId: string, subTab = 0) {
    if (!runId) return;
    show("diff");
    activeCompareRunId.set(runId);
    activeCompareSubTab.set(subTab);
    nodeChange.set(undefined);
    compareId.set(0);
  }

  function openWorkflowRun(runId: string, nodeKey = "") {
    if (!runId) return;
    activeWorkflowRunId.set(runId);
    focusedWorkflowNodeKey.set(nodeKey);
    show("flow");
  }

  function openAttentionSource(item: AttentionItem) {
    if (pending()) return;
    const targetSession = v2SessionNumForThread(item.thread_id);
    const targetTurn = item.run_id ? v2TurnNumForRun(item.run_id) : 0;
    if (targetTurn > 0) {
      jumpTurn(targetSession, targetTurn, [targetTurn], "");
    } else {
      switchTo(targetSession);
    }
    // G11: Precise right-panel deep-link matching Inbox item type!
    let ev: Record<string, unknown> = {};
    try {
      ev = item.evidence_json ? (JSON.parse(item.evidence_json) as Record<string, unknown>) : {};
    } catch {
      ev = {};
    }
    if (typeof ev.room_id === "string" && ev.room_id) {
      openDiscussionRoom(ev.room_id);
    } else if (item.kind === "candidate_pick" && item.run_id) {
      openComparePanel(item.run_id);
    } else if (
      (item.kind === "human_gate" || ev.kind === "workflow_retry_exhausted") &&
      item.run_id
    ) {
      openWorkflowRun(item.run_id, typeof ev.node_key === "string" ? ev.node_key : "");
    }
  }
  const scrollOffsets=new Map<number,{y:number;turn:number;inset:number}>(),expanded=signal<Record<number,boolean>>({});
  const projectTabs=new Map<string,string>(),reviewsDraft=new Map<string,ReviewPolicy>();
  const humanDrafts=new Map<string,string>(),inboxKey=signal(""),inboxResult=signal("");
  const inboxLane=signal<"actionable"|"activity">("actionable"),inboxWorkspace=signal<string>("__all__"),inboxShowHistory=signal(false);
  const answers=new Map<string,{feedback:string;typed:Record<string,string>;picked:Record<string,string[]>;consult:string;ask:boolean}>();
  const activity=signal<"running"|"notifications">("running"),modelOpen=signal(false),showModel=signal(true),focusMode=signal(false);
  function setFocusMode(on:boolean){
    focusMode.set(on);
    if(on){panel.set(false);consoleOpen.set(false);}
  }
  const pages=signal<Page[]>([]),settingsTarget=signal({section:"",seq:0}),settingsSection=signal("");
  function back(){const stack=pages();go(stack.at(-1)||"chat",true)}
  const selectedAnswers=signal<Record<number,number>>({});
  function selectAnswer(g:Group,id:number){
    selectedAnswers.update(v=>({...v,[g.anchor]:id}));
    if(compareId()===g.anchor)compareMember.set(id);
  }
  const runningCount=computed(()=>runningTotal(data().active,data().worker));
  const compareId=signal(0),compareMember=signal(0);
  const draft = signal(""), queue = signal(false), chatView = signal(0);
  // The drawing preference is independent of the working model and its effort.
  // Only the choice is persisted. Resolve the source when a round actually starts.
  const drawingKey="legato.board.drawing";
  const follow={reasoning_effort:"low"};
  const drawing=signal<DrawingOptions>(follow);
  void Storage.getItem(drawingKey).then(raw=>{
    if(!raw||drawing()!==follow)return;
    const choice=JSON.parse(raw);
    if(typeof choice?.reasoning_effort==="string")
      drawing.set({model:typeof choice.model==="string"?choice.model:undefined,reasoning_effort:choice.reasoning_effort});
  }).catch(()=>{});
  function setDrawing(model:string|undefined,effort:string) {
    drawing.set({model,reasoning_effort:effort});
    void Storage.setItem(drawingKey,JSON.stringify(drawing())).catch(e=>console.warn(e));
  }
  function drawingOptions():DrawingOptions {
    const choice=drawing();
    if(!choice.model)return choice;
    const binding=v2AgentInfoForUi("codex")?.active_binding;
    return {...choice,binding:binding?.mode==="legato_gateway"?binding:{mode:"native_official"}};
  }
  const drafts = new Map<number,string>(), targets = new Map<number,Choice>();
  const editing=signal<{session:number;turn:number;text:string;restored?:boolean}|null>(null);
  const location=signal<{session:number;turn:number;matches:number[];query:string}|null>(null);
  function jumpTurn(session:number,turn:number,matches=[turn],query=""){
    if(pending())return;
    if(session!==sid()||page()!=="chat")switchTo(session);
    location.set({session,turn,matches,query});
  }
  const goalMap=signal<Record<number,number>>({});
  const goalTitle=signal(""),goalId=computed(()=>goalMap()[sid()]||0);
  const candidates=signal<IssuePick[]>([]),resolved=signal<IssuePick|null>(null);
  const matchKey=signal("");
  const current = computed(() => data().current?.session === sid() ? data().current : null);
  const jobs = computed(() => data().active.filter(j => j.session === sid()&&!j.flow&&!j.extract&&!j.review));
  const selected = computed(() => data().sessions.find(s => s.session === sid()));
  const busy = computed(() => jobs().length > 0 || !!current()?.turns.some(t=>t.round && ["queued","running"].includes(t.round.state)));
  const latest=computed(()=>current()?.turns.findLast(t=>owner(t.turn)===goalId())?.round);
  const compareGroup=computed(()=>current()?.turns.find(t=>t.turn===compareId())?.round);
  function compareFiles(g:Group,m:Member){if(g.session!==sid())switchTo(g.session);show("diff");nodeChange.set(undefined);compareId.set(g.anchor);selectAnswer(g,m.session);}
  const target = computed(() => choice().harness);
  const tools = computed(() => data().tools);
  const agents=computed(()=>data().hub.filter(h=>h.usable||h.id==="codex"||h.id==="claude").map(h=>h.id));
  const choices=computed(()=>[...agents(),"auto"]);
  const unavailable = (h: Harness) =>
    h === "auto"
      ? (agents().some((id) => id !== "legato-demo" && !!tools()[id]) || tools().auto ? "" : tr("暂无可用执行者", "No ready agent available"))
      : !tools()[h] ? agentStateName(data().hub.find(a=>a.id===h)?.state) :
        h === "claude" && !tools().node ? tr("缺少 Node.js","Missing Node.js") :
        h === "claude" && !tools().sdk ? tr("缺少 Agent SDK","Missing Agent SDK") : "";
  const missing = computed(() => !ready() ? "" : team().map((x,i)=>{const reason=unavailable(x.harness);return reason?letter(i)+" · "+nameOf(x.harness)+" · "+reason:""}).find(Boolean)||unavailable(target()) ||
    (!data().worker && !tools().runtime ? tr("未找到 Runtime", "Runtime not found") : ""));
  const cwd=computed(()=>sid()?(selected()?.cwd??null):project());
  const editorPositions=new Map<string,{line:number;column:number}>();
  const editors=signal<Record<string,SourceFile>>({});
  const editKey=signal(""),jump=signal<{root:string;path:string;line:number;version?:number;issue?:string}|null>(null);
  function locate(root:string,path:string,line=1,version?:number,issue?:string){
    if(!cwd())return;
    jump.set({root,path,line,version,issue});show("files");
  }
  const focusEvent=signal(0);
  type ResultPlace={turn:number;tab:string;scope:string;written:number;split:boolean;offset?:number};
  const resultPulse=signal(0);
  const resultPlaces=signal<Record<number,ResultPlace>>({});
  const resultPlace=computed(()=>resultPlaces()[sid()]||{turn:0,tab:"修改",scope:"turn",written:0,split:false,offset:0});
  function rememberResult(patch:Partial<ResultPlace>){
    const next={...resultPlace(),...patch};resultPlaces.set({...resultPlaces(),[sid()]:next});
  }
  function openJob(j:Job){
    if(pending())return;
    switchTo(j.session);
    const to=jobDestination(j);
    if(j.task&&to!=="会话")openResult(j.task,to);
  }
  function openResult(turn:number,tab="修改"){
    rememberResult(resultPlace().turn===turn?{tab}:{turn,tab,scope:"turn",written:0,offset:0});
    show("diff");compareId.set(0);nodeChange.set(undefined);focusEvent.set(0);
  }
  const panel=signal(false), floating=signal(false), tab=signal<Tab>("files"), archives=signal(false);
  const library=signal(blank),projectRoot=signal(""),inspect=signal(false),excluded=signal<string[]>([]),receipt=signal<Receipt|null>(null);
  const memoryCapture=signal<MemoryCaptureSeed|null>(null);
  const memoryFocusId=signal<string|null>(null);
  const memoryToast=signal<string>("");
  function openMemoryCapture(seed:MemoryCaptureSeed){memoryCapture.set(seed);}
  function closeMemoryCapture(restoreDraft=false){
    const cur=memoryCapture();
    memoryCapture.set(null);
    if(restoreDraft&&cur?.restoreDraftOnCancel&&!draft().trim()){draft.set(cur.restoreDraftOnCancel);}
  }
  function notifyMemorySaved(msg:string){
    memoryToast.set(msg);
    setTimeout(()=>{if(memoryToast()===msg)memoryToast.set("")},3000);
  }
  function openMemoryItem(memoryId?:string){
    memoryFocusId.set(memoryId||null);
    openSettings("记忆");
  }
  const inspectVisible=computed(()=>panel()&&tab()==="context"&&page()==="chat");
  const flowVisible=computed(()=>panel()&&tab()==="flow"&&page()==="chat");
  const suggestFlow=computed(()=>!multi()&&!choice().plan&&!policy()&&wf.intent()===-1&&plannerText(draft())&&/#(?:codex|claude|kimi|opencode|pi|dsh|antigravity)\b|^\s*(?:创建|编排|生成)工作流/i.test(draft()));
  const planning=computed(()=>wf.intent()>=0||(!policy()?.depth&&(wf.intent()===-1&&!staging()&&!multi()&&!choice().plan&&/^\s*\/workflow\b/i.test(draft()))));
  const maximized=signal(false),terminalWindow=signal(false),forceSide=signal(false);
  const visiblePanel=computed(()=>panel()&&page()==="chat"&&!floating());
  const visibleSide=computed(()=>side()&&(!visiblePanel()||forceSide()||windowSize().width>=1192)&&!(visiblePanel()&&maximized()));
  const compactPanel=computed(()=>visiblePanel()&&maximized());
  const changes=computed(()=>current()?.activity.filter((a):a is Activity=>a.kind==="diff")??[]);
  const execution=computed(()=>executionIndex(current()?.activity||[],current()?.turns||[]));
  const events=()=>execution().events;
  const feedback=(turn:number)=>execution().byTurn.get(turn);
  const repoPage=signal("变更"),consoleOpen=signal(false),launcher=signal(""),panelWidth=signal(0);
  const dockLeft=signal(false),dockHeight=signal(248),commitJump=signal("");
  const layouts=signal<Record<string,{left:boolean;width:number;height:number;tab:Tab;repo:string}>>({});
  const layout=()=>({left:dockLeft(),width:panelWidth(),height:dockHeight(),tab:tab(),repo:repoPage()});
  function rememberLayout(){
    const old=cwd();if(old)layouts.set({...layouts(),[old]:layout()});
  }
  function applyLayout(root?:string|null){
    const next=root?layouts()[root]:undefined;
    dockLeft.set(next?.left||false);panelWidth.set(next?.width||0);dockHeight.set(next?.height||248);
    tab.set(next?.tab||"files");repoPage.set(next?.repo||"变更");commitJump.set("");
  }
  const availableWidth=()=>windowSize().width-(visibleSide()?244:0);
  // Keep a readable conversation. The work pane shrinks first. Only an explicit maximize covers the chat.
  const splitRoom=()=>{
    const room=availableWidth();
    const maxPanel=Math.max(168,room-320);
    const minPanel=Math.min(248,maxPanel);
    return {room,minPanel,maxPanel};
  };
  const paneSize=computed(()=>{
    const {room,minPanel,maxPanel}=splitRoom();
    if(compactPanel())return room;
    const preferred=panelWidth()||Math.round(room*.46);
    return Math.min(maxPanel,Math.max(minPanel,preferred));
  });
  const chatWidth=computed(()=>availableWidth()-(visiblePanel()?paneSize():0));
  const trail=signal<Place[]>([]);
  const nodeChange=signal<ChangeRef|undefined>(undefined);
  const nodePatch=computed(()=>{
    const ref=nodeChange();
    if(!ref)return;
    const step=wf.items().find(f=>f.id===ref.flow)?.runs.find(r=>r.id===ref.run)?.steps[ref.node];
    const e=step?.evidence?.[ref.index];
    if(!step||e?.kind!=="diff"||!e.body)return;
    const patch=e.body.slice(Math.max(0,e.body.indexOf("--- ")));
    const path=patch.match(/^\+\+\+ b\/(.+)$/m)?.[1]||"";
    return {title:step.title,path,root:step.project||cwd(),patch};
  });
  function openPatch(index:number){
    const change={flow:wf.fid(),run:wf.run()?.id||0,node:wf.selection(),index};
    show("diff");compareId.set(0);nodeChange.set(change);
  }
  const position=():Place=>({change:nodeChange(),tab:tab(),event:focusEvent(),group:compareId(),member:compareMember(),file:editKey(),repo:repoPage(),roomId:activeRoomId(),compareRunId:activeCompareRunId(),workflowRunId:activeWorkflowRunId(),workflowNodeKey:focusedWorkflowNodeKey()});
  function visit(next:Tab){
    error.set("");
    tab.set(next);inspect.set(next==="context");wf.open.set(next==="flow");panel.set(true);
    if(next==="context")void readLibrary();
  }
  function restorePlace(p:Place){
    nodeChange.set(p.change);focusEvent.set(p.event);compareId.set(p.group);compareMember.set(p.member);
    activeRoomId.set(p.roomId||"");activeCompareRunId.set(p.compareRunId||"");
    activeWorkflowRunId.set(p.workflowRunId||"");focusedWorkflowNodeKey.set(p.workflowNodeKey||"");
    if(p.tab==="files")editKey.set(p.file);
    if(p.tab==="git")repoPage.set(p.repo);
    visit(p.tab);
  }
  function show(next:Tab,event=0){
    error.set("");
    if(page()!=="chat")go("chat");
    if(["files","git"].includes(next)&&!cwd()){error.set("选择项目后可打开文件和 Git。");return}
    if(!panel())reflow(dropBox,210);
    const prev=panel()||tab()===next?trail():[],prior=prev.find(p=>p.tab===next);
    trail.set(panel()?pushTrail(prev,position(),next):prev);
    if(prior&&!event)restorePlace(prior);else visit(next);
    if(next==="diff"&&(!prior||event)){nodeChange.set(undefined);compareId.set(0);activeCompareRunId.set("")}
    if(event){
      focusEvent.set(event);compareId.set(0);
      const e=next==="diff"?changes().find(a=>a.id===event):undefined;
      if(e)rememberResult({turn:e.turn,tab:"修改",scope:"turn",written:0,offset:0});
    }
  }
  function returnTool(){
    const last=trail().at(-1);
    if(!last){closePanel();return}
    trail.set(trail().slice(0,-1));restorePlace(last);
  }
  function closePanel(){
    if(panel()){fadeOut(115);reflow(dropBox,190)}
    error.set("");
    maximized.set(false);floating.set(false);forceSide.set(false);panel.set(false);wf.open.set(false);inspect.set(false);
  }
  function togglePanel(){
    if(floating()){floating.set(false);return}
    if(panel()){closePanel();return}
    visit(!cwd()&&["git","files"].includes(tab())?"flow":tab())
  }
  const view=()=>({place:position(),stack:trail(),open:panel(),file:editKey(),layout:layout(),expanded:maximized(),dock:consoleOpen(),
    flow:wf.fid(),version:wf.version(),run:wf.runId(),node:wf.selection(),sub:wf.tab(),intent:wf.intent(),excluded:excluded(),receipt:receipt(),index:index()});
  const views=new Map<number,ReturnType<typeof view>>();
  function resumeView(id:number){
    const old=views.get(id);
    closePanel();terminalWindow.set(false);modelOpen.set(false);consoleOpen.set(!!old?.dock);trail.set(old?.stack||[]);
    nodeChange.set(old?.place.change);editKey.set(old?.file||"");wf.version.set(0);wf.runId.set(0);
    activeLivingPlan.set(null);
    if(!old){
      activeRoomId.set("");activeCompareRunId.set("");activeWorkflowRunId.set("");focusedWorkflowNodeKey.set("");
      tab.set(cwd()?"overview":"overview");
      return;
    }
    wf.select(old.flow,old.run,old.version,true);wf.selection.set(old.node);wf.intent.set(old.intent);
    wf.tab.set(old.sub==="impact"?"map":old.sub);wf.open.set(false);
    excluded.set(old.excluded);receipt.set(old.receipt);
    panelWidth.set(old.layout.width);dockLeft.set(old.layout.left);dockHeight.set(old.layout.height);repoPage.set(old.layout.repo);
    tab.set(old.place.tab);compareId.set(old.place.group);compareMember.set(old.place.member);focusEvent.set(old.place.event);
    if(old.open){restorePlace(old.place);maximized.set(old.expanded)}
    else {activeRoomId.set(old.place.roomId||"");activeCompareRunId.set(old.place.compareRunId||"");activeWorkflowRunId.set(old.place.workflowRunId||"");focusedWorkflowNodeKey.set(old.place.workflowNodeKey||"");}
  }

  const key=()=>[sid(),cwd(),target()].join(":");
  const permKey=(h:Harness)=>[sid(),cwd(),h].join(":");
  const wsPermKey=(path:string,ctx:PermissionContextKind,h:Harness)=>[path,ctx,h].join(":");
  const projectPrefs=signal<Record<string,Access>>({});
  const wsHarnessPerms=signal<Record<string,WorkspaceHarnessPermission>>({});
  const nativePermOverrides=signal<Record<string,NativePermissionSelection>>({});
  const smartAssistOverrides=signal<Record<string,boolean>>({});
  const overrides=signal<Record<string,Access>>({});
  const permissionContextKind=computed<PermissionContextKind>(()=>
    (multi()&&mode()==="compare")||v2DefaultIsolation()==="worktree_cow"?"worktree":"workspace"
  );
  function schemaFor(h:Harness):HarnessPermissionSchema|undefined{
    const hubMatch=data().hub.find(a=>a.id===h)?.permissionSchema;
    return hubMatch??v2AgentInfoForUi(h)?.permission_schema;
  }
  function capabilitiesFor(h:Harness):AgentCapabilities|undefined{
    const hubMatch=data().hub.find(a=>a.id===h)?.agentCapabilities;
    return hubMatch??v2AgentInfoForUi(h)?.capabilities;
  }
  function riskTierOf(h:Harness,sel:NativePermissionSelection):PermissionRiskTier{
    const schema=schemaFor(h);
    if(sel.kind==="follow_cli_default"){
      if(schema?.kind==="tool_set")return "full_access";
      const dim=schema?.dimensions?.[0];
      const defOpt=dim?.options.find(o=>o.is_cli_default||o.id===dim.default_option_id);
      return defOpt?.risk_tier??"interactive";
    }
    if(sel.kind==="mode"){
      const opt=schema?.dimensions?.[0]?.options.find(o=>o.id===sel.mode_id);
      if(opt)return opt.risk_tier;
      const lower=sel.mode_id.toLowerCase();
      if(lower==="plan"||lower.startsWith("read")||lower==="dontask")return "read_only";
      if(lower.includes("bypass")||lower==="yolo"||lower.includes("danger"))return "full_access";
      if(lower.startsWith("accept")||lower.startsWith("auto")||lower==="build")return "auto_edit";
      return "interactive";
    }
    if(sel.kind==="dimensions"){
      const sb=sel.values["sandbox"]??"workspace-write";
      const ap=sel.values["approval_policy"]??"on-request";
      if(sb==="read-only")return "read_only";
      if(sb==="danger-full-access")return "full_access";
      return ap==="never"?"auto_edit":"interactive";
    }
    if(sel.no_builtin_tools||!sel.allowed_tools.length)return "read_only";
    if(sel.allowed_tools.some(t=>t.toLowerCase()==="bash"||t.toLowerCase()==="shell"))return "full_access";
    const readOnlySet=new Set(["read","grep","find","ls"]);
    if(sel.allowed_tools.some(t=>!readOnlySet.has(t.toLowerCase())))return "auto_edit";
    return "read_only";
  }
  function readOnlySelectionFor(h:Harness):NativePermissionSelection{
    const schema=schemaFor(h);
    if(!schema)return {kind:"mode",mode_id:"plan"};
    const roPreset=schema.presets.find(p=>p.risk_tier==="read_only");
    if(roPreset)return roPreset.selection;
    const roOpt=schema.dimensions?.[0]?.options.find(o=>o.risk_tier==="read_only");
    if(roOpt)return {kind:"mode",mode_id:roOpt.id};
    if(schema.kind==="tool_set")return {kind:"tool_set",allowed_tools:["read","grep","find","ls"],no_builtin_tools:false};
    return {kind:"mode",mode_id:"plan"};
  }
  function selectionForAccess(h:Harness,a:Access):NativePermissionSelection{
    const schema=schemaFor(h);
    if(a==="read")return readOnlySelectionFor(h);
    if(!schema)return {kind:"follow_cli_default"};
    const wantTier:PermissionRiskTier=a==="full"?"full_access":a==="auto"?"auto_edit":"interactive";
    const presetMatch=schema.presets.find(p=>p.risk_tier===wantTier);
    if(presetMatch)return presetMatch.selection;
    const dimOpt=schema.dimensions?.[0]?.options.find(o=>o.risk_tier===wantTier);
    if(dimOpt)return {kind:"mode",mode_id:dimOpt.id};
    if(schema.kind==="tool_set"){
      if(wantTier==="full_access")return {kind:"tool_set",allowed_tools:schema.available_tools.slice(),no_builtin_tools:false};
      return readOnlySelectionFor(h);
    }
    return schema.recommended_workspace_default;
  }
  function nativePermissionFor(h:Harness=target(),ctxKind:PermissionContextKind=permissionContextKind()):NativePermissionSelection{
    // Standalone chat can inspect the machine within Codex's read-only sandbox.
    if(h==="codex"&&!cwd()&&!choice().plan&&!multi()&&!policy()){
      return {kind:"dimensions",values:{sandbox:"read-only",approval_policy:"on-request"}};
    }
    if(!cwd()||choice().plan||(multi()&&mode()==="talk"))return readOnlySelectionFor(h);
    if(multi()){
      const member=team().find((m,idx)=>m.harness===h&&(h!==target()||idx===index()));
      if(member?.nativePermission)return member.nativePermission;
    }
    const ov=nativePermOverrides()[permKey(h)];
    if(ov)return ov;
    const path=cwd();
    if(path){
      const saved=wsHarnessPerms()[wsPermKey(path,ctxKind,h)];
      if(saved)return saved.selection;
    }
    const schema=schemaFor(h);
    if(schema){
      return ctxKind==="worktree"?schema.recommended_worktree_default:schema.recommended_workspace_default;
    }
    return {kind:"follow_cli_default"};
  }
  function smartRiskAssistFor(h:Harness=target(),ctxKind:PermissionContextKind=permissionContextKind()):boolean{
    if(multi()){
      const member=team().find((m,idx)=>m.harness===h&&(h!==target()||idx===index()));
      if(typeof member?.smartRiskAssist==="boolean")return member.smartRiskAssist;
    }
    const ov=smartAssistOverrides()[permKey(h)];
    if(typeof ov==="boolean")return ov;
    const path=cwd();
    if(path){
      const saved=wsHarnessPerms()[wsPermKey(path,ctxKind,h)];
      if(saved)return saved.smart_risk_assist;
    }
    return true;
  }
  function setNativePermission(sel:NativePermissionSelection,harnessOverride?:Harness){
    const h=harnessOverride??target();
    const tier=riskTierOf(h,sel);
    const compatAccess:Access=tier==="read_only"?"read":tier==="full_access"?"full":tier==="auto_edit"?"auto":smartRiskAssistFor(h)?"smart":"ask";
    if(multi()&&!harnessOverride){
      tune({nativePermission:sel,access:compatAccess});
    }else if(multi()&&harnessOverride){
      const idx=team().findIndex(m=>m.harness===harnessOverride);
      if(idx>=0){
        teams.set({...teams(),[sid()]:team().map((m,i)=>i===idx?{...m,nativePermission:sel,access:compatAccess}:m)});
      }
    }else{
      nativePermOverrides.set({...nativePermOverrides(),[permKey(h)]:sel});
      overrides.set({...overrides(),[permKey(h)]:compatAccess});
    }
  }
  function setSmartRiskAssist(enabled:boolean,harnessOverride?:Harness){
    const h=harnessOverride??target();
    if(multi()&&!harnessOverride){
      tune({smartRiskAssist:enabled});
    }else if(multi()&&harnessOverride){
      const idx=team().findIndex(m=>m.harness===harnessOverride);
      if(idx>=0){
        teams.set({...teams(),[sid()]:team().map((m,i)=>i===idx?{...m,smartRiskAssist:enabled}:m)});
      }
    }else{
      smartAssistOverrides.set({...smartAssistOverrides(),[permKey(h)]:enabled});
    }
  }
  async function loadWorkspaceHarnessPerms(path:string){
    if(!path)return;
    try{
      const list=await v2WorkspaceGetHarnessPermissions(path);
      if(stopped)return;
      const next={...wsHarnessPerms()};
      for(const row of list){
        const uiId=row.agent_id==="agy"?"antigravity":row.agent_id;
        next[wsPermKey(path,row.context_kind,uiId)]=row;
      }
      wsHarnessPerms.set(next);
    }catch{}
  }
  effect(()=>{
    const path=cwd();
    if(!path)return;
    queueMicrotask(()=>{if(!stopped)void loadWorkspaceHarnessPerms(path);});
  });
  const access=computed<Access>(()=>{
    if(!cwd()||choice().plan||(multi()&&mode()==="talk"))return "read";
    const h=target();
    if(h==="auto"){
      const ov=overrides()[key()];
      return ov??projectPrefs()[cwd()!]??"smart";
    }
    const sel=nativePermissionFor(h);
    const tier=riskTierOf(h,sel);
    if(tier==="read_only")return "read";
    if(tier==="full_access")return "full";
    if(tier==="auto_edit")return "auto";
    return smartRiskAssistFor(h)?"smart":"ask";
  });
  const permission=(a:Access)=>{
    const h=target();
    if(h==="auto"){
      overrides.set({...overrides(),[key()]:a});
      return;
    }
    const sel=selectionForAccess(h,a);
    setNativePermission(sel);
    if(a==="smart")setSmartRiskAssist(true);
    else if(a==="ask")setSmartRiskAssist(false);
  };
  async function rememberNativePermission(ctxKind:PermissionContextKind=permissionContextKind(),harnessOverride?:Harness){
    const path=cwd();
    const h=harnessOverride??target();
    if(!path||h==="auto")return false;
    const sel=nativePermissionFor(h,ctxKind);
    if(riskTierOf(h,sel)==="full_access")return false;
    const smart=smartRiskAssistFor(h,ctxKind);
    try{
      const saved=await v2WorkspaceSetHarnessPermission(path,ctxKind,h,sel,smart);
      if(!stopped){
        wsHarnessPerms.set({...wsHarnessPerms(),[wsPermKey(path,ctxKind,h)]:saved});
      }
      return true;
    }catch(e){
      if(!stopped)error.set((e as Error).message);
      return false;
    }
  }
  const remember=()=>{
    void rememberNativePermission(permissionContextKind());
  };
  const configs=signal<Record<string,{model:string;effort:string}>>({});
  const previousModel=(h:Harness)=>configs()[[sid(),cwd(),h].join(":")]??{model:"",effort:""};
  const config=computed(()=>({model:instance()?.model??configs()[key()]?.model??"",effort:instance()?.effort??configs()[key()]?.effort??""}));
  type SeatTune={model:string;effort:string;once:boolean;base:{model:string;effort:string}};
  const seatTunes=signal<Record<string,SeatTune>>({});
  const seatKey=(h:Harness,n:number)=>[sid(),h,n].join(":");
  function tuneSeat(h:Harness,n:number,next:Partial<Pick<SeatTune,"model"|"effort"|"once">>){
    const key=seatKey(h,n);
    const cur=seatTunes()[key]??{...previousModel(h),once:false,base:previousModel(h)};
    const value={...cur,...next,base:cur.base};
    seatTunes.set({...seatTunes(),[key]:value});
    configs.set({...configs(),[[sid(),cwd(),h].join(":")]:value.once?value.base:{model:value.model,effort:value.effort}});
    if(!value.once&&!multi()&&h===target()&&n<=1)configure(value.model,value.effort);
  }
  const called=computed(()=>resolveMentions(draft(),agents().map(id=>({id,label:nameOf(id)})),target(),team(),previousModel,(h,n)=>seatTunes()[seatKey(h,n)]));
  const configure=(model:string,effort="")=>multi()?tune({model,effort}):configs.set({...configs(),[key()]:{model,effort}});
  function tune(changes:Partial<Instance>){
    teams.set({...teams(),[sid()]:team().map((m,i)=>i===index()?{...m,...changes}:m)});
  }
  function editInstance(i:number){
    const p=team()[i];if(!p||pending())return;
    index.set(i);choice.set({harness:p.harness,plan:false});queue.set(false);
  }
  // Membership is edited locally and applied when the picker closes outside.
  function recipients():Instance[]{
    if(multi())return team().slice();
    if(target()==="auto")return [];
    return [{...config(),harness:target(),access:access()}];
  }
  function newRecipient(h:Harness):Instance{
    const sel=nativePermissionFor(h);
    const tier=riskTierOf(h,sel);
    const smart=smartRiskAssistFor(h);
    const acc:Access=!cwd()||tier==="read_only"?"read":tier==="auto_edit"?"auto":smart?"smart":"ask";
    return {harness:h,...previousModel(h),access:acc,nativePermission:sel,smartRiskAssist:smart};
  }
  function applyRecipients(next:Instance[]){
    if(pending()||!next.length||next.length>4||next.some(m=>m.harness==="auto"))return;
    const first=next[0],keep=Math.max(0,next.indexOf(instance()));
    if(next.length===1){
      select(first.harness);
      configure(first.model,first.effort);
      permission(first.access==="full"?"ask":first.access);
      return;
    }
    if(access()==="full")permission("ask");
    resetRoute();modelOpen.set(false);error.set("");
    teams.set({...teams(),[sid()]:next.map(m=>({...m,access:!cwd()?"read":m.access==="full"?"ask":m.access}))});
    editInstance(keep);
  }
  function configureAt(i:number,model:string,effort=""){
    if(pending())return;
    if(!multi()){configure(model,effort);return}
    teams.set({...teams(),[sid()]:team().map((p,j)=>i===j?{...p,model,effort}:p)});
  }
  function allEfforts(level:string){
    if(pending()||!multi())return "";
    const {members,skipped}=groupTune(team(),level,catalog());
    teams.set({...teams(),[sid()]:members});
    return skipped.length?skipped.join("、")+" 保持不变":"";
  }
  function host(){
    const next=[instance(),...team().filter((_,i)=>i!==index())];
    teams.set({...teams(),[sid()]:next});editInstance(0);
  }
  function decide(g:Group,args:object,done?:()=>void){
    void act("round",{anchor:g.anchor,...args},(r:{selected?:Instance;goal:number})=>{
      if(r.selected&&!g.flow){
        const selected=r.selected;
        const source=scopeKey(g.session,undefined,r.goal);
        const saved=book.get(source);
        if(saved)book.set(source,{...saved,choice:{harness:selected.harness,plan:false},team:[],index:0,mode:"compare",
          config:{model:selected.model||"",effort:selected.effort||""},permission:selected.access==="read"?"read":"ask"});
        if(source!==scopeKey(g.session)){done?.();return}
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
  const catalogErrors=signal<Record<string,string>>({});
  const loadingIds=new Map<string,object>(),loadedAt=new Map<string,number>();
  const sources=new Map<string,string>();
  // Connection checks already persist a catalog. Reuse it on the first frame,
  // but don't replace a more recent native read on every chat snapshot.
  function syncCatalog(agents:Agent[],space:string){
    // Drop pending request tokens before seeding the new workspace. This also
    // invalidates old replies if we return to the original workspace quickly.
    if(space!==desk().id){
      sources.clear();loadedAt.clear();loadingIds.clear();
      catalog.set({});catalogErrors.set({});modelOpen.set(false);
    }
    const present=new Set(agents.map(a=>a.id));
    for(const h of sources.keys())if(!present.has(h)){
      sources.delete(h);loadedAt.delete(h);loadingIds.delete(h);
      catalog.set({...catalog(),[h]:undefined});
    }
    for(const a of agents){
      const h=a.id,stamp=JSON.stringify([a.path,a.args,a.usable,a.cap?.version,a.cap?.checked]);
      if(sources.get(h)===stamp)continue;
      sources.set(h,stamp);loadingIds.delete(h);loadedAt.delete(h);
      const saved=a.usable?a.cap?.models:undefined;
      catalog.set({...catalog(),[h]:saved});
      catalogErrors.set({...catalogErrors(),[h]:""});
      if(saved)loadedAt.set(h,(a.cap?.checked||0)*1000);
    }
    loading.set(loadingIds.size>0);
  }
  async function loadModels(h=target(),force=false){
    if(h==="auto"||loadingIds.has(h)||unavailable(h))return;
    const native=h==="codex"||h==="claude";
    if(!force&&catalog()[h]&&(!native||Date.now()-(loadedAt.get(h)||0)<180000))return;
    const token={},space=desk().id;
    loadingIds.set(h,token);loading.set(true);catalogErrors.set({...catalogErrors(),[h]:""});
    try{
      const rows=await request<Model[]>("models",{harness:h,_space:space});
      if(stopped||space!==desk().id||loadingIds.get(h)!==token)return;
      loadedAt.set(h,Date.now());
      catalog.set({...catalog(),[h]:(rows||[]).filter(x=>x.id&&x.title).map(m=>({...m,levels:m.levels||[]}))});
    }catch(e){if(!stopped&&space===desk().id&&loadingIds.get(h)===token)catalogErrors.set({...catalogErrors(),[h]:(e as Error).message})}
    finally{if(loadingIds.get(h)===token){loadingIds.delete(h);loading.set(loadingIds.size>0)}}
  }
  const modelSpace=computed(()=>desk().id);
  effect(()=>{
    if(!ready()||page()!=="chat")return;
    modelSpace();
    const ids=[...new Set(multi()?team().map(v=>v.harness):[target()])];
    // Defer model catalog fetch off the synchronous effect pass so signal writes never re-enter the graph.
    queueMicrotask(()=>{if(!stopped)for(const h of ids)void loadModels(h)});
  });
  function openModels(force=false){
    if(page()!=="chat"||pending())return;
    modelOpen.set(true);
    if(target()==="auto"&&!multi())return;
    for(const h of new Set(multi()?team().map(v=>v.harness):[target()]))void loadModels(h,force);
  }
  const materials=signal<Material[]>([]);
  const savedFiles=new Map<number,Material[]>();
  const into=signal(false);
  let dropBox:import("nsh").ViewRef|undefined;
  function composerBox(v:import("nsh").ViewRef){dropBox=v}
  async function drop(source:Citation,x:number,y:number){
    into.set(false);
    const box=await dropBox?.measure();
    if(!box||page()!=="chat")return;
    const point=box.pagePosition,size=box.bounds.size;
    if(x>=point.x&&x<=point.x+size.width&&y>=point.y&&y<=point.y+size.height)pin(source);
  }
  const refArgs=()=>materials().filter(m=>m.id).map(m=>({id:m.id,live:!!m.live}));
  const plain=()=>materials().filter(m=>!m.id&&!m.image);
  const images=()=>materials().flatMap(m=>m.image?[m.image]:[]);
  function addFiles(items:Material[]){
    const next=mergeMaterials(materials(),items);
    const pictures=next.filter(m=>m.image);
    if(pictures.length>8||pictures.reduce((n,m)=>n+(m.size||0),0)>8*1024*1024){error.set("最多 8 张图片，总计 8 MiB");return false;}
    if(next.reduce((n,x)=>n+x.text.length,0)>260000){error.set("引用内容过长，请减少文件或修改数量");return false;}
    if(next.length!==materials().length)reflow(dropBox);
    materials.set(next);error.set("");
    if(items.some(m=>m.image))void flushDraft();
    return true;
  }
  // The runtime accepts only IDs staged on this connection. Discarding an
  // unsuccessful import cannot affect a sent message or another workspace.
  async function discardImport(space:string,items:Material[]){
    const discard=items.flatMap(m=>m.image?[m.image]:[]);
    if(stopped||space!==desk().id||!discard.length)return;
    try{await request("media",{discard,_space:space})}
    catch(e){if(!stopped&&space===desk().id)error.set((e as Error).message)}
  }
  async function reuse(t:Turn,restoreInput=false){
    if(pending())return;
    const dest=sid(),space=desk().id;
    if(restoreInput&&(draft().trim()||materials().length)){error.set("请先处理输入框现有内容");return;}
    pending.set(true);
    try{
      const items:Material[]=await Promise.all((t.options.refs||[]).map(m=>request<Material>("cite",{action:"preview",id:m.id,live:false,_space:space}).then(v=>({name:v.name,id:v.id,text:v.text,rev:v.rev,source:v.source,live:m.live}))));
      items.push(...await Promise.all((t.options.images||[]).map(metadata=>request<Material>("media",{metadata,_space:space}))));
      if(stopped||dest!==sid()||space!==desk().id||!addFiles(items)||!restoreInput)return;
      pending.set(false);
      const prefs=revisionPrefs(t.harness,!!t.plan_mode,!!cwd(),t.options);
      select(prefs.harness,prefs.plan);configure(prefs.model,prefs.effort);
      permission(prefs.access);excluded.set([...new Set([...excluded(),...(t.options.exclude||[])])]);
      draft.set(t.options.submitted||t.prompt);
    }catch(e){error.set((e as Error).message)}finally{pending.set(false)}
  }
  function attach(name:string,value:string){return addFiles([{name,text:value}]);}
  function overlap(m:Material,src:Citation){
    if(!m.selection||src.session!==sid())return false;
    if(src.kind==="answer")return m.selection.startsWith("reply-")&&m.originTurn===src.id;
    if(src.kind==="node")return m.originFlow===src.id&&m.selection==="flow-"+src.id+"-"+src.run+"-"+src.node;
    const e=src.kind==="diff"?changes().find(x=>x.id===src.id):undefined;
    return !!e&&e.turn===m.originTurn&&m.selection.startsWith("diff-")&&m.name.startsWith(e.data.path+" · ");
  }
  async function pin(source:Citation|Citation[],done?:()=>void){
    const dest=sid(),which=desk().id,scope=importScope();
    if(pending())return;
    pending.set(true);
    const sources=Array.isArray(source)?source:[source];
    const items:Material[]=[];
    let added=false;
    try{
      for(const item of sources)items.push(await request<Material>("cite",{action:"pin",source:item,_space:which}));
      if(dest===sid()&&!stopped&&which===desk().id&&scope===importScope()){
        const before=materials();
        batch(()=>{
          materials.set(before.filter(m=>!sources.some(src=>overlap(m,src))));
          added=addFiles(items);
          if(!added)materials.set(before);
        });
      }
      if(added){done?.();floating.set(false)}
    }catch(e){if(!stopped)error.set((e as Error).message)}
    finally{
      if(!added)await discardImport(which,items);
      pending.set(false);
    }
  }
  const lineDraft=signal<{text:string;files:Material[];choice:Choice;permission:Access}|null>(null);
  function restoreLine(){
    const prev=lineDraft();if(!prev)return;
    lineDraft.set(null);draft.set(prev.text);materials.set(prev.files);select(prev.choice.harness,prev.choice.plan);permission(draftAccess(prev.permission));
  }
  function askLine(action:string,body:string,name:string,h:string){
    if(pending()||multi()||lineDraft()||wf.intent()>=0){error.set("请先完成当前编排或选择单个执行者");return;}
    lineDraft.set({text:draft(),files:materials(),choice:choice(),permission:draftAccess(access())});
    select(h);permission("read");draft.set(action);materials.set([{name,text:body}]);floating.set(false);
  }
  const sessions = computed(() => {
    return data().sessions.filter(s => !s.hidden && !!s.archived===archives());
  });
  const parallel = signal(false);
  const modeKey = "legato.sidebar.mode";
  let modeChosen = false;
  void Storage.getItem(modeKey).then(value => {
    if (!modeChosen && value === "parallel") parallel.set(true);
  }).catch(() => {});
  function setParallel(enabled:boolean) {
    modeChosen = true;
    parallel.set(enabled);
    void Storage.setItem(modeKey,enabled ? "parallel" : "normal").catch(e => console.warn(e));
  }
  effect(() => {
    if (!ready()) return;
    const ids = parallel() ? data().sessions.filter(s => !s.hidden && !s.archived)
      .map(s => v2ThreadUuidForSession(s.session)).filter((id): id is string => !!id) : null;
    // Release the current reactive pass before publishing a reduced set of rows.
    let alive = true;
    void Promise.resolve().then(() => { if (alive) v2Previews.scope(ids); });
    return () => { alive = false; };
  });
  cleanup(() => v2Previews.scope(null));
  const projects = computed(() => {
    const shown=sessions(),ids=new Set(shown.map(s=>s.session));
    const links=desk().links.filter(l=>ids.has(l.session));
    const active=project();
    return [...new Set([
      ...desk().projects,
      ...(active?[active]:[]),
      ...shown.map(s=>s.cwd).filter((s):s is string=>!!s),
      ...links.map(l=>l.path),
    ])];
  });
  // Native tail updates replace just the active turn. Keep unchanged rows stable for List.
  let lastMessages:Message[]|undefined;
  const byTurn=new Map<number,Message[]>();
  const rows=new WeakMap<Turn,Turn&{messages:Message[]}>();
  const stream=computed(()=>{
    const detail=current();
    if(lastMessages!==detail?.messages){
      lastMessages=detail?.messages;byTurn.clear();
      for(const m of lastMessages??[]){
        if(!byTurn.has(m.turn))byTurn.set(m.turn,[]);
        byTurn.get(m.turn)!.push(m);
      }
    }
    return (detail?.turns||[]).map(t=>{
      const existing=rows.get(t),messages=byTurn.get(t.turn);
      if(existing&&(existing.messages===messages||!messages&&!existing.messages.length))return existing;
      const row={...t,messages:messages??[]};rows.set(t,row);return row;
    });
  });
  // Keep at most one read outstanding. A slow snapshot must never replace the
  // newly selected session, even when selection changes during a native call.
  let cross=0,stopped=false, reading=false, refreshAgain=false;
  let pulseAt=0;
  cleanup(onV2Push((kind) => {
    flowRevision.update((n) => n + 1);
    if (kind === "structural") {
      attentionRevision.update((n) => n + 1);
    }
    if (!stopped) void refresh(kind === "structural");
  }));
  cleanup(onSystemNotificationPress((itemId) => {
    if (stopped) return;
    inboxKey.set(itemId);
    go("inbox");
  }));
  async function refresh(force=false) {
    if (stopped) return;
    if (reading) { refreshAgain=true; return; }
    if(ready()&&Date.now()-pulseAt>=4000&&coordination().runs.some(r=>r.state==="working"&&!r.policy.background)){
      pulseAt=Date.now();
      void request("mission",{action:"pulse",_space:desk().id}).catch(()=>{pulseAt=0});
    }
    reading=true;
    const session=sid();
    try {
      // During long replies, stay on the 0-RPC in-memory `tail` fast path for deltas;
      // structural pushes (`attention`, `run_node_updated`, `run_updated`) always pass `force=true`.
      const live=current()?.turns.find(t=>t.state==="running"&&t.streamCursor);
      if(!force&&live&&Date.now()-cross<5000){
        const next=await request<{cursor:number;text:string;state:State|null;marks?:{id:number;kind:Activity["kind"];at:number;data:Activity["data"]}[]}>("tail",{session,turn:live.turn,cursor:live.streamCursor,_space:desk().id});
        if(stopped||sid()!==session)return;
        if(next.state==="running"&&(next.text||next.marks?.length)){
          const prev=data(),view=prev.current;
          if(view&&view.session===session&&view.turns.includes(live)){
            const base=(live.partial||"").length;
            const cuts=[...(live.cuts||[])];
            const activity=[...view.activity];
            for(const mark of next.marks||[]){
              if(!cuts.some(cut=>cut.id===mark.id))cuts.push({id:mark.id,at:base+mark.at});
              if(!activity.some(item=>item.id===mark.id))activity.push({id:mark.id,turn:live.turn,kind:mark.kind,data:mark.data});
            }
            const replace={...live,partial:(live.partial||"")+next.text,streamCursor:next.cursor,cuts};
            data.set({...prev,current:{...view,activity,turns:view.turns.map(t=>t===live?replace:t)}});
            return;
          }
        }
      }
      const snapshot=await request<Snapshot|null>("snapshot",{session,force:force||(desk().places.length>1&&Date.now()-cross>3500)});
      if (stopped || sid()!==session) return;
      if (snapshot) batch(() => {
        attentionRevision.update((n) => n + 1);
        flowRevision.update((n) => n + 1);
        cross=Date.now();for(const a of snapshot.hub)labels[a.id]=a.title;
        if(snapshot.current) {
          const g=snapshot.current.goals?.current||0;
          if(goalId()!==g){
            // The harness can name the work while the next message is being typed.
            // Keep that draft in place only for a newly created plan in this session.
            const plan=snapshot.coordination?.plan;
            if(ready()&&!goalId()&&g&&plan?.created&&!current()?.goals?.items.some(v=>v.id===g)&&!book.has(scopeKey(session,undefined,g))){
              book.delete(scopeKey());goalMap.set({...goalMap(),[session]:g});
            }else if(ready())enterGoal(g);
            else {goalMap.set({...goalMap(),[session]:g});resumeDraft=book.get(scopeKey())||emptyGoalDraft()}
          }
          const ordered=conversationOrder(snapshot.current.turns);
          snapshot.current.turns=ordered;
          // 0.14.0 could attach a graph to an unsent draft. Keep those
          // existing graphs visible without rewriting their saved versions.
          const ids=new Set(ordered.map(t=>t.turn));
          for(const f of snapshot.work.items) if(f.after&&!ids.has(f.after)){
            f.after=ordered.findLast(t=>t.turn<f.after)?.turn||0;
          }
        }
        syncCatalog(snapshot.hub,snapshot.desk.id);
        data.set(snapshot);
        if(snapshot.opened){
          const [place,num,source="default"]=snapshot.opened.split(":");
          if(source!==snapshot.desk.id){
            if(snapshot.desk.places.some(p=>p.id===source))setTimeout(()=>void switchSpace(source,place==="inbox"?"inbox":"notifications"),0);
          }else if(place==="inbox")go("inbox");
          else if(place==="run"&&Number(num)>0)switchTo(Number(num));
        }
        if(!ready()&&resumeDraft){applyDraft(session,resumeDraft);resumeDraft=undefined;}
        if (!ready() && !snapshot.tools.codex && snapshot.tools.claude && !targets.has(session))
          choice.set({harness:"claude",plan:false});
        if (session && !targets.has(session)) {
          const last=snapshot.current?.turns.findLast(t=>!t.options?.mission);
          if(last){
            const g=last.round;
            if(g&&g.mode!=="side"&&["queued","running","choice","paused"].includes(g.state)){
              teams.set({...teams(),[session]:g.meta.team});mode.set(g.mode);index.set(0);
            }
            choice.set({harness:last.harness,plan:!!last.plan_mode});
            targets.set(session,choice());
            if(!multi()){
              if(last.options.model||last.options.effort)configure(last.options.model||"",last.options.effort||"");
              if(last.options.access==="read"||last.options.access==="ask")permission(last.options.access);
              if(last.options.access==="full")permission("ask");
            }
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
      if (!stopped && refreshAgain) {
        refreshAgain=false;
        void refresh(true);
      }
    }
  }
  // The first read must not subscribe the window factory to the selected ID.
  let saveTimer:number|undefined;
  type ImportIssue={id:number;name:string;message:string;retry?:()=>void};
  const importing=signal(false),importIssues=signal<ImportIssue[]>([]);
  const importScope=computed(()=>JSON.stringify([desk().id,sid(),goalId(),cwd()]));
  let restoredIssue=0;
  const planReturn=signal<Instance|null>(null);
  type ComposeState={planReturn?:Instance|null;policy?:Policy;explicit?:boolean;review?:IssuePick;issues?:ImportIssue[];staging?:boolean;text:string;files:Material[];choice:Choice;mode:"compare"|"talk";team:Instance[];index:number;config:{model:string;effort:string};exclude:string[];permission:Access};
  const scopeKey=(id=sid(),root=project(),goal=goalMap()[id])=>id?String(id)+(goal?"/"+goal:""):JSON.stringify(["new",root]);
  const book=new Map<string,ComposeState>();
  function capture():ComposeState{
    return {planReturn:planReturn(),policy:policy()||undefined,explicit:explicit(),review:issuePick()||undefined,issues:importIssues(),staging:staging(),text:draft(),files:materials(),choice:choice(),mode:mode(),team:team().map(i=>({...i,access:draftAccess(i.access)})),index:index(),config:config(),exclude:excluded(),permission:draftAccess(access())};
  }
  function applyDraft(id:number,d:ComposeState){
    const slot=[id,id?data().sessions.find(v=>v.session===id)?.cwd:project(),d.choice.harness].join(":");
    planReturn.set(d.planReturn||null);
    explicit.set(!!d.explicit);
    policy.set(d.policy?{...d.policy,access:d.permission==="ask"?"ask":"read"}:null);
    drafts.set(id,d.text);savedFiles.set(id,d.files);targets.set(id,d.choice);modes.set(id,d.mode);
    importIssues.set(d.issues||[]);
    staging.set(d.staging===true);draft.set(d.text);materials.set(d.files);choice.set(d.choice);mode.set(d.mode);
    teams.set({...teams(),[id]:d.team.map(m=>({...m,access:draftAccess(m.access)}))});index.set(Math.max(0,Math.min(d.index,d.team.length-1)));
    excluded.set(d.exclude);
    clearMatch();
    if(d.review){matchKey.set(reviewKey());chooseIssue(d.review)}
    configs.set({...configs(),[slot]:d.config});overrides.set({...overrides(),[slot]:draftAccess(d.permission)});
  }
  const activeGoal=computed(()=>current()?.goals?.items.find(g=>g.id===goalId()));
  const owner=(turn?:number,flow?:number)=>current()?.goals?.items.find(g=>turn&&g.turns.includes(turn)||flow&&g.flows.includes(flow))?.id||0;
  function emptyGoalDraft():ComposeState{
    return {...capture(),planReturn:null,policy:undefined,explicit:false,review:undefined,files:[],text:"",issues:[],exclude:[],staging:false,team:[],permission:"read"};
  }
  function enterGoal(id:number){
    if(goalId()===id)return;
    book.set(scopeKey(),capture());
    clearPolicy();
    batch(()=>{
      goalMap.set({...goalMap(),[sid()]:id});
      applyDraft(sid(),book.get(scopeKey())||emptyGoalDraft());
      queue.set(false);editing.set(null);lineDraft.set(null);receipt.set(null);
    });
    void readLibrary();
  }
  function changeGoal(action:string,args:object={}){
    if(!sid()||pending())return;
    if(importing()||lineDraft()||editing()){error.set("请先结束当前导入或编辑");return}
    if(action==="merge"&&(draft().trim()||materials().length||importIssues().length)){error.set("请先处理当前任务草稿");return}
    const session=sid();
    void act("goal",{action,session,goal:goalId(),epoch:current()?.goals?.epoch,...args},(view:GoalView)=>{
      if(session!==sid())return;
      enterGoal(view.current);organizer.set("");goalTitle.set("");
      const snap=data();if(snap.current?.session===session)data.set({...snap,current:{...snap.current,goals:view}});
      void flushDraft();
    });
  }
  function excludedNode(selection:string,key:string){
    if(!key.startsWith("w:"))return false;
    const item=library().materials.find(m=>m.key===key);
    return !item||selection==="flow-"+item.flow+"-"+item.run+"-"+item.node;
  }
  function selection(key:string,name:string,body:string,turn?:number,flow?:number,review?:ReviewRef){
    if(!body){materials.set(materials().filter(m=>m.selection!==key));return}
    if(lineDraft()||!body.trim())return;
    if(owner(turn,flow)!==goalId()||turn&&excluded().includes("t:"+turn)||flow&&excluded().some(x=>excludedNode(key,x))){
      error.set("选区位于当前任务范围之外或材料已排除，请先核对上下文");return;
    }
    if(review)clearMatch();
    const before=materials();
    batch(()=>{
      materials.set(before.filter(m=>m.selection!==key));
      const next={selection:key,name,text:body,originTurn:turn,originFlow:flow,review};
      materials.set(materials().filter(m=>!m.source||!overlap(next,m.source)));
      addFiles([next]);
      if(!materials().some(m=>m.selection===key))materials.set(before);
    });
  }
  let resumeDraft:ComposeState|undefined;
  function state(){
    // Keep only legacy entries that have not yet been opened and upgraded.
    const texts=Object.fromEntries([...drafts].filter(([id])=>id!==sid()&&id&&!book.has(scopeKey(id))));
    const attachments=Object.fromEntries([...savedFiles].filter(([id])=>id!==sid()&&id&&!book.has(scopeKey(id))));
    const saved=Object.fromEntries(book);saved[scopeKey()]=capture();
    // Retry handles and file-system errors stay in memory. Restored failures still block send.
    for(const [key,d] of Object.entries(saved))if(d.issues?.length){
      saved[key]={...d,issues:d.issues.map(({name})=>({id:0,name,message:"未导入，请重新选择或移除"}))};
    }
    // Strip unchanged file contents when persisting UI state to Storage so `saveUI` stays tiny
    // and never dumps megabytes on every keystroke; dirty unsaved drafts are still preserved.
    const slimEditors:Record<string,SourceFile>={};
    for(const [k,item] of Object.entries(editors())){
      if(item.value!==item.original){
        slimEditors[k]=item;
      }else{
        slimEditors[k]={root:item.root,path:item.path,original:"",value:"",unloaded:true,line:item.line,issue:item.issue};
      }
    }
    return {goalMap:goalMap(),resultPlaces:resultPlaces(),draftBook:saved,showModel:showModel(),focusMode:focusMode(),path:trail(),layouts:layouts(),dockLeft:dockLeft(),dockHeight:dockHeight(),texts,attachments,panelWidth:panelWidth(),repoPage:repoPage(),line:lineDraft(),editKey:editKey(),session:sid(),project:project(),editors:slimEditors,side:side(),tab:tab(),panel:panel(),graph:wf.draft(),flow:wf.fid(),base:wf.base(),open:wf.open()};
  }
  const saveUI=(value:ReturnType<typeof state>)=>request("desk",{action:"saveUI",_space:desk().id,value});
  async function restore(){
    try{
      const saved=await request<ReturnType<typeof state>|null>("desk",{action:"loadUI"});
      if(saved&&!stopped){
        goalMap.set(saved.goalMap||{});
        resultPlaces.set(saved.resultPlaces||{});
        for(const [k,d] of Object.entries(saved.draftBook||{}))book.set(k,{...d,issues:d.issues?.map(v=>({...v,id:--restoredIssue}))});
        resumeDraft=book.get(scopeKey(saved.session,saved.project));
        for(const k of Object.keys(saved.texts))drafts.set(Number(k),saved.texts[k]);
        sid.set(saved.session);project.set(saved.project);draft.set(drafts.get(saved.session)||"");const tabs:Record<string,SourceFile>={};
        for(const [k,item] of Object.entries(saved.editors||{})){const root=item.root||k;tabs[JSON.stringify([root,item.path])]={...item,root};}
        editors.set(tabs);editKey.set(saved.editKey||Object.keys(tabs)[0]||"");
        for(const [k,a] of Object.entries(saved.attachments||{}))savedFiles.set(Number(k),a);
        materials.set(savedFiles.get(saved.session)||[]);lineDraft.set(saved.line?{...saved.line,permission:draftAccess(saved.line.permission)}:null);
        showModel.set(saved.showModel!==false);focusMode.set(!!saved.focusMode);trail.set(saved.path||[]);layouts.set(saved.layouts||{});dockLeft.set(saved.dockLeft||false);dockHeight.set(saved.dockHeight||248);
        panelWidth.set(saved.panelWidth||0);repoPage.set(saved.repoPage||"变更");side.set(saved.side);tab.set(saved.open?"flow":saved.tab||"files");panel.set(!!(saved.panel||saved.open));wf.fid.set(saved.flow);wf.open.set(saved.open);wf.draft.set(saved.graph);wf.base.set(saved.base);
      }
    }catch(e){error.set((e as Error).message)}
    void refresh(true);
  }
  effect(()=>{
    if(!ready())return;
    const value=state();
    clearTimeout(saveTimer);
    saveTimer=setTimeout(()=>{if(!stopped)void saveUI(value).catch(e=>error.set(e.message));},160);
  });
  // Last write on close/quit without changing the native window lifecycle.
  async function flushDraft(){
    if(!ready()||stopped)return;
    clearTimeout(saveTimer);
    try{await saveUI(state())}catch(e){if(!stopped)error.set((e as Error).message)}
  }
  async function switchSpace(id:string,next:Page="chat"){
    if(stopped||pending()||!ready())return;
    if(importing()){error.set("正在读取附件，请稍后再切换工作空间");return}
    pending.set(true);clearTimeout(saveTimer);
    try{
       await saveUI(state());
       await request("desk",{action:"switch",_space:desk().id,id});
       stopped=true;landing=next;epoch.update(n=>n+1);
    }catch(e){error.set((e as Error).message);pending.set(false);void refresh(true);}
  }
  untracked(() => void restore());
  cleanup(()=>{stopped=true;clearTimeout(saveTimer);});
  function deskAction(action:string,args:object={},done?:(result:any)=>void){
    void act("desk",{session:sid(),action,...args},v=>{
      if(["link","primary","unlink"].includes(action)){
        clearPolicy();teams.set({...teams(),[sid()]:[]});excluded.set([]);materials.set([]);overrides.set({});panel.set(false);
      }
      if(done)setTimeout(()=>{if(!stopped)done(v)},0);
    });
  }


  function switchTo(id:number, cwd?:string|null) {
    goalTitle.set("");
    if (pending()) return;
    if(importing()){error.set("正在读取附件，请稍后再切换会话");return}
    organizer.set("");
    const from=page();
    if(from!=="chat")pages.set([...pages().filter(p=>p!=="chat"&&p!==from),from]);
    else pages.set([]);
    if(id===sid()&&(id||cwd===undefined||project()===cwd)){page.set("chat");return}
    restoreLine();
    book.set(scopeKey(),capture());clearMatch();
    clearPolicy();explicit.set(false);
    staging.set(false);
    const incoming=book.get(scopeKey(id,cwd===undefined?project():cwd));
    location.set(null);editing.set(null);
    if(id===0&&cwd!==undefined&&project()!==cwd)views.delete(0);
    if(sid()!==id)views.set(sid(),view());
    rememberLayout();restoreLine();jump.set(null);resetRoute();
    inspect.set(false);excluded.set([]);receipt.set(null);wf.stash();wf.fid.set(0);wf.open.set(false);modes.set(sid(),mode());drafts.set(sid(),draft());
    savedFiles.set(sid(),materials());
    if(access()==="full") permission("ask");
    targets.set(sid(),choice());
    batch(()=>{
      importIssues.set([]);modelOpen.set(false);
    panel.set(false);floating.set(false);focusEvent.set(0);
      materials.set(savedFiles.get(id)??[]);
      sid.set(id);index.set(0);mode.set(modes.get(id)??"compare");compareId.set(0); page.set("chat"); queue.set(false);
      error.set("");
      if (id===0 && cwd!==undefined) {if(project()!==cwd){materials.set([]);savedFiles.delete(0);drafts.delete(0);teams.set({...teams(),0:[]});mode.set("compare");targets.delete(0);}project.set(cwd);}
      applyLayout(id?data().sessions.find(s=>s.session===id)?.cwd:project());
      planReturn.set(null);
      choice.set(targets.get(id) ?? {harness:target(),plan:false});
      resumeView(id);
      if(team().length)editInstance(Math.min(views.get(id)?.index||0,team().length-1));draft.set(drafts.get(id)??"");if(incoming)applyDraft(id,incoming);
    });
    void refresh(true);
  }
  function select(harness:Harness,plan=false) {
    if (pending()) return;
    explicit.set(true);
    planReturn.set(null);
    modelOpen.set(false);resetRoute();
    if(access()==="full")permission("ask");
    teams.set({...teams(),[sid()]:[]});index.set(0);mode.set("compare");targets.set(sid(),{harness,plan});
    choice.set({harness,plan});
    error.set(""); queue.set(false);
  }
  function togglePlan(){
    if(pending())return;
    clearPolicy();
    staging.set(false);
    if(planning())wf.intent.set(-2);
    if(multi()){
      const first=team()[0]?.harness||agents().find(a=>a!=="legato-demo"&&!unavailable(a))||"claude";
      select(first);
    }
    const h=target()==="auto"?(agents().find(a=>a!=="legato-demo"&&!unavailable(a))||"claude"):target();
    if(choice().plan){
      const prev=planReturn();
      const next={harness:h,plan:false};
      targets.set(sid(),next);choice.set(next);queue.set(false);
      if(prev&&prev.harness===h){
        permission(draftAccess(prev.access));
      }else if(cwd()&&access()==="read"){
        permission("ask");
      }
      planReturn.set(null);
      return;
    }
    const prev={harness:h,...config(),access:draftAccess(access())};
    planReturn.set(prev);
    const next={harness:h,plan:true};
    targets.set(sid(),next);choice.set(next);queue.set(false);
    if(cwd())permission("read");
  }
  function toggleStageMember(h:Harness){
    if(pending()||h==="auto"||unavailable(h))return;
    clearPolicy();
    staging.set(false);
    wf.intent.set(-2);
    if(choice().plan){
      const next={harness:choice().harness,plan:false};
      targets.set(sid(),next);choice.set(next);planReturn.set(null);
    }
    const currentList:Instance[]=multi()
      ?team().slice()
      :target()&&target()!=="auto"&&!unavailable(target())
        ?[{harness:target(),...config(),access:cwd()?draftAccess(access()):"read"}]
        :[];
    const existingIdx=currentList.findLastIndex(m=>m.harness===h);
    if(existingIdx>=0){
      if(currentList.length<=1)return;
      applyRecipients(currentList.filter((_,i)=>i!==existingIdx));
      return;
    }
    if(currentList.length>=4){
      error.set(tr("最多同时选择 4 位执行者","You can select up to 4 agents at once"));
      return;
    }
    const memberAccess=mode()==="talk"||!cwd()?"read" as const:draftAccess(access());
    const added:Instance={...newRecipient(h),access:memberAccess};
    if(!currentList.length){
      select(h);
      return;
    }
    applyRecipients([...currentList,added]);
  }
  function enterCollab(kind:"talk"|"compare"){
    if(pending())return;
    clearPolicy();
    staging.set(false);
    wf.intent.set(-2);
    if(choice().plan){
      const next={harness:choice().harness,plan:false};
      targets.set(sid(),next);choice.set(next);planReturn.set(null);
    }
    if(multi()&&team().length>=2){
      mode.set(kind);
      return;
    }
    const readyPool=agents().filter(a=>a!=="legato-demo"&&!unavailable(a));
    const pool=readyPool.length?readyPool:agents().filter(a=>a!=="legato-demo");
    const lead=target()&&target()!=="auto"&&!unavailable(target())
      ?target()
      :(pool[0]||target()||"claude");
    const second=pool.find(a=>a!==lead)||lead;
    const memberAccess=kind==="talk"||!cwd()?"read" as const:draftAccess(access());
    const members:Instance[]=[
      target()===lead&&!multi()
        ?{harness:lead,...config(),access:memberAccess}
        :{...newRecipient(lead),access:memberAccess},
      {...newRecipient(second),access:memberAccess},
    ];
    applyRecipients(members);
    mode.set(kind);
  }
  function toggleWorkflowPlan(){
    if(pending())return;
    if(planning()){
      wf.intent.set(-2);
      return;
    }
    clearPolicy();
    staging.set(false);
    if(multi()){
      const first=team()[0]?.harness||agents().find(a=>a!=="legato-demo"&&!unavailable(a))||"claude";
      select(first);
    }
    if(choice().plan){
      const next={harness:choice().harness,plan:false};
      targets.set(sid(),next);choice.set(next);planReturn.set(null);
    }
    wf.intent.set(0);
  }
  function planWorkflowDraft(promptText:string){
    const clean=promptText.trim();
    if(!clean||pending())return;
    pending.set(true);
    error.set("");
    const tid=v2ThreadUuidForSession(sid())||"";
    const source=inputKey(), previousPlan=activeLivingPlan();
    const currentRequest=()=>!stopped && source===inputKey() && activeLivingPlan()===previousPlan;
    void v2WorkflowPlanFromPrompt({thread_id:tid,prompt:clean})
      .then(draftPlan=>{
        if(!currentRequest())return;
        activeLivingPlan.set(draftPlan);
        draft.set("");
        materials.set([]);
        wf.intent.set(-1);
        flowRevision.update(n=>n+1);
      })
      .catch((e:unknown)=>{
        if(currentRequest())error.set((e as Error).message||tr("工作流规划失败","Failed to draft workflow plan"));
      })
      .finally(()=>{
        pending.set(false);
      });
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
    if(inspectVisible()){closePanel();return;}
    library.set(blank);receipt.set(null);show("context");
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
    if(!excluded().includes(k)){
      materials.set(materials().filter(m=>!(m.originTurn&&k==="t:"+m.originTurn||m.originFlow&&excludedNode(m.selection||"",k))));
      if(sid()&&busy())void act("goal",{action:"revoke",session:sid(),goal:goalId(),key:k});
    }
    excluded.update(a=>a.includes(k)?a.filter(x=>x!==k):[...a,k]);
    void readLibrary();
  }
  const keepAutomation=signal(false),ruleEditing=signal(false);
  const propose=signal(0);
  const proposalSeed=signal<Partial<import("./automation").Spec>|null>(null);
  const autoSeed=signal<string|null>(null);
  const autoBypass=signal("");
  const autoIntent=computed(()=>draft()!==autoBypass()&&(/^\s*(\/auto(?:mation)?\b|创建自动化|新建自动化)/i.test(draft())||(/^\s*(每天|每周|每次提交|每隔)/.test(draft())&&!materials().length)));
  function createRule(spec?:Partial<import("./automation").Spec>){
    if(pending())return;
    if(ruleEditing()){go("automation");error.set("已有未保存的规则草稿，请先保存或取消。");return}
    proposalSeed.set(spec||null);
    ruleEditing.set(true);
    autoSeed.set(draft().replace(/^\s*(\/auto(?:mation)?\b|创建自动化|新建自动化)\s*/i,""));
    go("automation");
  }
  function openInbox(ref:{turn?:number;session?:number;key?:string;itemId?:string}){
    if(pending())return;
    const targetId=ref.itemId||(ref.turn?attentionItems().find(i=>i.blocking&&i.run_id&&v2TurnNumForRun(i.run_id)===ref.turn)?.id:undefined)||ref.key||"";
    inboxResult.set("");inboxKey.set(targetId);
    go("inbox");
  }
  function openSettings(section?:string) {
    if(section==="记忆"){go("memory");return}
    settingsSection.set(section||"通用");
    settingsTarget.update(v=>({section:section||"",seq:v.seq+1}));
    go("personal");
  }
  function go(next:Page,returning=false) {
    if(pending())return;
    const prev=pages();
    if(returning)pages.set(prev.slice(0,-1));
    else if(next==="chat")pages.set([]);
    else if(next!==page())pages.set(prev.includes(next)?prev.slice(0,prev.indexOf(next)):[...prev,page()]);
    if(next==="inbox"&&page()!=="inbox")inboxResult.set("");
    if(next==="running"||next==="notifications")activity.set(next);
    if(next==="automation")keepAutomation.set(true);
    if(page()==="inbox"&&next!=="inbox"&&(!hasRequests()||inboxResult())){inboxKey.set("");inboxResult.set("")}
    if(next!=="chat"){floating.set(false);terminalWindow.set(false);modelOpen.set(false)}
    page.set(next);queue.set(false);error.set("");
    void refresh(true);
  }
  async function act(op:string,args:object={},done?:(v:any)=>void) {
    if (pending()) return;
    pending.set(true);error.set("");
    try {
      const result=await request<unknown>(op,{_space:desk().id||undefined,...args});
      if (!stopped) done?.(result);
    } catch(e) {
      if (op === "round" && "action" in args && args.action === "adopt") {
        handleMergeError(e, { adoptCandidate: true });
      } else error.set((e as Error).message);
    } finally {
      pending.set(false);
      void refresh(true);
    }
  }
  function openFlow(id?:number,run=0,v=0){
    show("flow");
    const key=id??(wf.fid()||wf.items()[0]?.id||0);
    if(key!==wf.fid()||run||v)wf.select(key,run,v);
  }
  function toggleFlow(){
    if(flowVisible()){closePanel();wf.intent.set(-1);}
    else openFlow();
  }
  function planWith(id:number){
    if(multi()){error.set("请先选择一位执行者拟图。当前多选和草稿已保留。");return}
    if(policy()||staging()||choice().plan){error.set("请先结束当前发送设置，再编排工作流。");return}
    if(!flowVisible()||wf.fid()!==id)openFlow(id);
    maximized.set(false);forceSide.set(false);
    wf.intent.set(id);queue.set(false);
  }
  function workflow(action:string,args:Record<string,unknown>={},done?:(r:any)=>void){
    const f=wf.current(),source=sid(),sourceKey=scopeKey();
    const reveal=args.reveal!==false;
    const {reveal:ignored,...requestArgs}=args;
    void ignored;
    if(action==="run"&&policyConflict()){error.set(policyConflict());return}
    if(action==="run"&&policy()?.depth==="chat"){wf.intent.set(0);error.set("对话只讨论计划。选择执行或交付后再运行。");return}
    if(action==="run"&&policy()&&!policy()?.continuous&&policy()?.depth!=="execute"){error.set("请先开启自主执行或移除本次配置");return}
    void act("flow",{action,lead:target(),policy:action==="run"?executionPolicy():undefined,flow:wf.fid(),session:sid(),rev:f?.rev??0,cwd:cwd(),base:wf.base(),run:wf.run()?.id,node:wf.selection(),...requestArgs},r=>{
      if(action==="save"||action==="plan"){
        if(action==="save")wf.clear();
        if(!sid()){targets.set(r.session,choice());sid.set(r.session);project.set(null);}
        if(action==="plan"){book.delete(sourceKey);excluded.set([]);draft.set("");materials.set([]);drafts.delete(source);savedFiles.delete(source);}
        wf.intent.set(-1);if(reveal)openFlow(r.flow);
      }
      if(action==="run")clearPolicy();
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
  const mentionTargets=computed(()=>{
    const ids=(multi()?team().map(v=>v.harness):[target()]).filter(id=>id&&id!=="auto");
    for(const seat of called())if(seat.harness&&!ids.includes(seat.harness))ids.push(seat.harness);
    return ids;
  });
  const choiceScope=computed(()=>JSON.stringify([desk().id,cwd(),target(),mentionTargets()]));
  const skills=linkedSignal<string[]>(()=>{choiceScope();return []});
  const mentions=linkedSignal<{name:string;title?:string;description?:string;holders:string[];copy?:boolean;enabled?:boolean}[]>(()=>{choiceScope();return []});
  const rec=signal<Route|null>(null),routeKey=signal(""),classifying=signal(false);
  const inputKey=()=>JSON.stringify([draft(),sid(),goalId(),cwd(),access(),materials().map(f=>[f.name,f.id,f.live])]);
  const route=computed(()=>target()==="auto"&&routeKey()===inputKey()?rec():null);
  let classification=0;
  function resetRoute(){classification++;rec.set(null);routeKey.set("");classifying.set(false)}
  let choiceSerial=0;
  async function choicesForProject(){
    const path=cwd(),h=target(),space=desk().id,n=++choiceSerial,harnesses=mentionTargets(),asked=harnesses.join("|");
    const active=()=>!stopped&&n===choiceSerial&&path===cwd()&&h===target()&&space===desk().id&&asked===mentionTargets().join("|");
    try{
      const v=await request<{skills:string[];mentions?:{name:string;title?:string;description?:string;holders:string[];copy?:boolean;enabled?:boolean}[]}>("hub",{action:"choices",cwd:path,harness:h==="auto"?harnesses[0]||"codex":h,harnesses,_space:space||undefined});
      if(active()){skills.set(v.skills);mentions.set(v.mentions||[])}
    }catch(e){if(active())error.set((e as Error).message)}
  }
  async function previewRoute(){
    const key=inputKey();
    if(target()!=="auto"||!draft().trim())return;
    try{
      const r=await request<Route>("hub",{action:"recommend",cwd:cwd(),access:access(),text:draft()});
      if(key===inputKey()&&target()==="auto"&&!route()?.by){rec.set(r);routeKey.set(key);}
    }catch(e){if(key===inputKey())error.set((e as Error).message)}
  }
  async function classify(){
    const key=inputKey(),seq=++classification;
    const previous=route();
    if(!previous||classifying())return;
    classifying.set(true);
    try{
      const v=await request<{turn:number}>("hub",{action:"classify",cwd:cwd(),access:access(),text:draft()});
      while(!stopped&&seq===classification&&inputKey()===key){
        const res=await request<{id:string;by:string;reason:string;state:string}>("hub",{action:"classified",turn:v.turn});
        if(seq!==classification||key!==inputKey())return;
        if(res.state==="done"){rec.set({...previous,id:res.id,reason:res.reason,by:res.by});return;}
        if(!["queued","running","waiting"].includes(res.state))throw new Error("分类未完成，可手动指定执行者。");
        await new Promise<void>(resolve=>setTimeout(resolve,480));
      }
    }catch(e){if(seq===classification)error.set((e as Error).message)}
    finally{if(seq===classification)classifying.set(false)}
  }
  const inDiscussion=computed(()=>multi()&&mode()==="talk"&&latest()?.mode==="talk"&&["running","paused"].includes(latest()?.state||""));
  const speakers=signal<Record<number,number>>({});
  const speaker=(g:Group)=>g.members.find(m=>m.session===speakers()[g.anchor])??g.members[0];
  function chooseSpeaker(g:Group,session:number){speakers.update(v=>({...v,[g.anchor]:session}))}
  const nextSpeaker=computed(()=>inDiscussion()?speaker(latest()!):undefined);
  const estimated=signal<import("./budget").Estimate[]>([]),budgetError=signal("");
  const budgetTargets=computed<Instance[]>(()=>multi()?team():[{...config(),harness:target()==="auto"?route()?.id||"auto":target(),access:access()}]);
  function capacity(p:Pick<Instance,"harness"|"model">){
    return modelFor(p,catalog())?.window||current()?.capacities?.find(x=>x.harness===p.harness&&x.model===p.model)?.usage.window||undefined;
  }
  function toggleKeep(turn:number){
    void act("keep",{session:sid(),turn,keep:!current()?.kept?.includes(turn)});
  }
  const selectedReview=()=>{
    if(planning())return undefined;
    const refs=materials().flatMap(f=>f.review?[f.review]:[]);
    return refs.length>1?refs:refs[0];
  };
  const composePrompt=()=>composeMessage(draft(),plain().filter(f=>!f.review||!selectedReview()),planning());
  const budgetArgs=computed(()=>JSON.stringify({session:sid(),goal:goalId(),epoch:current()?.goals?.epoch,cwd:cwd(),_space:desk().id,targets:budgetTargets().map(m=>({...m,window:capacity(m)})),prompt:composePrompt().text,refs:refArgs(),images:images(),tasks:current()?.tasks?.rev,multi:multi(),exclude:excluded(),
    latest:current()?.messages.at(-1)?.seq,bindings:current()?.bindings,kept:current()?.kept,extra:library().materials.map(x=>[x.key,x.rev]),completed:data().work.items?.length}));
  const measured=signal("");
  const estimates=computed(()=>measured()===budgetArgs()?estimated():[]);
  const transfer=computed(()=>Math.max(0,...estimates().map(e=>e.records||0)));
  const willCompact=computed(()=>estimates().some(e=>e.compressed));
  let budgetSerial=0;
  effect(()=>{
    const serial=++budgetSerial,raw=budgetArgs();
    if(!ready()||page()!=="chat")return;
    const timer=setTimeout(()=>{
      void request<import("./budget").Estimate[]>("meter",JSON.parse(raw)).then(info=>{
        if(!stopped&&serial===budgetSerial){estimated.set(info);measured.set(raw);budgetError.set("");}
      }).catch(()=>{if(serial===budgetSerial){estimated.set([]);measured.set(raw);budgetError.set("暂时无法核对历史材料，估算仅包含当前输入。")}});
    },110);
    return ()=>clearTimeout(timer);
  });

  const historicalImages=computed(()=>budgetTargets().some((m,i)=>m.harness===estimates()[i]?.target&&estimates()[i]?.images));
  effect(()=>{
    if(!ready()||page()!=="chat")return;
    const media=images().length>0||historicalImages();
    const missing:string[]=[];
    for(const {harness:h,model} of budgetTargets()){
      if((model||media||multi()||inspectVisible())&&h!=="auto"&&!unavailable(h)&&!catalog()[h]&&!catalogErrors()[h])
        missing.push(h);
    }
    if(missing.length){
      queueMicrotask(()=>{if(!stopped)for(const h of new Set(missing))void loadModels(h)});
    }
  });
  const imageWarning=computed(()=>{
    const hasHistory=historicalImages();
    if(!images().length&&!hasHistory)return "";
    if(!images().length&&(planning()||inDiscussion()))return "";
    if(planning()||inDiscussion()||target()==="auto")return "图片需要指定执行者，请选择普通对话。";
    for(const {harness:h} of budgetTargets()){
      if(["codex","claude"].includes(h)&&!catalog()[h]&&!unavailable(h))
        return catalogErrors()[h]?nameOf(h)+" 图片能力核对失败，请在模型菜单重试。":"正在核对 "+nameOf(h)+" 的图片能力…";
    }
    const bad=budgetTargets().flatMap((i,index)=>{
      const media=modelFor(i,catalog())?.modalities;
      const incompatible=!["codex","claude"].includes(i.harness)||!!(media&&media.length&&!media.includes("image"));
      const label=modelFor(i,catalog())?.title||i.model;
      return incompatible?[(multi()?letter(index)+" · ":"")+nameOf(i.harness)+(label?" / "+label:"")]:[];
    });
    return bad.length?bad.join("、")+" 暂不支持图片。请切换执行者、移除图片或排除含图的轮次。":"";
  });
  const steerable=computed(()=>{
    if(multi()||target()!=="codex"||planning()||lineDraft()||materials().length||excluded().length)return undefined;
    return current()?.turns.find(t=>owner(t.turn)===goalId()&&t.steer&&t.state==="running"&&!t.cancel_requested&&t.harness===target()
      && !!t.plan_mode===choice().plan && (t.options.model||"")===config().model && (t.options.effort||"")===config().effort
      && (t.options.access||"read")===access()
      && !current()?.guidance.some(g=>g.turn===t.turn&&["queued","sent"].includes(g.state)));
  });
  function steer(){
    const active=steerable(),text=draft();
    if(!active||!text.trim()||pending()||importing()||importIssues().length)return;
    void act("steer",{session:sid(),turn:active.turn,text},()=>{queue.set(false);if(draft()===text)draft.set("")});
  }
  /** D7: Cmd/Ctrl+Enter mid-run live steering across Claude/Codex/Pi/Demo (honest queue fallback on ACP). */
  async function steerNow(){
    const text=draft().trim();
    if(!text||pending())return;
    const activeJob=jobs().find(j=>j.state==="running"||j.state==="waiting");
    const runUuid=activeJob?v2RunUuidForTurn(activeJob.turn):undefined;
    if(!runUuid){
      send();
      return;
    }
    draft.set("");
    try{
      const res=await v2RunSteer(runUuid,text);
      steerBanner.set(res.mode_label);
      flowRevision.update((n)=>n+1);
      setTimeout(()=>{if(steerBanner()===res.mode_label)steerBanner.set("");},2800);
    }catch(e){
      error.set((e as Error).message);
      draft.set(text);
    }
  }
  /** D7: Esc soft-pause active Single run cleanly. */
  function softPauseRun(){
    const activeJob=jobs().find(j=>j.state==="running"||j.state==="waiting");
    if(!activeJob||pending())return false;
    void act("cancel",{id:activeJob.turn});
    return true;
  }
  const reviewKey=()=>JSON.stringify([desk().id,sid(),goalId(),draft(),excluded()]);
  const matchChoices=computed(()=>matchKey()===reviewKey()?candidates():[]);
  const issuePick=computed(()=>matchKey()===reviewKey()?resolved():null);
  function clearMatch(){matchKey.set("");candidates.set([]);resolved.set(null)}
  function chooseIssue(item:IssuePick){resolved.set(item);candidates.set([])}
  const intentChoice=linkedSignal<boolean>(()=>{draft();return false;});
  function send(confirmed=false,immediate=false,checked=false,as?:"talk"|"compare") {
    if(pending()||!draft().trim()||missing()||!ready()||page()!=="chat"||data().draining||
        (sid()!==0 && !current())) return;
    if(classifying()||importing()||importIssues().length)return;
    if(policyConflict()){error.set(policyConflict());return}
    if(imageWarning()){error.set(imageWarning());return;}
    const stage=staging();
    if(stage&&(multi()||inDiscussion()||planning()||target()==="auto"||lineDraft()||access()==="full")){
      error.set("安排消息时请选择一位执行者，使用只读或询问权限");return;
    }
    if(materials().some(m=>m.selection&&owner(m.originTurn,m.originFlow)!==goalId())){
      error.set("引用的归属已变化，请移除后重新选择");return;
    }
    if(inDiscussion()){
      if(materials().length){error.set("讨论插话只支持文字，请先移除附件");return}
      const g=latest()!;
      decide(g,{action:"intervene",goal:goalId(),text:draft(),member:speaker(g)?.session||0},()=>{
        chooseSpeaker(g,0);draft.set("");
      });return
    }
    if(policy()&&!planning()&&(stage||immediate||lineDraft()||multi()||choice().plan||!["codex","claude"].includes(target())||!["read","ask"].includes(access()))){
      error.set("本次调度需要单选 Codex 或 Claude Code，使用只读或询问权限。也可移除本次配置。");return;
    }
    const seats=called().filter((seat,i,all)=>all.findIndex(item=>item.harness===seat.harness&&item.n===seat.n)===i);
    if(seats.some(seat=>seat.ambiguous)){error.set(tr("有多位同名执行者，请写成带号码的名字，例如 @Claude 1","Multiple matching agents — specify a number, e.g. @Claude 1"));return}
    const intent=as||(seats.length?seatIntent(draft()):null);
    const withYou=!!intent&&intent!=="sequence"&&(seats.some(seat=>seat.harness===target()&&seat.n<=1)||/你|咱们|我们/.test(draft())||(intent==="talk"&&!/让/.test(draft())&&seats.length>=1));
    const guests=seats.filter(seat=>!(seat.harness===target()&&seat.n<=1));
    const participantCount=guests.length+(withYou?1:0);
    const extra=guests.length>0&&(participantCount>=2||(intent==="sequence"&&seats.length>=1));
    if(extra&&participantCount>4){error.set(tr("一次最多同时发给四位执行者","You can send to at most 4 agents at once"));return}
    if(policy()&&extra){error.set(tr("本次调度需要单选 Codex 或 Claude Code，使用只读或询问权限。也可移除本次配置。","This run policy requires a single Codex or Claude Code agent."));return}
    if(extra&&intent==="sequence"){planWorkflowDraft(composePrompt().text);return}
    if(extra&&intent==="ask"){intentChoice.set(true);return}
    intentChoice.set(false);
    const only=seats.length===1&&!extra?seats[0]:undefined;
    if(only&&unavailable(only.harness)){
      error.set(`${nameOf(only.harness)} · ${unavailable(only.harness)}`);
      return;
    }
    if(target()==="auto"&&!multi()&&!only&&!route()){void previewRoute();return}
    if(lineDraft()&&access()!=="read"){error.set("行级请求仅作建议，请用普通会话申请写入");return;}
    if(!stage&&!planning()&&!policy()&&!choice().plan&&!multi()&&!inDiscussion()&&explicitFlow(draft())&&!materials().length){
      planWorkflowDraft(composePrompt().text);
      return;
    }
    if(planning()){
      const text=composePrompt().text;
      planWorkflowDraft(text);
      return;
    }
    if (!stage&&jobs().some(j=>j.state==="blocked")) {organizer.set("queue");error.set("请先核对队列，或点「继续安排」加入新消息");return;}
    if (!stage && busy() && !confirmed) {
      // D7: Silent queue on plain Enter while running (zero 5-button modal banner!).
      const threadUuid = v2ThreadUuidForSession(sid());
      if (threadUuid && !multi()) {
        const queued = composePrompt();
        const queuedText = queued.text.trim();
        if (queuedText) {
          // The auto route and @mention settings depend on the current draft.
          const harness = only?.harness ?? (target()==="auto" ? route()?.id : target());
          if (!harness) { void previewRoute(); return; }
          const {model,effort} = only ?? config();
          const agent = {agent_id:harness,model:model||undefined,reasoning_effort:effort||undefined};
          const board = chatView()===1 ? drawingOptions() : undefined;
          draft.set("");
          materials.set([]);
          void v2ThreadQueueMessage(threadUuid, queuedText, [agent], queued.titleInput, board)
            .then(() => {
              flowRevision.update((n) => n + 1);
            })
            .catch((e: unknown) => {
              error.set((e as Error).message);
              draft.set(queuedText);
            });
          return;
        }
      }
      queue.set(true);
      return;
    }
    const session=sid(),baseDest=choice(),perm=policy()?.depth==="chat"?"read":access();
    const destination=only?{harness:only.harness,plan:baseDest.plan}:baseDest;
    if(only&&!only.once){
      if(only.harness!==target()||multi()){
        teams.set({...teams(),[sid()]:[]});
        targets.set(sid(),destination);
        choice.set(destination);
      }
      configure(only.model,only.effort);
    }
    const prefs=only?{model:only.model,effort:only.effort}:config();
    const message=composePrompt();
    const text=message.text;
    const titleInput=message.titleInput;
    const previous=key();
    queue.set(false);
    const previousGroup=latest();
    if(!stage&&!selectedReview()&&!issuePick()&&!images().length&&!excluded().length&&!immediate&&previousGroup?.state==="choice"&&previousGroup.mode==="compare"&&multi()&&mode()==="compare"&&
      JSON.stringify(previousGroup.meta.team.map(p=>[p.harness,p.access,p.model,p.effort]))===JSON.stringify(team().map(p=>[p.harness,p.access,p.model,p.effort]))){
      decide(previousGroup,{action:"follow",goal:goalId(),refs:refArgs(),text},()=>{draft.set("");materials.set([])});return;
    }
    if(!immediate&&!multi()&&current()?.turns.some(t=>owner(t.turn)===goalId()&&((t.round?.state==="choice"&&t.round.mode!=="compare")||t.round?.state==="paused"))){
      error.set("请先采纳、结束或保留上轮结果，再单独发送");return;
    }
    if(extra&&intent){
      const accessFor=()=>!cwd()||intent==="talk"?"read" as const:draftAccess(access());
      const self=seats.find(seat=>seat.harness===target()&&seat.n<=1);
      const mine={...config(),model:self?.model??config().model,effort:self?.effort??config().effort,harness:target(),access:accessFor()};
      const others=guests.map(seat=>({harness:seat.harness,model:seat.model,effort:seat.effort,access:accessFor()}));
      const next=withYou?[mine,...others]:others;
      if(next.length<2){error.set("还需要再指定一位执行者");return}
      teams.set({...teams(),[sid()]:next});mode.set(intent==="talk"?"talk":"compare");
    }
    const sendTarget=only?only.harness:target();
    const sendNativePerm=sendTarget==="auto"?undefined:nativePermissionFor(sendTarget);
    const sendSmartAssist=sendTarget==="auto"?undefined:smartRiskAssistFor(sendTarget);
    const batchTeam=multi()&&!only?team().map(p=>{
      const mSel=p.nativePermission??nativePermissionFor(p.harness);
      const mSmart=typeof p.smartRiskAssist==="boolean"?p.smartRiskAssist:smartRiskAssistFor(p.harness);
      const isReadOnly=!cwd()||mode()==="talk";
      return {...p,window:capacity(p),access:isReadOnly?"read":draftAccess(p.access),nativePermission:isReadOnly?readOnlySelectionFor(p.harness):mSel,smartRiskAssist:mSmart};
    }):immediate?[{...prefs,window:capacity({harness:sendTarget,model:prefs.model}),harness:sendTarget,access:perm==="full"?"ask":perm,nativePermission:sendNativePerm,smartRiskAssist:sendSmartAssist}]:undefined;
    void act("send",{drawing:chatView()===1?drawingOptions():undefined,policy:executionPolicy(),session,goal:session?goalId():undefined,issueRef:selectedReview()||issuePick()||undefined,text,titleInput,stage,window:capacity({harness:sendTarget,model:prefs.model}),images:images(),refs:refArgs(),route:multi()||only?undefined:route(),exclude:excluded(),...destination,...prefs,access:perm,nativePermission:sendNativePerm,smartRiskAssist:sendSmartAssist,cwd:project(),queue:confirmed,immediate,team:batchTeam,mode:multi()&&!only?mode():"side"},(v:{session:number})=>{
      clearMatch();clearPolicy();
      if(stage){organizer.set("queue");queue.set(false)}
      excluded.set([]);receipt.set(null);wf.intent.set(-1);
      if(!only||!only.once)targets.set(v.session,destination);
      book.delete(scopeKey());drafts.delete(session);savedFiles.delete(session);materials.set([]);
      if(!session&&multi()&&!only){
        teams.set({...teams(),[v.session]:team(),0:[]});modes.set(v.session,mode());
      }
      if(!session||perm==="full"){
        const next={...overrides()};
        delete next[previous];
        next[[v.session,cwd(),target()].join(":")]=perm==="full"?"ask":perm;
        overrides.set(next);
        if(perm==="full"&&sendTarget!=="auto"){
          const nextNative={...nativePermOverrides()};
          delete nextNative[permKey(sendTarget)];
          nativePermOverrides.set(nextNative);
        }
        if(!(only&&only.once))configs.set({...configs(),[[v.session,cwd(),target()].join(":")]:prefs});
      }
      if(!session){reflow(dropBox,245);fadeOut(115)}
      batch(()=>{sid.set(v.session);autoBypass.set("");draft.set("");if (!session) project.set(null);});
      if(lineDraft())setTimeout(restoreLine,0);
    });
  }
  async function pick() {
    if(pending())return;
    pending.set(true);error.set("");
    let path:string|null;
    try{
      path=await request<string|null>("pickFolder");
    }catch(e){
      if(!stopped)error.set((e as Error).message);
      return;
    }finally{pending.set(false)}
    // switchTo ignores navigation while a native request is pending.
    if(path&&!stopped)chooseProject(path);
  }
  const repoBrief = linkedSignal<RepoBrief | null>(() => { cwd(); return null; });
  const repoBusy = signal(false);
  let repoSerial = 0;
  async function loadRepoBrief() {
    const path = cwd();
    const session = sid();
    const seq = ++repoSerial;
    if (!path) return;
    try {
      const value = await request<RepoBrief | null>("git", { session, cwd: path, action: "brief" });
      if (seq === repoSerial && cwd() === path && !stopped) {
        repoBrief.set(value && typeof value.isRepo === "boolean" ? value : null);
      }
    } catch {
      if (seq === repoSerial && cwd() === path && !stopped) repoBrief.set(null);
    }
  }
  effect(() => {
    const path = cwd();
    sid();
    data().active.length;
    if (!path) return;
    queueMicrotask(() => { if (!stopped) void loadRepoBrief(); });
  });
  async function switchBranch(name: string, create = false) {
    const path = cwd();
    if (!path || repoBusy() || !name.trim()) return false;
    repoBusy.set(true); error.set("");
    try {
      const next = await request<RepoBrief>("git", { session: sid(), cwd: path, action: "quickSwitch", branch: name.trim(), create });
      if (cwd() === path && !stopped) repoBrief.set(next);
      return true;
    } catch (e) {
      if (!stopped) error.set((e as Error).message);
      return false;
    } finally {
      repoBusy.set(false);
    }
  }
  async function createWorktreeSession(branchName = "") {
    const path = cwd();
    if (!path || repoBusy()) return false;
    repoBusy.set(true); error.set("");
    try {
      const res = await request<{ path: string; branch: string }>("git", { session: sid(), cwd: path, action: "newWorktree", branch: branchName.trim() });
      if (res?.path && !stopped) chooseProject(res.path);
      return true;
    } catch (e) {
      if (!stopped) error.set((e as Error).message);
      return false;
    } finally {
      repoBusy.set(false);
    }
  }
  function chooseProject(path:string|null){
    switchTo(0,path);
    if(path)void request<Access>("defaults",{session:0,cwd:path}).then(value=>projectPrefs.set({...projectPrefs(),[path]:value})).catch(()=>{});
  }
  function compose(text:string,h:Harness){
    if(draft().trim()){error.set("请先处理输入框里的草稿");return;}
    select(h);draft.set(text);
  }
  function jumpToOldestBlocking(){
    withdrawAllDeliveredNotifications();
    const oldest = findOldestBlockingItem(attentionItems());
    inboxWorkspace.set("__all__");
    inboxLane.set("actionable");
    if (oldest) inboxKey.set(oldest.id);
    go("inbox");
  }
  return {parallel,setParallel,mergeFailure,handleMergeError,policyConflict,suggestFlow,explicit,missionOpen,policy,clearPolicy,mission,attention,coordination,goalTitle,goalId,activeGoal,owner,changeGoal,selection,matchChoices,issuePick,clearMatch,chooseIssue,capacity,openJob,resultPulse,resultPlace,rememberResult,openResult,organizer,staging,flushDraft,discardImport,editing,budgetError,budgetTargets,estimates,toggleKeep,location,jumpTurn,steerable,steer,importIssues,importScope,importing,addFiles,imageWarning,images,editorPositions,openInbox,nodePatch,openPatch,nodeChange,humanDrafts,inboxKey,inboxResult,inDiscussion,chooseSpeaker,speaker,nextSpeaker,selectAnswer,ruleEditing,keepAutomation,trail,showModel,modelOpen,openModels,catalogErrors,configureAt,allEfforts,applyRecipients,recipients,newRecipient,chatWidth,visiblePanel,compactPanel,maximized,forceSide,paneSize,splitRoom,returnTool,closePanel,togglePanel,
    pages,activity,back,projectTabs,reviewsDraft,answers,scrollOffsets,expanded,selectedAnswers,hasRequests,asking,terminalWindow,dockLeft,dockHeight,commitJump,repoPage,consoleOpen,launcher,panelWidth,reuse,pin,into,composerBox,drop,decisions,jump,locate,editKey,lineDraft,askLine,restoreLine,desk,deskTab,here,elsewhere,cut,point,manage,deskAction,switchSpace,choicesForProject,skills,mentions,called,tuneSeat,schemaFor,capabilitiesFor,riskTierOf,permissionContextKind,nativePermissionFor,smartRiskAssistFor,setNativePermission,setSmartRiskAssist,rememberNativePermission,previewRoute,classify,classifying,route,agents,choices,autoBypass,autoSeed,autoIntent,propose,proposalSeed,createRule,library,readLibrary,memory,projectRoot,openProject,inspect,inspectVisible,inspector,excluded,exclude,receipt,inspectTurn,wf,flowVisible,workflow,planWith,planning,openFlow,toggleFlow,addMaterial,runningCount,team,multi,mode,index,editInstance,host,decide,compareFiles,compareGroup,compareMember,compareId,badge,latest,focusEvent,willCompact,editors,cwd,chooseProject,compose,archives,config,configure,catalog,loading,loadModels,overrides,access,permission,remember,
    materials,attach,events,feedback,changes,panel,floating,visibleSide,tab,show,data,ready,error,pending,page,sid,project,side,choice,draft,queue,chatView,drawing,setDrawing,drawingOptions,intentChoice,
    current,jobs,selected,busy,target,tools,missing,transfer,sessions,projects,stream,unavailable,
    showHarnessCallout,dismissHarnessCallout,repoBrief,repoBusy,loadRepoBrief,switchBranch,createWorktreeSession,focusMode,setFocusMode,refresh, switchTo,select,togglePlan,enterCollab,toggleStageMember,toggleWorkflowPlan,go,settingsTarget,settingsSection,openSettings,act,send,pick,
    resumeRequests,resumeRun,attentionItems,unreadActivity,threadAttention,openAttentionSource,inboxLane,inboxWorkspace,inboxShowHistory,jumpToOldestBlocking,
    memoryCapture,memoryFocusId,memoryToast,openMemoryCapture,closeMemoryCapture,notifyMemorySaved,openMemoryItem,
    activeRoomId,activeCompareRunId,activeCompareSubTab,activeWorkflowRunId,focusedWorkflowNodeKey,activeLivingPlan,sandboxAutoAllow,steerBanner,flowRevision,rollbackRequest,
    openOverviewPanel,openDiscussionRoom,openComparePanel,openWorkflowRun,steerNow,softPauseRun};
}
export type Client = ReturnType<typeof client>;

