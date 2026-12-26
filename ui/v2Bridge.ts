// Pure v2 Legato Daemon adapter for the 1:1 `main` Studio UI (`ui/client.ts`).
// Bridges `request(op, args)` directly to `crates/legato-daemon` (`legatod`)
// over UDS JSON-RPC 2.0 + zero-polling 32ms-coalesced PushEvent stream.

import { Storage, signal } from "nsh";
import { createRunBoards } from "./stores/runBoard.ts";
import type { BoardView, DrawingOptions } from "./generated/protocol.ts";
import { createPreviews } from "./stores/previews.ts";
import type { ThreadPreview } from "./generated/protocol.ts";
import { currentInterruption, latestRun } from "./stores/runResume.ts";
import type { MergeFailure } from "./mergeLogic.ts";
import { emptyWork, type Flow, type Graph, type Node as FlowNode, type StepKind, type Work } from "./flow";
import {
  type AgentAuthEvent,
  type AgentAuthStartResult,
  type AgentBinding,
  type AgentBindingEntry,
  type AgentCapabilities,
  type AgentCliSyncResult,
  type AgentInfo,
  type AgentSelection,
  type AttentionAskParams,
  type AttentionAskResult,
  type AttentionDecisionAction,
  type AttentionItem,
  type AttentionListParams,
  type AttentionListResult,
  type AttentionMarkReadResult,
  type AttentionMarkSeenResult,
  type AttentionResolveParams,
  type AttentionResolveResult,
  type AttentionRewriteCommandParams,
  type AttentionRewriteCommandResult,
  type AutoRouteDecision,
  type AutoRoutingConfig,
  type AutoRoutingGetResult,
  type BudgetDeleteResult,
  type BudgetIncident,
  type BudgetOverrideParams,
  type BudgetOverrideResult,
  type BudgetPolicy,
  type BudgetSummary,
  type BudgetUpsertParams,
  type CapabilityImportParams,
  type CapabilityImportResult,
  type CapabilityScanParams,
  type CapabilityScanResult,
  type CapabilityScopeSetParams,
  type CapabilityScopeSetResult,
  type ClaudeNativeMemoryMode,
  type CompareJudgeResult,
  type ConcurrencyLimits,
  type ContextReceiptDetail,
  type CustomAcpDeleteResult,
  type CustomAcpHarnessSpec,
  type CustomAcpListResult,
  type CustomAcpUpsertParams,
  type DaemonStatus,
  type DiscussionAddParticipantParams,
  type DiscussionConvergeParams,
  type DiscussionDecideTradeoffParams,
  type DiscussionDetailResult,
  type DiscussionInterjectParams,
  type DiscussionRoom,
  type DoctorParams,
  type DoctorReport,
  type DreamingReport,
  type EntityReference,
  type ExecutionSlot,
  type ExitPlanAction,
  type FailoverOfferEvent,
  type GatewayStatus,
  type GitTurnDiffParams,
  type GitTurnDiffResult,
  type HandoffReceipt,
  type HarnessPermissionSchema,
  type IntentAnalyzeParams,
  type IntentAnalyzeResult,
  type IsolationMode,
  type LocalEngineInfo,
  type McpApproveQuarantineParams,
  type McpAuditListParams,
  type McpAuditListResult,
  type McpConfirmStdioParams,
  type McpDeleteParams,
  type McpDeleteResult,
  type McpDiscoveryConfig,
  type McpDiscoveryConfigSetParams,
  type McpImportJsonParams,
  type McpImportJsonResult,
  type McpListParams,
  type McpListResult,
  type McpOAuthRevokeParams,
  type McpOAuthSessionView,
  type McpOAuthStartParams,
  type McpParseJsonParams,
  type McpParseJsonResult,
  type McpScanNativeParams,
  type McpScanNativeResult,
  type McpServerView,
  type McpSetScopeParams,
  type McpSetStrictModeParams,
  type McpSetToolPolicyParams,
  type McpStrictModeResult,
  type McpSurfacePolicy,
  type McpSurfacePolicySetParams,
  type McpTestParams,
  type McpTestResult,
  type McpToolsParams,
  type McpToolsResult,
  type McpUpsertParams,
  type LivingPlanDraft,
  type MemoryAutoSettings,
  type MemoryDeleteResult,
  type MemoryExportToCliParams,
  type MemoryExportToCliResult,
  type MemoryImportApplyParams,
  type MemoryImportApplyResult,
  type MemoryImportScanParams,
  type MemoryImportScanResult,
  type MemoryItem,
  type MemoryKind,
  type MemoryListParams,
  type MemoryListResult,
  type MemoryPreviewInjectionParams,
  type MemoryPreviewInjectionResult,
  type MemoryResolveSuggestionParams,
  type MemoryRevisionsResult,
  type MemoryScope,
  type MemoryUndoResult,
  type MemoryUpsertParams,
  type NativePermissionSelection,
  type NodeArtifact,
  type OscTerminalBlock,
  type Patch,
  type PatchGetDiffResult,
  type PatchQuickReviewParams,
  type PatchWalkthroughParams,
  type PatchWalkthroughResult,
  type PermissionContextKind,
  type PermissionMode,
  type PermissionRiskTier,
  type PlanInlineComment,
  type PolicyDeleteParams,
  type PolicyDeleteResult,
  type PolicyListParams,
  type PolicyListResult,
  type PolicyListSessionGrantsParams,
  type PolicyRevokeParams,
  type PolicyRule,
  type PolicyUpsertParams,
  type PolicyWorkflowStrictParams,
  type PolicyWorkflowStrictResult,
  PROTOCOL_VERSION,
  type ProviderConfigView,
  type ProviderListResult,
  type ProviderPresetInfo,
  type ProviderTestParams,
  type ProviderTestResult,
  type ProviderUpsertParams,
  type PushEvent,
  type QueuedThreadMessage,
  type QuickReviewResult,
  type RateLimitHold,
  type ResourceGuardSnapshot,
  type RollbackMode,
  type RoomMessage,
  type RoutingGroupInfo,
  type RoutingUpsertParams,
  type Run,
  type RunActivityEvent,
  type RunCrossDiscussParams,
  type RunDagBorrowParams,
  type RunDagBorrowResult,
  type RunDagResumeAfterChatParams,
  type RunDagReworkParams,
  type RunDiscardCompareParams,
  type RunDiscardCompareResult,
  type RunEscalateCompareParams,
  type RunFuseParams,
  type RunFuseResult,
  type RunNode,
  type RunPlanCommentAddParams,
  type RunPlanCommentsListParams,
  type RunReverifyCompareParams,
  type RunShape,
  type RunStartParams,
  type RunStartResult,
  type RunSteerResult,
  type RunSubrunCancelParams,
  type RunSubrunCancelResult,
  type RunSubrunsParams,
  type RunSubrunSteerParams,
  type RunSubrunSteerResult,
  type SessionGoalConfig,
  type SetupPtyOutputEvent,
  type SetupPtyStartResult,
  type SkillDeleteParams,
  type SkillDeleteResult,
  type SkillHistoryParams,
  type SkillHistoryResult,
  type SkillInstallParams,
  type SkillInstallResult,
  type SkillListParams,
  type SkillListResult,
  type SkillPreviewParams,
  type SkillPreviewResult,
  type SkillReadParams,
  type SkillReadResult,
  type SkillRollbackParams,
  type SkillSaveParams,
  type SkillSaveResult,
  type SkillSetScopeParams,
  type SkillUpdateParams,
  type SkillUpdateResult,
  type SkillView,
  type SlotCooldownInfo,
  type SpotlightStatus,
  type SubRunDelegateRecord,
  type TerminalBlock,
  type Thread,
  type ThreadContextReceiptResult,
  type ThreadGoalSetParams,
  type ThreadGoalStopResult,
  type ThreadLedger,
  type ThreadLedgerGetResult,
  type ThreadQueueDeleteResult,
  type ThreadQueueReorderResult,
  type ThreadQueueUpdateParams,
  type ThreadRollbackParams,
  type ThreadRollbackPreviewResult,
  type ThreadRollbackResult,
  type ThreadSummarizeContinueParams,
  type ThreadSummarizeContinueResult,
  type WorkflowDeleteResult,
  type WorkflowPlanParams,
  type WorkflowRecord,
  type WorkflowResumeParams,
  type WorkflowRpiTemplateResult,
  type WorkflowSaveParams,
  type WorkflowTemplate,
  type WorkflowValidateResult,
  type Workspace,
  type WorkspaceHarnessPermission,
  type WorktreeLeaseRecord,
  type WorktreeSpotlightEnableParams,
} from "./generated/protocol.ts";
import { PushEventBatcher } from "./stores/deltaBatcher.ts";
import {
  countActionableAttention,
  countUnreadActivity,
} from "./stores/inboxLogic.ts";
import {
  dismissItemNotification,
  maybeNotifyAttentionItem,
  syncAppDockBadge,
} from "./systemNotify.ts";
import { createDefaultTransport, DaemonRpcError } from "./transport/daemon.ts";
import { errorMessage, tr } from "./i18n/index.ts";

const transport = createDefaultTransport();
export const runBoardViews = signal<ReadonlyMap<string,BoardView>>(new Map());
export const runBoardErrors = signal<ReadonlySet<string>>(new Set());
export const runBoards=createRunBoards(transport,(views,failed)=>{runBoardViews.set(views);runBoardErrors.set(failed);});
export function watchRunBoards(ids:string[]) {
  if(ids.length)ensureSubscribed();
  runBoards.scope(ids);
}
export const previewRows = signal<ReadonlyMap<string,ThreadPreview>>(new Map());
export const v2Previews = createPreviews(transport, rows => previewRows.set(rows));

// Stable bidirectional numeric <-> UUID registries for `main` UI numeric IDs.
let nextSessionNum = 1;
let nextTurnNum = 1;
let nextQuestionNum = 1;
let nextRuleNum = 1;
let nextPatchNum = 1;
let nextFlowNum = 1;
let nextCiteNum = 1;

interface CitedMaterialRecord {
  id: number;
  name: string;
  parent?: string;
  text: string;
  rev: string;
  source: Record<string, unknown>;
  live: boolean;
  entityRef?: EntityReference;
}

const citedMaterials = new Map<number, CitedMaterialRecord>();

const IMAGE_EXT_RE = /\.(?:png|jpe?g|gif|webp|bmp|heic|heif|tiff?|ico)$/i;

function decodeBase64Utf8(b64: string): string {
  const bin = atob(b64);
  if (bin.length > 192 * 1024) {
    throw new Error(tr("文本附件超过 192 KiB 上限，请精简后重试。", "Text attachment exceeds 192 KiB limit."));
  }
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    const code = bin.charCodeAt(i);
    if (code === 0) {
      throw new Error(tr("暂不支持二进制文件附件，请附加文本或代码文件。", "Binary files are not supported — attach text or code files instead."));
    }
    bytes[i] = code;
  }
  if (typeof TextDecoder !== "undefined") {
    return new TextDecoder("utf-8", { fatal: false }).decode(bytes);
  }
  let out = "";
  for (let i = 0; i < bytes.length; i++) out += String.fromCharCode(bytes[i]!);
  return out;
}

const threadUuidToNum = new Map<string, number>();
const threadNumToUuid = new Map<number, string>();
const runUuidToNum = new Map<string, number>();
const runNumToUuid = new Map<number, string>();
const approvalUuidToNum = new Map<string, number>();
const approvalNumToUuid = new Map<number, string>();
const ruleUuidToNum = new Map<string, number>();
const ruleNumToUuid = new Map<number, string>();
const patchUuidToNum = new Map<string, number>();
const patchNumToUuid = new Map<number, string>();
const flowIdToNum = new Map<string, number>();
const flowNumToTemplate = new Map<number, WorkflowTemplate>();
const flowNumToSavedWorkflow = new Map<number, WorkflowRecord>();
const pendingAutoProposals = new Map<number, { state: string; draft?: unknown; error?: string }>();
let nextAutoProposalTurn = 900_000;

function sessionNum(uuid: string): number {
  let n = threadUuidToNum.get(uuid);
  if (n === undefined) {
    n = nextSessionNum++;
    threadUuidToNum.set(uuid, n);
    threadNumToUuid.set(n, uuid);
  }
  return n;
}

function turnNum(uuid: string): number {
  let n = runUuidToNum.get(uuid);
  if (n === undefined) {
    n = nextTurnNum++;
    runUuidToNum.set(uuid, n);
    runNumToUuid.set(n, uuid);
  }
  return n;
}

function questionNum(uuid: string): number {
  let n = approvalUuidToNum.get(uuid);
  if (n === undefined) {
    n = nextQuestionNum++;
    approvalUuidToNum.set(uuid, n);
    approvalNumToUuid.set(n, uuid);
  }
  return n;
}

function ruleNum(uuid: string): number {
  let n = ruleUuidToNum.get(uuid);
  if (n === undefined) {
    n = nextRuleNum++;
    ruleUuidToNum.set(uuid, n);
    ruleNumToUuid.set(n, uuid);
  }
  return n;
}

function patchNum(uuid: string): number {
  let n = patchUuidToNum.get(uuid);
  if (n === undefined) {
    n = nextPatchNum++;
    patchUuidToNum.set(uuid, n);
    patchNumToUuid.set(n, uuid);
  }
  return n;
}

function flowNum(tpl: WorkflowTemplate): number {
  let n = flowIdToNum.get(tpl.id);
  if (n === undefined) {
    n = nextFlowNum++;
    flowIdToNum.set(tpl.id, n);
  }
  flowNumToTemplate.set(n, tpl);
  return n;
}

// Live push state maintained strictly from `Daemon.subscribe()` (zero polling).
const streamByNode = new Map<string, string>();
const streamByRun = new Map<string, string>();
const handoffByRun = new Map<string, HandoffReceipt>();
const failoverOfferByRun = new Map<string, FailoverOfferEvent>();
const latestRuns = new Map<string, Run>();
const latestNodes = new Map<string, RunNode>();
const missingInterruptionIds = new Set<string>();
const lastLeaseEpochById = new Map<string, number>();
const lastFailoverEpochByRun = new Map<string, number>();
const setupLogsByAgent = new Map<string, string[]>();
const authStateByAgent = new Map<string, AgentAuthEvent>();
const ptyListenersBySession = new Map<string, Set<(ev: SetupPtyOutputEvent) => void>>();
const terminalBlocks = new Map<string, TerminalBlock>();
const terminalBuffers = new Map<string, string>();
let cachedGatewayStatus: GatewayStatus | null = null;
let cachedProviders: ProviderConfigView[] = [];
let cachedRoutingGroups: RoutingGroupInfo[] = [];
let cachedMcpServers: McpServerView[] = [];
let cachedSkills: SkillView[] = [];
let cachedMemoryItems: MemoryItem[] = [];
const cachedMcpOAuthByServer = new Map<string, McpOAuthSessionView>();
const attentionItemsById = new Map<string, AttentionItem>();
const activitiesByRun = new Map<string, RunActivityEvent[]>();
const discussionsByThread = new Map<string, DiscussionRoom[]>();
const discussionsById = new Map<string, DiscussionRoom>();
const roomMessagesByRoom = new Map<string, RoomMessage[]>();
const leasesByThread = new Map<string, WorktreeLeaseRecord[]>();
const leasesByRun = new Map<string, WorktreeLeaseRecord[]>();
const artifactsByRun = new Map<string, NodeArtifact[]>();
const queuedMessagesByThread = new Map<string, QueuedThreadMessage[]>();
const ledgerByThread = new Map<string, ThreadLedger>();
const runsByThread = new Map<string, Run[]>();
const nodesByRunCache = new Map<string, RunNode[]>();
const subrunsByThread = new Map<string, SubRunDelegateRecord[]>();
const goalByThread = new Map<string, SessionGoalConfig | null>();
let cachedResourceGuard: ResourceGuardSnapshot | null = null;
let cachedRateLimitHolds: RateLimitHold[] = [];
let cachedBudgetIncidents: BudgetIncident[] = [];
const resourceListeners = new Set<(snap: ResourceGuardSnapshot) => void>();
const autoSavedMemories: MemoryItem[] = [];
let lastDurableSeq = 0;
let replaying = false;

function nextClientRequestId(prefix = "ui"): string {
  try {
    if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
      return `${prefix}_${crypto.randomUUID()}`;
    }
  } catch {
    // Fallback below.
  }
  return `${prefix}_${Date.now()}_${Math.random().toString(36).slice(2, 11)}`;
}

function rememberRun(run: Run): Run {
  const current = latestRun(latestRuns.get(run.id), run);
  latestRuns.set(run.id, current);
  return current;
}

function rememberNode(node: RunNode): RunNode {
  const current = latestNodes.get(node.id);
  if (current && (node.attempt_epoch ?? 1) < (current.attempt_epoch ?? 1)) return current;
  latestNodes.set(node.id, node);
  return node;
}

function visibleActivity(item: AttentionItem): boolean {
  return !missingInterruptionIds.has(item.id) && currentInterruption(item, latestRuns.get(item.run_id ?? ""));
}

function upsertAttentionItemCache(item: AttentionItem): void {
  attentionItemsById.set(item.id, item);
  const all = [...attentionItemsById.values()];
  syncAppDockBadge(countActionableAttention(all));
  if (item.status === "resolved" || item.status === "expired") {
    dismissItemNotification(item.id);
  } else {
    void maybeNotifyAttentionItem(item);
  }
}

function applyDurableEvent(ev: PushEvent): V2PushKind {
  v2Previews.observe(ev);
  let kind: V2PushKind = "delta";
  if (ev.event === "run_delta") {
    streamByNode.set(ev.data.node_id, (streamByNode.get(ev.data.node_id) ?? "") + ev.data.chunk);
    streamByRun.set(ev.data.run_id, (streamByRun.get(ev.data.run_id) ?? "") + ev.data.chunk);
  } else if (ev.event === "run_node_updated") {
    if (rememberNode(ev.data) !== ev.data) return "delta";
    kind = "structural";
    if (ev.data.output_md) streamByNode.set(ev.data.id, ev.data.output_md);
  } else if (ev.event === "run_updated") {
    if (rememberRun(ev.data) !== ev.data) return "delta";
    kind = "structural";
    if (
      ev.data.status === "succeeded" ||
      ev.data.status === "interrupted" ||
      ev.data.status === "failed" ||
      ev.data.status === "cancelled"
    ) {
      streamByRun.delete(ev.data.id);
    }
  } else if (ev.event === "handoff_prepared") {
    kind = "structural";
    handoffByRun.set(ev.data.run_id, ev.data);
  } else if (ev.event === "failover_offered") {
    const incomingEpoch = ev.data.attempt_epoch ?? 1;
    const prevEpoch = lastFailoverEpochByRun.get(ev.data.run_id) ?? 0;
    if (incomingEpoch < prevEpoch) return "delta";
    lastFailoverEpochByRun.set(ev.data.run_id, incomingEpoch);
    kind = "structural";
    failoverOfferByRun.set(ev.data.run_id, ev.data);
  } else if (ev.event === "attention_changed") {
    kind = "structural";
    upsertAttentionItemCache(ev.data);
  } else if (ev.event === "attention_message_added") {
    kind = "structural";
    const msg = ev.data;
    const existing = attentionItemsById.get(msg.item_id);
    if (existing) {
      const idx = existing.messages.findIndex((m) => m.id === msg.id);
      const nextMsgs =
        idx === -1
          ? [...existing.messages, msg]
          : existing.messages.map((m, i) => (i === idx ? msg : m));
      attentionItemsById.set(msg.item_id, { ...existing, messages: nextMsgs });
    }
  } else if (ev.event === "agent_status_changed") {
    kind = "structural";
    const next = cachedAgents.filter((a) => a.id !== ev.data.id);
    next.push(ev.data);
    recordAgents(next);
  } else if (ev.event === "agent_setup_progress") {
    kind = "structural";
    const prev = setupLogsByAgent.get(ev.data.agent_id) ?? [];
    setupLogsByAgent.set(ev.data.agent_id, [...prev.slice(-24), ev.data.line]);
  } else if (ev.event === "agent_auth_updated") {
    kind = "structural";
    authStateByAgent.set(ev.data.agent_id, ev.data);
  } else if (ev.event === "gateway_updated") {
    kind = "structural";
    cachedGatewayStatus = ev.data;
  } else if (ev.event === "mcp_state_changed") {
    kind = "structural";
    const idx = cachedMcpServers.findIndex((s) => s.id === ev.data.id);
    cachedMcpServers =
      idx === -1
        ? [...cachedMcpServers, ev.data]
        : cachedMcpServers.map((s, i) => (i === idx ? ev.data : s));
  } else if (ev.event === "mcp_oauth_updated") {
    kind = "structural";
    cachedMcpOAuthByServer.set(ev.data.server_id, ev.data);
  } else if (ev.event === "skill_state_changed") {
    kind = "structural";
    const idx = cachedSkills.findIndex((s) => s.id === ev.data.id);
    cachedSkills =
      idx === -1
        ? [...cachedSkills, ev.data]
        : cachedSkills.map((s, i) => (i === idx ? ev.data : s));
  } else if (ev.event === "memory_suggested") {
    kind = "structural";
    const idx = cachedMemoryItems.findIndex((m) => m.id === ev.data.id);
    cachedMemoryItems =
      idx === -1
        ? [ev.data, ...cachedMemoryItems]
        : cachedMemoryItems.map((m, i) => (i === idx ? ev.data : m));
  } else if (ev.event === "memory_updated") {
    kind = "structural";
    void transport
      .call("memory.list", {})
      .then((res) => {
        if (Array.isArray(res?.items)) {
          cachedMemoryItems = res.items;
          emitPush("structural");
        }
      })
      .catch(() => {});
  } else if (ev.event === "terminal_output") {
    terminalBuffers.set(
      ev.data.block_id,
      (terminalBuffers.get(ev.data.block_id) ?? "") + ev.data.chunk,
    );
  } else if (ev.event === "terminal_block_updated") {
    kind = "structural";
    terminalBlocks.set(ev.data.id, ev.data);
  } else if (ev.event === "run_activity") {
    kind = "delta";
    const list = activitiesByRun.get(ev.data.run_id) ?? [];
    list.push(ev.data);
    if (list.length > 200) list.splice(0, list.length - 200);
    activitiesByRun.set(ev.data.run_id, list);
  } else if (ev.event === "thread_ledger_updated") {
    kind = "structural";
    ledgerByThread.set(ev.data.thread_id, ev.data);
  } else if (ev.event === "discussion_updated") {
    kind = "structural";
    discussionsById.set(ev.data.id, ev.data);
    const list = discussionsByThread.get(ev.data.thread_id) ?? [];
    const idx = list.findIndex((r) => r.id === ev.data.id);
    const next = idx === -1 ? [ev.data, ...list] : list.map((r, i) => (i === idx ? ev.data : r));
    discussionsByThread.set(ev.data.thread_id, next);
  } else if (ev.event === "room_message_created") {
    kind = "structural";
    const list = roomMessagesByRoom.get(ev.data.room_id) ?? [];
    if (!list.some((m) => m.id === ev.data.id)) {
      roomMessagesByRoom.set(ev.data.room_id, [...list, ev.data]);
    }
  } else if (ev.event === "worktree_lease_updated") {
    const incomingEpoch = ev.data.lease_epoch ?? 1;
    const prevEpoch = lastLeaseEpochById.get(ev.data.id) ?? 0;
    if (incomingEpoch < prevEpoch) return "delta";
    lastLeaseEpochById.set(ev.data.id, incomingEpoch);
    kind = "structural";
    const tList = leasesByThread.get(ev.data.thread_id) ?? [];
    const tIdx = tList.findIndex((l) => l.id === ev.data.id);
    leasesByThread.set(
      ev.data.thread_id,
      tIdx === -1 ? [ev.data, ...tList] : tList.map((l, i) => (i === tIdx ? ev.data : l)),
    );
    const rList = leasesByRun.get(ev.data.run_id) ?? [];
    const rIdx = rList.findIndex((l) => l.id === ev.data.id);
    leasesByRun.set(
      ev.data.run_id,
      rIdx === -1 ? [...rList, ev.data] : rList.map((l, i) => (i === rIdx ? ev.data : l)),
    );
  } else if (ev.event === "node_artifact_created") {
    kind = "structural";
    const list = artifactsByRun.get(ev.data.run_id) ?? [];
    if (!list.some((a) => a.id === ev.data.id)) {
      artifactsByRun.set(ev.data.run_id, [...list, ev.data]);
    }
  } else if (ev.event === "thread_queue_updated") {
    kind = "structural";
    queuedMessagesByThread.set(ev.data.thread_id, ev.data.items);
  } else if (ev.event === "memory_auto_saved") {
    kind = "structural";
    autoSavedMemories.unshift(ev.data);
    if (autoSavedMemories.length > 20) autoSavedMemories.length = 20;
  } else if (ev.event === "spotlight_changed") {
    kind = "structural";
    spotlightByWorkspace.set(ev.data.workspace_id, ev.data);
  } else if (ev.event === "sub_run_updated") {
    kind = "structural";
    const list = subrunsByThread.get(ev.data.thread_id) ?? [];
    const idx = list.findIndex((s) => s.id === ev.data.id);
    subrunsByThread.set(
      ev.data.thread_id,
      idx === -1 ? [ev.data, ...list] : list.map((s, i) => (i === idx ? ev.data : s)),
    );
  } else if (ev.event === "session_goal_updated") {
    kind = "structural";
    goalByThread.set(ev.data.thread_id, ev.data);
  } else if (ev.event === "budget_alert") {
    kind = "structural";
    const idx = cachedBudgetIncidents.findIndex((i) => i.id === ev.data.id);
    cachedBudgetIncidents =
      idx === -1
        ? [ev.data, ...cachedBudgetIncidents]
        : cachedBudgetIncidents.map((item, i) => (i === idx ? ev.data : item));
  } else if (ev.event === "rate_limit_hold_updated") {
    kind = "structural";
    const idx = cachedRateLimitHolds.findIndex((h) => h.slot_key === ev.data.slot_key);
    cachedRateLimitHolds =
      idx === -1
        ? [ev.data, ...cachedRateLimitHolds]
        : cachedRateLimitHolds.map((h, i) => (i === idx ? ev.data : h));
  } else if (ev.event === "resource_guard_updated") {
    kind = "delta";
    cachedResourceGuard = ev.data;
    cachedRateLimitHolds = ev.data.active_holds;
  } else {
    kind = "structural";
  }
  return kind;
}

async function replayMissedEventsAfterReconnect(
  sinceSeqOverride?: number,
  liveSeqFloor?: number,
): Promise<void> {
  if (replaying) return;
  replaying = true;
  const sinceSeq = sinceSeqOverride ?? lastDurableSeq;
  try {
    const res = await transport.call("events.replay", {
      since_seq: sinceSeq,
      limit: 500,
    });
    if (res.needs_snapshot) {
      await v2AttentionRefresh();
    } else {
      for (const item of res.events) {
        if (item.seq > lastDurableSeq) {
          lastDurableSeq = item.seq;
          applyDurableEvent(item.event);
        }
      }
      if (res.latest_seq > lastDurableSeq) {
        lastDurableSeq = res.latest_seq;
      }
    }
    if (liveSeqFloor && liveSeqFloor > lastDurableSeq) {
      lastDurableSeq = liveSeqFloor;
    }
    emitPush("structural");
  } catch {
    // Fallback to full attention refresh on reconnect errors.
    await v2AttentionRefresh().catch(() => {});
  } finally {
    replaying = false;
  }
}

export type V2PushKind = "delta" | "structural";
const pushListeners = new Set<(kind: V2PushKind) => void>();
let deltaFlushTimer: ReturnType<typeof setTimeout> | null = null;
const DELTA_COALESCE_MS = 32;

function dispatchPushNow(kind: V2PushKind): void {
  for (const fn of pushListeners) {
    try {
      fn(kind);
    } catch {
      // Isolate listener errors.
    }
  }
}

function emitPush(kind: V2PushKind): void {
  if (kind === "structural") {
    if (deltaFlushTimer !== null) {
      clearTimeout(deltaFlushTimer);
      deltaFlushTimer = null;
    }
    dispatchPushNow("structural");
    return;
  }
  if (deltaFlushTimer !== null) return;
  deltaFlushTimer = setTimeout(() => {
    deltaFlushTimer = null;
    dispatchPushNow("delta");
  }, DELTA_COALESCE_MS);
}

const fileMtimeByKey = new Map<string, number>();

function fileMtimeKey(wsId: string, relPath: string): string {
  return `${wsId}\0${relPath}`;
}

let subscribed = false;
let helloDone = false;
let activeWorkspaceId: string | null = null;
let cachedWorkspaces: Workspace[] = [];
let cachedAgents: AgentInfo[] = [];
let cachedAutoRouting: AutoRoutingConfig | null = null;
const cachedWsHarnessPerms = new Map<string, WorkspaceHarnessPermission[]>();
let cachedStatus: DaemonStatus | null = null;
let cachedTemplates: WorkflowTemplate[] = [];
let cachedSavedWorkflows: WorkflowRecord[] = [];
let cachedPatchesByRun = new Map<string, Patch[]>();
const ARCHIVED_THREADS_KEY = "legato.v2.archived_threads";
const archivedThreadIds = new Set<string>();
const defaultAccessByCwd = new Map<string, string>();
const rolledBackCutoffByThread = new Map<string, { targetRunId: string; cutoffCreatedAt: number }>();
const terminalOutputListeners = new Set<(blockId: string) => void>();
const oscBlocksBySession = new Map<string, OscTerminalBlock[]>();
const oscBlockListeners = new Set<(sessionId: string, block: OscTerminalBlock) => void>();
const spotlightByWorkspace = new Map<string, SpotlightStatus>();

export function onV2OscBlockCompleted(
  listener: (sessionId: string, block: OscTerminalBlock) => void,
): () => void {
  ensureSubscribed();
  oscBlockListeners.add(listener);
  return () => {
    oscBlockListeners.delete(listener);
  };
}

export function v2OscBlocksForSession(sessionId: string): OscTerminalBlock[] {
  return oscBlocksBySession.get(sessionId) ?? [];
}

export function v2SpotlightForWorkspace(workspaceId?: string | null): SpotlightStatus | null {
  if (!workspaceId) return null;
  return spotlightByWorkspace.get(workspaceId) ?? null;
}

export function v2ActiveSpotlights(): SpotlightStatus[] {
  return [...spotlightByWorkspace.values()].filter((s) => s.active);
}

export function onV2TerminalOutput(listener: (blockId: string) => void): () => void {
  terminalOutputListeners.add(listener);
  return () => {
    terminalOutputListeners.delete(listener);
  };
}

function persistArchivedThreads(): void {
  void Storage.setItem(ARCHIVED_THREADS_KEY, JSON.stringify([...archivedThreadIds])).catch(() => {});
}
const agentCatalogSig = new Map<string, string>();
const agentCatalogStamp = new Map<string, number>();
let agentStampSeq = 1;
let inFlightProbe: Promise<AgentInfo[]> | null = null;

function recordAgents(agents: AgentInfo[]): void {
  cachedAgents = agents;
  for (const a of agents) {
    const sig = JSON.stringify([
      a.availability,
      a.version,
      a.auth_source,
      a.active_binding,
      a.auth_methods?.length ?? 0,
      a.model_catalog.length,
      a.model_catalog.map((m) => [m.id, m.is_default, m.default_effort]),
    ]);
    if (agentCatalogSig.get(a.id) !== sig) {
      agentCatalogSig.set(a.id, sig);
      agentCatalogStamp.set(a.id, ++agentStampSeq);
    }
  }
}

async function probeAgentsDedup(): Promise<AgentInfo[]> {
  if (!inFlightProbe) {
    inFlightProbe = transport
      .call("agent.probe", {})
      .then((res) => {
        recordAgents(res.agents);
        return res.agents;
      })
      .finally(() => {
        inFlightProbe = null;
      });
  }
  return inFlightProbe;
}

const batcher = new PushEventBatcher((events) => {
  let kind: V2PushKind = "delta";
  for (const ev of events) {
    if (applyDurableEvent(ev) === "structural") {
      kind = "structural";
    }
  }
  for (const fn of pushListeners) {
    try {
      fn(kind);
    } catch {
      // Isolate listener errors.
    }
  }
}, 32);

function ensureSubscribed(): void {
  if (subscribed) return;
  subscribed = true;
  transport.subscribe(
    (seq: number, ev: PushEvent) => {
      if (seq > 0) {
        if (lastDurableSeq > 0 && seq > lastDurableSeq + 1) {
          // Capture the pre-gap cursor BEFORE advancing so `events.replay` recovers 100% of the missed range.
          const gapFrom = lastDurableSeq;
          void replayMissedEventsAfterReconnect(gapFrom, seq);
        } else if (!replaying && seq > lastDurableSeq) {
          lastDurableSeq = seq;
        }
      }
      if(ev.event==="run_board_changed"){runBoards.observe(ev.data);return;}
      // A new label never requires a full workspace or conversation refresh.
      if (ev.event === "thread_stage_summary_changed") {
        v2Previews.observe(ev);
        return;
      }
      // Deliver interactive mini-PTY chunks with zero batching latency.
      if (ev.event === "setup_pty_output") {
        const listeners = ptyListenersBySession.get(ev.data.session_id);
        if (listeners) {
          for (const fn of listeners) {
            try {
              fn(ev.data);
            } catch {
              // Isolate listener errors.
            }
          }
        }
        if (!ev.data.exited) return;
      }
      if (ev.event === "pty_block_completed") {
        const list = oscBlocksBySession.get(ev.data.session_id) ?? [];
        const next = [...list.slice(-19), ev.data];
        oscBlocksBySession.set(ev.data.session_id, next);
        for (const fn of oscBlockListeners) {
          try {
            fn(ev.data.session_id, ev.data);
          } catch {
            // Isolate listener errors.
          }
        }
        return;
      }
      if (ev.event === "resource_guard_updated") {
        cachedResourceGuard = ev.data;
        cachedRateLimitHolds = ev.data.active_holds;
        for (const fn of resourceListeners) {
          try {
            fn(ev.data);
          } catch {
            // Isolate listener errors.
          }
        }
        return;
      }
      // Route ephemeral terminal output directly to terminal buffers & listeners so fast stdout
      // never triggers a 32ms 7+N RPC `buildSnapshot()` storm!
      if (ev.event === "terminal_output") {
        terminalBuffers.set(
          ev.data.block_id,
          (terminalBuffers.get(ev.data.block_id) ?? "") + ev.data.chunk,
        );
        for (const fn of terminalOutputListeners) {
          try {
            fn(ev.data.block_id);
          } catch {
            // Isolate listener errors.
          }
        }
        return;
      }
      batcher.enqueue(ev);
    },
    () => {
      runBoards.reconnect();
      v2Previews.reconnect();
      void replayMissedEventsAfterReconnect();
    },
  );
}

export function onV2Push(listener: (kind: V2PushKind) => void): () => void {
  ensureSubscribed();
  pushListeners.add(listener);
  return () => {
    pushListeners.delete(listener);
  };
}

export function v2DaemonStatus(): DaemonStatus | null {
  return cachedStatus;
}

export function v2Workspaces(): Workspace[] {
  return cachedWorkspaces;
}

export function v2SessionNumForThread(threadId: string): number {
  return sessionNum(threadId);
}

export function v2TurnNumForRun(runId: string): number {
  return turnNum(runId);
}

export function v2AttentionSnapshot(): {
  items: AttentionItem[];
  actionableCount: number;
  unreadActivityCount: number;
  latestSeq: number;
} {
  const items = [...attentionItemsById.values()].filter(visibleActivity).sort((a, b) => b.updated_at - a.updated_at);
  return {
    items,
    actionableCount: countActionableAttention(items),
    unreadActivityCount: countUnreadActivity(items),
    latestSeq: lastDurableSeq,
  };
}

export function v2AttentionForThread(session: number): AttentionItem[] {
  const threadId = threadNumToUuid.get(session);
  if (!threadId) return [];
  return [...attentionItemsById.values()]
    .filter((i) => i.thread_id === threadId && visibleActivity(i))
    .sort((a, b) => b.created_at - a.created_at);
}

export async function v2AttentionRefresh(
  params?: AttentionListParams,
): Promise<AttentionListResult> {
  await ensureBootstrapped();
  const res = await transport.call("attention.list", {
    include_resolved: true,
    ...params,
  });
  if (!params?.workspace_id && !params?.thread_id && !params?.lane && !params?.status) {
    attentionItemsById.clear();
  }
  for (const item of res.items) {
    attentionItemsById.set(item.id, item);
  }
  if (res.latest_seq > lastDurableSeq) {
    lastDurableSeq = res.latest_seq;
  }
  syncAppDockBadge(res.actionable_count);
  return res;
}

export async function v2AttentionGet(itemId: string): Promise<AttentionItem> {
  await ensureBootstrapped();
  const item = await transport.call("attention.get", { item_id: itemId });
  attentionItemsById.set(item.id, item);
  return item;
}

export async function v2AttentionResolve(
  params: Omit<AttentionResolveParams, "client_request_id"> & { client_request_id?: string },
): Promise<AttentionResolveResult> {
  await ensureBootstrapped();
  const res = await transport.call("attention.resolve", {
    ...params,
    client_request_id: params.client_request_id || nextClientRequestId("resolve"),
  });
  upsertAttentionItemCache(res.item);
  emitPush("structural");
  return res;
}

export async function v2AttentionAsk(
  params: Omit<AttentionAskParams, "client_request_id"> & { client_request_id?: string },
): Promise<AttentionAskResult> {
  await ensureBootstrapped();
  const res = await transport.call("attention.ask", {
    ...params,
    client_request_id: params.client_request_id || nextClientRequestId("ask"),
  });
  attentionItemsById.set(res.item.id, res.item);
  emitPush("structural");
  return res;
}

export async function v2AttentionMarkRead(itemIds: string[]): Promise<AttentionMarkReadResult> {
  await ensureBootstrapped();
  const res = await transport.call("attention.mark_read", { item_ids: itemIds });
  const now = Date.now();
  for (const id of itemIds) {
    const it = attentionItemsById.get(id);
    if (it && it.read_at == null) {
      attentionItemsById.set(id, { ...it, read_at: now });
    }
  }
  emitPush("structural");
  return res;
}

export async function v2AttentionMarkSeen(itemIds: string[]): Promise<AttentionMarkSeenResult> {
  await ensureBootstrapped();
  const res = await transport.call("attention.mark_seen", { item_ids: itemIds });
  const now = Date.now();
  for (const id of itemIds) {
    const it = attentionItemsById.get(id);
    if (it && it.seen_at == null) {
      attentionItemsById.set(id, { ...it, seen_at: now });
    }
  }
  emitPush("structural");
  return res;
}

export async function v2AttentionRewriteCommand(
  params: AttentionRewriteCommandParams,
): Promise<AttentionRewriteCommandResult> {
  await ensureBootstrapped();
  return transport.call("attention.rewrite_command", params);
}

export async function v2AttentionRetrySummary(itemId: string): Promise<AttentionItem> {
  await ensureBootstrapped();
  const item = await transport.call("attention.retry_summary", { item_id: itemId });
  attentionItemsById.set(item.id, item);
  emitPush("structural");
  return item;
}

export function v2AgentSupportsToolPermissions(uiAgentId: string): boolean {
  const id = daemonAgentId(uiAgentId);
  const found = cachedAgents.find((a) => a.id === id);
  return found ? found.capabilities.tool_permissions : id !== "pi";
}

export function v2SetupLogs(agentId: string): string[] {
  return setupLogsByAgent.get(daemonAgentId(agentId)) ?? [];
}

export function v2AgentAuthState(uiAgentId: string): AgentAuthEvent | null {
  return authStateByAgent.get(daemonAgentId(uiAgentId)) ?? null;
}

export function v2ClearAgentAuthState(uiAgentId: string): void {
  authStateByAgent.delete(daemonAgentId(uiAgentId));
  emitPush("structural");
}

export function v2CachedGatewayStatus(): GatewayStatus | null {
  return cachedGatewayStatus;
}

export function v2CachedProviders(): ProviderConfigView[] {
  return cachedProviders;
}

export function v2CachedAgents(): AgentInfo[] {
  return cachedAgents;
}

export function v2AgentInfoForUi(uiAgentId: string): AgentInfo | undefined {
  const id = daemonAgentId(uiAgentId);
  return cachedAgents.find((a) => a.id === id);
}

export function v2CachedAutoRouting(): AutoRoutingConfig | null {
  return cachedAutoRouting;
}

export async function v2WorkspaceGetHarnessPermissions(
  cwdOrWsId: string,
  contextKind?: PermissionContextKind,
): Promise<WorkspaceHarnessPermission[]> {
  await ensureBootstrapped();
  const ws =
    cachedWorkspaces.find((w) => w.id === cwdOrWsId) ?? workspaceForPath(cwdOrWsId);
  if (!ws) return [];
  const res = await transport.call("workspace.get_harness_permissions", {
    workspace_id: ws.id,
    context_kind: contextKind,
  });
  if (!contextKind) {
    cachedWsHarnessPerms.set(ws.id, res.permissions);
  }
  return res.permissions;
}

export async function v2WorkspaceSetHarnessPermission(
  cwdOrWsId: string,
  contextKind: PermissionContextKind,
  uiAgentId: string,
  selection: NativePermissionSelection,
  smartRiskAssist: boolean,
): Promise<WorkspaceHarnessPermission> {
  await ensureBootstrapped();
  const ws =
    cachedWorkspaces.find((w) => w.id === cwdOrWsId) ??
    (await resolveWorkspaceByPathOrCreate(cwdOrWsId));
  const res = await transport.call("workspace.set_harness_permission", {
    workspace_id: ws.id,
    context_kind: contextKind,
    agent_id: daemonAgentId(uiAgentId),
    selection,
    smart_risk_assist: smartRiskAssist,
  });
  const prev = cachedWsHarnessPerms.get(ws.id) ?? [];
  const next = [
    ...prev.filter(
      (p) =>
        !(
          p.context_kind === res.permission.context_kind &&
          p.agent_id === res.permission.agent_id
        ),
    ),
    res.permission,
  ];
  cachedWsHarnessPerms.set(ws.id, next);
  return res.permission;
}

export function v2AgentSourceBadge(uiAgentId: string): { mode: "official" | "gateway"; name?: string } {
  const info = cachedAgents.find((a) => a.id === daemonAgentId(uiAgentId));
  const binding = info?.active_binding;
  if (binding && binding.mode === "legato_gateway") {
    const provider = cachedProviders.find((p) => p.id === binding.target_id);
    if (provider) return { mode: "gateway", name: provider.name };
    const group = cachedRoutingGroups.find((g) => g.id === binding.target_id);
    if (group) return { mode: "gateway", name: group.name };
    return { mode: "gateway", name: binding.target_id };
  }
  return { mode: "official" };
}

export function v2PatchesForThread(threadId: string): Patch[] {
  const runs = runsByThread.get(threadId) ?? [];
  const out: Patch[] = [];
  for (const r of runs) {
    const list = cachedPatchesByRun.get(r.id);
    if (list?.length) out.push(...list);
  }
  return out;
}

export async function v2GatewayStatus(): Promise<GatewayStatus> {
  await ensureBootstrapped();
  const status = await transport.call("gateway.status", {});
  cachedGatewayStatus = status;
  return status;
}

export async function v2ProviderPresets(): Promise<ProviderPresetInfo[]> {
  await ensureBootstrapped();
  const res = await transport.call("provider.presets", {});
  return res.presets;
}

export async function v2ProviderList(): Promise<ProviderListResult> {
  await ensureBootstrapped();
  const res = await transport.call("provider.list", {});
  if (Array.isArray(res?.providers)) cachedProviders = res.providers;
  return res;
}

export async function v2ProviderUpsert(params: ProviderUpsertParams): Promise<ProviderConfigView> {
  await ensureBootstrapped();
  const saved = await transport.call("provider.upsert", params);
  cachedProviders = [...cachedProviders.filter((p) => p.id !== saved.id), saved];
  emitPush("structural");
  return saved;
}

export async function v2ProviderDelete(id: string): Promise<boolean> {
  await ensureBootstrapped();
  const res = await transport.call("provider.delete", { id });
  if (res.deleted) cachedProviders = cachedProviders.filter((p) => p.id !== id);
  emitPush("structural");
  return res.deleted;
}

export async function v2ProviderTest(params: ProviderTestParams): Promise<ProviderTestResult> {
  await ensureBootstrapped();
  return transport.call("provider.test", params);
}

export async function v2ProviderResetHealth(id: string): Promise<GatewayStatus> {
  await ensureBootstrapped();
  const st = await transport.call("provider.reset_health", { id });
  cachedGatewayStatus = st;
  emitPush("structural");
  return st;
}

export async function v2RoutingList(): Promise<RoutingGroupInfo[]> {
  await ensureBootstrapped();
  const res = await transport.call("routing.list", {});
  if (Array.isArray(res?.groups)) cachedRoutingGroups = res.groups;
  return res.groups;
}

export async function v2RoutingUpsert(params: RoutingUpsertParams): Promise<RoutingGroupInfo> {
  await ensureBootstrapped();
  const grp = await transport.call("routing.upsert", params);
  cachedRoutingGroups = [...cachedRoutingGroups.filter((g) => g.id !== grp.id), grp];
  emitPush("structural");
  return grp;
}

export async function v2RoutingDelete(id: string): Promise<boolean> {
  await ensureBootstrapped();
  const res = await transport.call("routing.delete", { id });
  if (res.deleted) cachedRoutingGroups = cachedRoutingGroups.filter((g) => g.id !== id);
  emitPush("structural");
  return res.deleted;
}

export async function v2DetectLocalEngines(): Promise<LocalEngineInfo[]> {
  await ensureBootstrapped();
  const res = await transport.call("gateway.detect_local_engines", {});
  return res.engines;
}

export async function v2AutoRoutingGet(): Promise<AutoRoutingGetResult> {
  await ensureBootstrapped();
  const res = await transport.call("auto_routing.get", {});
  cachedAutoRouting = res.config;
  return res;
}

export async function v2AutoRoutingSet(
  config: AutoRoutingConfig,
): Promise<AutoRoutingGetResult> {
  await ensureBootstrapped();
  const res = await transport.call("auto_routing.set", { config });
  cachedAutoRouting = res.config;
  emitPush("structural");
  return res;
}

export async function v2AutoRoutingPreview(
  prompt: string,
  isolation_mode?: IsolationMode,
): Promise<AutoRouteDecision> {
  await ensureBootstrapped();
  return transport.call("auto_routing.preview", { prompt, isolation_mode });
}

export async function v2AutoRoutingResetCooldown(
  slot_key?: string,
): Promise<AutoRoutingGetResult> {
  await ensureBootstrapped();
  const res = await transport.call(
    "auto_routing.reset_cooldown",
    slot_key ? { slot_key } : {},
  );
  emitPush("structural");
  return res;
}

export async function v2RunHandoffContinue(
  runId: string,
  targetSlot: ExecutionSlot,
): Promise<{ session: number; turn: number }> {
  await ensureBootstrapped();
  failoverOfferByRun.delete(runId);
  const started = await transport.call("run.handoff_continue", {
    run_id: runId,
    target_slot: targetSlot,
  });
  emitPush("structural");
  return {
    session: sessionNum(started.run.thread_id),
    turn: turnNum(started.run.id),
  };
}

export async function v2AgentBindingList(): Promise<AgentBindingEntry[]> {
  await ensureBootstrapped();
  const res = await transport.call("agent.binding_list", {});
  return res.bindings;
}

export async function v2AgentBindingSet(
  uiAgentId: string,
  binding: AgentBinding,
): Promise<AgentInfo> {
  await ensureBootstrapped();
  const updated = await transport.call("agent.binding_set", {
    agent_id: daemonAgentId(uiAgentId),
    binding,
  });
  const next = cachedAgents.filter((a) => a.id !== updated.id);
  next.push(updated);
  recordAgents(next);
  emitPush("structural");
  return updated;
}

export async function v2AgentCliSync(uiAgentId: string): Promise<AgentCliSyncResult> {
  await ensureBootstrapped();
  return transport.call("agent.cli_sync", { agent_id: daemonAgentId(uiAgentId) });
}

export async function v2AgentCliRollback(uiAgentId: string): Promise<AgentCliSyncResult> {
  await ensureBootstrapped();
  return transport.call("agent.cli_rollback", { agent_id: daemonAgentId(uiAgentId) });
}

export async function v2AgentAuthStart(
  uiAgentId: string,
  methodId: string,
  apiKey?: string,
  baseUrl?: string,
): Promise<AgentAuthStartResult> {
  await ensureBootstrapped();
  const res = await transport.call("agent.auth_start", {
    agent_id: daemonAgentId(uiAgentId),
    method_id: methodId,
    api_key: apiKey,
    base_url: baseUrl,
  });
  authStateByAgent.set(daemonAgentId(uiAgentId), res.event);
  emitPush("structural");
  return res;
}

export async function v2AgentAuthCancel(uiAgentId: string): Promise<boolean> {
  await ensureBootstrapped();
  const res = await transport.call("agent.auth_cancel", {
    agent_id: daemonAgentId(uiAgentId),
  });
  emitPush("structural");
  return res.cancelled;
}

export async function v2SetupPtyStart(
  uiAgentId: string,
  command?: string,
  cols?: number,
  rows?: number,
  cwd?: string,
): Promise<SetupPtyStartResult> {
  await ensureBootstrapped();
  return transport.call("setup_pty.start", {
    agent_id: uiAgentId === "shell" ? "shell" : daemonAgentId(uiAgentId),
    command,
    cwd,
    cols,
    rows,
  });
}

export async function v2SetupPtyWrite(sessionId: string, data: string): Promise<boolean> {
  const res = await transport.call("setup_pty.write", { session_id: sessionId, data });
  return res.ok;
}

export async function v2SetupPtyResize(
  sessionId: string,
  cols: number,
  rows: number,
): Promise<boolean> {
  const res = await transport.call("setup_pty.resize", { session_id: sessionId, cols, rows });
  return res.ok;
}

export async function v2SetupPtyClose(sessionId: string): Promise<boolean> {
  const res = await transport.call("setup_pty.close", { session_id: sessionId });
  return res.ok;
}

// ---------------------------------------------------------------------------
// Unified Capability Hub (MCP + Skills + Native Detection & Batch Import)
// ---------------------------------------------------------------------------

export function v2CachedMcpServers(): McpServerView[] {
  return cachedMcpServers;
}

export function v2CachedMcpOAuth(serverId: string): McpOAuthSessionView | null {
  return cachedMcpOAuthByServer.get(serverId) ?? null;
}

export function v2CachedSkills(): SkillView[] {
  return cachedSkills;
}

export async function v2McpList(params: McpListParams = {}): Promise<McpListResult> {
  await ensureBootstrapped();
  const res = await transport.call("mcp.list", params);
  cachedMcpServers = res.servers;
  return res;
}

export async function v2McpUpsert(params: McpUpsertParams): Promise<McpServerView> {
  await ensureBootstrapped();
  const view = await transport.call("mcp.upsert", params);
  const idx = cachedMcpServers.findIndex((s) => s.id === view.id);
  cachedMcpServers =
    idx === -1
      ? [...cachedMcpServers, view]
      : cachedMcpServers.map((s, i) => (i === idx ? view : s));
  emitPush("structural");
  return view;
}

export async function v2McpConfirmStdio(params: McpConfirmStdioParams): Promise<McpServerView> {
  await ensureBootstrapped();
  const view = await transport.call("mcp.confirm_stdio", params);
  emitPush("structural");
  return view;
}

export async function v2McpParseJson(params: McpParseJsonParams): Promise<McpParseJsonResult> {
  await ensureBootstrapped();
  return transport.call("mcp.parse_json", params);
}

export async function v2McpImportJson(params: McpImportJsonParams): Promise<McpImportJsonResult> {
  await ensureBootstrapped();
  const res = await transport.call("mcp.import_json", params);
  emitPush("structural");
  return res;
}

export async function v2McpDelete(params: McpDeleteParams): Promise<McpDeleteResult> {
  await ensureBootstrapped();
  const res = await transport.call("mcp.delete", params);
  if (res.deleted) {
    cachedMcpServers = cachedMcpServers.filter((s) => s.id !== params.server_id);
    cachedMcpOAuthByServer.delete(params.server_id);
    emitPush("structural");
  }
  return res;
}

export async function v2McpTest(params: McpTestParams): Promise<McpTestResult> {
  await ensureBootstrapped();
  const res = await transport.call("mcp.test", params);
  emitPush("structural");
  return res;
}

export async function v2McpTools(params: McpToolsParams = {}): Promise<McpToolsResult> {
  await ensureBootstrapped();
  return transport.call("mcp.tools", params);
}

export async function v2McpSetToolPolicy(params: McpSetToolPolicyParams): Promise<McpServerView> {
  await ensureBootstrapped();
  const view = await transport.call("mcp.set_tool_policy", params);
  emitPush("structural");
  return view;
}

export async function v2McpSetScope(params: McpSetScopeParams): Promise<McpServerView> {
  await ensureBootstrapped();
  const view = await transport.call("mcp.set_scope", params);
  emitPush("structural");
  return view;
}

export async function v2McpSetStrictMode(params: McpSetStrictModeParams): Promise<McpStrictModeResult> {
  await ensureBootstrapped();
  const res = await transport.call("mcp.set_strict_mode", params);
  emitPush("structural");
  return res;
}

export async function v2McpOAuthStart(params: McpOAuthStartParams): Promise<McpOAuthSessionView> {
  await ensureBootstrapped();
  const sess = await transport.call("mcp.oauth_start", params);
  cachedMcpOAuthByServer.set(sess.server_id, sess);
  emitPush("structural");
  return sess;
}

export async function v2McpOAuthRevoke(params: McpOAuthRevokeParams): Promise<McpServerView> {
  await ensureBootstrapped();
  const view = await transport.call("mcp.oauth_revoke", params);
  cachedMcpOAuthByServer.delete(params.server_id);
  emitPush("structural");
  return view;
}

export async function v2McpAuditList(params: McpAuditListParams = {}): Promise<McpAuditListResult> {
  await ensureBootstrapped();
  return transport.call("mcp.audit_list", params);
}

export async function v2McpScanNative(params: McpScanNativeParams = {}): Promise<McpScanNativeResult> {
  await ensureBootstrapped();
  return transport.call("mcp.scan_native", params);
}

export async function v2SkillList(params: SkillListParams = {}): Promise<SkillListResult> {
  await ensureBootstrapped();
  const res = await transport.call("skill.list", params);
  cachedSkills = res.skills;
  return res;
}

export async function v2SkillPreview(params: SkillPreviewParams): Promise<SkillPreviewResult> {
  await ensureBootstrapped();
  return transport.call("skill.preview", params);
}

export async function v2SkillInstall(params: SkillInstallParams): Promise<SkillInstallResult> {
  await ensureBootstrapped();
  const res = await transport.call("skill.install", params);
  emitPush("structural");
  return res;
}

export async function v2SkillRead(params: SkillReadParams): Promise<SkillReadResult> {
  await ensureBootstrapped();
  return transport.call("skill.read", params);
}

export async function v2SkillSave(params: SkillSaveParams): Promise<SkillSaveResult> {
  await ensureBootstrapped();
  const res = await transport.call("skill.save", params);
  emitPush("structural");
  return res;
}

export async function v2SkillHistory(params: SkillHistoryParams): Promise<SkillHistoryResult> {
  await ensureBootstrapped();
  return transport.call("skill.history", params);
}

export async function v2SkillRollback(params: SkillRollbackParams): Promise<SkillSaveResult> {
  await ensureBootstrapped();
  const res = await transport.call("skill.rollback", params);
  emitPush("structural");
  return res;
}

export async function v2SkillUpdate(params: SkillUpdateParams): Promise<SkillUpdateResult> {
  await ensureBootstrapped();
  const res = await transport.call("skill.update", params);
  emitPush("structural");
  return res;
}

export async function v2SkillSetScope(params: SkillSetScopeParams): Promise<SkillView> {
  await ensureBootstrapped();
  const view = await transport.call("skill.set_scope", params);
  emitPush("structural");
  return view;
}

export async function v2SkillDelete(params: SkillDeleteParams): Promise<SkillDeleteResult> {
  await ensureBootstrapped();
  const res = await transport.call("skill.delete", params);
  if (res.deleted) {
    cachedSkills = cachedSkills.filter((s) => s.id !== params.skill_id);
    emitPush("structural");
  }
  return res;
}

export async function v2CapabilityScan(params: CapabilityScanParams = {}): Promise<CapabilityScanResult> {
  await ensureBootstrapped();
  return transport.call("capability.scan", params);
}

export async function v2CapabilityImport(params: CapabilityImportParams): Promise<CapabilityImportResult> {
  await ensureBootstrapped();
  const res = await transport.call("capability.import", params);
  emitPush("structural");
  return res;
}

export async function v2CapabilityScopeSet(
  params: CapabilityScopeSetParams,
): Promise<CapabilityScopeSetResult> {
  await ensureBootstrapped();
  const res = await transport.call("capability.scope_set", params);
  emitPush("structural");
  return res;
}

export function onSetupPtyOutput(
  sessionId: string,
  listener: (ev: SetupPtyOutputEvent) => void,
): () => void {
  ensureSubscribed();
  let set = ptyListenersBySession.get(sessionId);
  if (!set) {
    set = new Set();
    ptyListenersBySession.set(sessionId, set);
  }
  set.add(listener);
  return () => {
    set?.delete(listener);
    if (set && set.size === 0) {
      ptyListenersBySession.delete(sessionId);
    }
  };
}

const ISOLATION_KEY = "legato.v2.default_isolation";
let cachedIsolation: IsolationMode = "direct_snapshot";

export function v2DefaultIsolation(): IsolationMode {
  return cachedIsolation;
}

export function v2SetDefaultIsolation(mode: IsolationMode): void {
  cachedIsolation = mode;
  void Storage.setItem(ISOLATION_KEY, mode).catch(() => {});
  emitPush("structural");
}

export async function v2ProbeAgents(): Promise<AgentInfo[]> {
  await ensureBootstrapped();
  const agents = await probeAgentsDedup();
  emitPush("structural");
  return agents;
}

export function v2TerminalBlocks(): { block: TerminalBlock; output: string }[] {
  return [...terminalBlocks.values()].map((block) => ({
    block,
    output: terminalBuffers.get(block.id) ?? block.output ?? "",
  }));
}

export async function v2RunTerminal(command: string, cwd?: string | null): Promise<TerminalBlock> {
  await ensureBootstrapped();
  const ws = await resolveWorkspaceByPathOrCreate(cwd ?? null);
  const block = await transport.call("terminal.run", {
    workspace_id: ws.id,
    command,
  });
  terminalBlocks.set(block.id, block);
  emitPush("structural");
  return block;
}

export async function v2TroubleshootBlock(
  blockId: string,
  sessionId: number,
  harness: string,
  cwd?: string | null,
): Promise<{ session: number; turn: number }> {
  await ensureBootstrapped();
  const ws = await resolveWorkspaceByPathOrCreate(cwd ?? null);
  let threadUuid = sessionId ? threadNumToUuid.get(sessionId) : undefined;
  if (!threadUuid) {
    const created = await transport.call("thread.create", {
      workspace_id: ws.id,
      title: "终端错误排查",
      mode: "engineering",
    });
    threadUuid = created.id;
  }
  const started = await transport.call("terminal.troubleshoot", {
    block_id: blockId,
    thread_id: threadUuid,
    agent: { agent_id: daemonAgentId(harness || "claude") },
  });
  emitPush("structural");
  return {
    session: sessionNum(threadUuid),
    turn: turnNum(started.run.id),
  };
}

let bootstrapInFlight: Promise<void> | null = null;

async function ensureBootstrapped(): Promise<void> {
  if (helloDone && cachedWorkspaces.length > 0) return;
  if (bootstrapInFlight) return bootstrapInFlight;
  bootstrapInFlight = (async () => {
    try {
      ensureSubscribed();
      if (!helloDone) {
        const hello = await transport.call("daemon.hello", {
          client_name: "legato-studio-ui",
          client_version: "2.0.0-alpha.1",
          protocol_version: PROTOCOL_VERSION,
        });
        cachedStatus = hello.status;
        helloDone = true;
        try {
          const saved = await Storage.getItem(ISOLATION_KEY);
          if (saved === "direct_snapshot" || saved === "worktree_cow" || saved === "read_only") {
            cachedIsolation = saved;
          }
        } catch {
          // ignore
        }
        try {
          const rawArchived = await Storage.getItem(ARCHIVED_THREADS_KEY);
          if (rawArchived) {
            const parsed = JSON.parse(rawArchived) as unknown;
            if (Array.isArray(parsed)) {
              for (const id of parsed) {
                if (typeof id === "string" && id) archivedThreadIds.add(id);
              }
            }
          }
        } catch {
          // ignore storage errors
        }
      }
      if (cachedWorkspaces.length === 0) {
        const wsRes = await transport.call("workspace.list", {});
        cachedWorkspaces = wsRes.workspaces;
        if (cachedWorkspaces.length === 0) {
          try {
            const created = await transport.call("workspace.create", {
              name: "Legato Studio",
              root_path: ".",
              mode: "calm",
              default_isolation: "direct_snapshot",
            });
            cachedWorkspaces = [created];
          } catch {
            const retry = await transport.call("workspace.list", {});
            cachedWorkspaces = retry.workspaces;
          }
        }
        if (!activeWorkspaceId && cachedWorkspaces.length > 0) {
          activeWorkspaceId = cachedWorkspaces[0].id;
        }
      }
      try {
        const memRes = await transport.call("memory.list", {});
        if (Array.isArray(memRes?.items)) {
          cachedMemoryItems = memRes.items;
        }
      } catch {
        // Ignore if running against a test mock without memory.list
      }
      try {
        const provRes = await transport.call("provider.list", {});
        if (Array.isArray(provRes?.providers)) cachedProviders = provRes.providers;
      } catch {
        // Ignore if running against a test mock without provider.list
      }
    } finally {
      bootstrapInFlight = null;
    }
  })();
  return bootstrapInFlight;
}

function uiHarnessId(daemonId: string): string {
  return daemonId === "agy" ? "antigravity" : daemonId;
}

function daemonAgentId(uiId: string): string {
  return uiId === "antigravity" ? "agy" : uiId;
}

function mapRunState(status: Run["status"]): string {
  switch (status) {
    case "queued":
      return "queued";
    case "running":
      return "running";
    case "waiting_approval":
      return "waiting";
    case "interrupted":
      return "interrupted";
    case "succeeded":
      return "done";
    case "failed":
      return "failed";
    case "cancelled":
      return "cancelled";
  }
}

function mapNodeState(status: RunNode["status"]): string {
  switch (status) {
    case "pending":
      return "queued";
    case "running":
      return "running";
    case "waiting_approval":
      return "waiting";
    case "interrupted":
      return "interrupted";
    case "succeeded":
      return "done";
    case "failed":
      return "failed";
    default:
      return "cancelled";
  }
}

function toUiModels(agent: AgentInfo) {
  if (agent.model_catalog && agent.model_catalog.length > 0) {
    return agent.model_catalog.map((m) => ({
      id: m.id,
      title: m.display_name || m.id,
      levels: m.reasoning_efforts ?? [],
      isDefault: !!m.is_default,
      defaultEffort: m.default_effort ?? undefined,
      releaseDate: m.release_date ?? undefined,
    }));
  }
  return agent.models.map((m) => ({
    id: m,
    title: m,
    levels: agent.reasoning_efforts,
    isDefault: m === agent.default_model,
    defaultEffort: agent.reasoning_efforts.includes("medium")
      ? "medium"
      : agent.reasoning_efforts[0] ?? "",
  }));
}

function buildAgentCheckSteps(
  agent: AgentInfo,
  uiId: string,
  state: "ready" | "login" | "missing",
  models: ReturnType<typeof toUiModels>,
) {
  const keys =
    uiId === "codex"
      ? ["path", "service", "initialize", "account", "models"]
      : uiId === "claude"
        ? ["path", "environment", "bridge", "account", "models"]
        : uiId === "pi"
          ? ["path", "service", "state", "available", "models"]
          : ["path", "service", "acp", "session", "models"];

  if (state === "missing") {
    return [
      {
        key: "path",
        ok: false,
        ms: 4,
        command: `which ${agent.binary_name}`,
        result: agent.diagnostics ?? `未找到 ${agent.binary_name}`,
      },
    ];
  }

  const failKey =
    state === "login"
      ? uiId === "codex" || uiId === "claude"
        ? "account"
        : uiId === "pi"
          ? "available"
          : "session"
      : "";

  const out = [];
  for (const key of keys) {
    if (key === failKey) {
      out.push({
        key,
        ok: false,
        ms: 120,
        command: `${agent.binary_name} probe`,
        result: agent.diagnostics ?? "需要登录本机工具",
      });
      break;
    }
    const value =
      key === "initialize" || key === "bridge" || key === "acp"
        ? agent.version ?? ""
        : key === "account"
          ? agent.auth_source ?? ""
          : key === "models"
            ? `${models.length} 个模型`
            : agent.binary_name;
    out.push({
      key,
      ok: true,
      ms: key === "models" ? 420 : 25,
      value,
      command:
        key === "path"
          ? `which ${agent.binary_name}`
          : key === "models"
            ? `${agent.binary_name} live catalog`
            : `${agent.binary_name} ${key}`,
      result:
        key === "models"
          ? models.length > 0
            ? `已从本机读取 ${models.length} 个实时模型`
            : "使用默认模型"
          : "检查通过",
    });
  }
  return out;
}

function toUiAgent(agent: AgentInfo) {
  const id = uiHarnessId(agent.id);
  const usable = agent.availability === "ready" || agent.availability === "mock";
  const state = usable
    ? "ready"
    : agent.availability === "needs_auth"
      ? "login"
      : "missing";
  const models = toUiModels(agent);
  const steps = buildAgentCheckSteps(agent, id, state, models);
  return {
    id,
    title: agent.display_name,
    path: agent.binary_name,
    args: [],
    protocol: id === "pi" ? "rpc" : id === "codex" || id === "claude" ? "native" : "acp",
    usable,
    state,
    authMethods: agent.auth_methods ?? [],
    activeBinding: agent.active_binding ?? null,
    agentCapabilities: agent.capabilities,
    permissionSchema: agent.permission_schema,
    cap: {
      state,
      version: agent.version ?? undefined,
      accountType: agent.auth_source ?? undefined,
      models: models.length > 0 ? models : undefined,
      steps,
      checked: agentCatalogStamp.get(agent.id) ?? 1,
      issue: state === "missing" ? "missing" : undefined,
      reason: agent.diagnostics ?? agent.login_hint ?? agent.install_hint ?? undefined,
    },
  };
}

function normalizeWorkspacePath(path: string): string {
  const trimmed = path.trim();
  if (!trimmed || trimmed === "." || trimmed === "/") return trimmed;
  return trimmed.replace(/\/+$/, "");
}

function workspaceForPath(path?: string | null): Workspace | undefined {
  if (path) {
    const clean = normalizeWorkspacePath(path);
    const exact = cachedWorkspaces.find((w) => normalizeWorkspacePath(w.root_path) === clean);
    if (exact) return exact;
  }
  return (
    cachedWorkspaces.find((w) => w.id === activeWorkspaceId) ??
    cachedWorkspaces[0]
  );
}

async function resolveWorkspaceByPathOrCreate(path?: string | null): Promise<Workspace> {
  await ensureBootstrapped();
  if (path && path.trim() && path.trim() !== ".") {
    const clean = normalizeWorkspacePath(path);
    const existing = cachedWorkspaces.find((w) => normalizeWorkspacePath(w.root_path) === clean);
    if (existing) return existing;
    const segments = clean.split("/").filter(Boolean);
    const name = segments[segments.length - 1] || "Project";
    const created = await transport.call("workspace.create", {
      name,
      root_path: clean,
      mode: "engineering",
      default_isolation: "worktree_cow",
    });
    cachedWorkspaces = [...cachedWorkspaces, created];
    return created;
  }
  return workspaceForPath()!;
}

function mapAttentionToLegacyQuestion(item: AttentionItem) {
  const sid = sessionNum(item.thread_id);
  const tid = item.run_id ? turnNum(item.run_id) : 0;
  const qid = questionNum(item.id);
  return {
    id: qid,
    attentionId: item.id,
    session: sid,
    turn: tid,
    state: item.status === "pending" || item.status === "needs_redo" ? "waiting" : "done",
    harness: uiHarnessId(item.agent_id ?? "claude"),
    title: item.title,
    prompt: item.question,
    fields: [
      {
        id: "decision",
        interaction: "confirmation" as const,
        blocking: item.blocking,
        question: item.question,
        message: item.consequence || item.evidence_json,
        project: item.workspace_name,
        options: item.options.map((o) => ({
          label: o.label,
          description: o.description ?? "",
        })),
        multi: false,
        free: true,
      },
    ],
  };
}

function mapMemoryItemToLegacyEntry(item: MemoryItem) {
  return {
    id: ruleNum(item.id),
    memoryId: item.id,
    rev: item.rev,
    scope: item.scope,
    kind: item.kind,
    storage: item.storage,
    state: item.state,
    body: item.content_md,
    source: item.source,
    lastUsedAt: item.last_used_at,
    useCount: item.use_count,
    updated: Math.floor(item.updated_at / 1000),
  };
}

function templateToFlow(tpl: WorkflowTemplate, session: number): Flow {
  const fid = flowNum(tpl);
  const lines = tpl.yaml_source.split("\n");
  const nodes: FlowNode[] = [];
  let cur: Partial<FlowNode> | null = null;
  const flush = () => {
    if (cur?.id) {
      nodes.push({
        id: cur.id,
        title: cur.title || cur.id,
        kind: (cur.kind as StepKind) || "write",
        prompt: cur.prompt || "",
        deps: cur.deps || [],
        harness: cur.harness || "claude",
        command: cur.command,
        x: 40 + nodes.length * 240,
        y: 80,
      });
    }
    cur = null;
  };
  for (const raw of lines) {
    const line = raw.trim();
    if (line.startsWith("- id:")) {
      flush();
      cur = { id: line.slice(5).trim(), deps: [] };
    } else if (cur && line.startsWith("kind:")) {
      const k = line.slice(5).trim();
      cur.kind = k === "command" ? "check" : k === "gate" ? "human" : "write";
    } else if (cur && line.startsWith("label:")) {
      cur.title = line.slice(6).trim().replace(/^["']|["']$/g, "");
    } else if (cur && line.startsWith("agent:")) {
      cur.harness = uiHarnessId(line.slice(6).trim());
    } else if (cur && line.startsWith("prompt:")) {
      cur.prompt = line.slice(7).trim().replace(/^["']|["']$/g, "");
    } else if (cur && line.startsWith("command:")) {
      cur.command = line.slice(8).trim().replace(/^["']|["']$/g, "");
    } else if (cur && line.startsWith("deps:")) {
      const inner = line.slice(5).trim().replace(/^\[|\]$/g, "");
      cur.deps = inner
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
    }
  }
  flush();

  return {
    session,
    after: 0,
    id: fid,
    rev: 1,
    title: tpl.name,
    requests: [],
    versions: [{ title: tpl.name, nodes }],
    runs: [],
    events: [],
  };
}

function graphToWorkflowYaml(graph: Graph): string {
  const safeName = (graph.title || "workflow").replace(/"/g, "'");
  const lines = [`name: "${safeName}"`, "nodes:"];
  for (const n of graph.nodes || []) {
    const kind =
      n.kind === "check" ? "command" : n.kind === "human" || n.kind === "gate" ? "gate" : "agent";
    lines.push(`  - id: ${n.id || "step"}`);
    lines.push(`    kind: ${kind}`);
    lines.push(`    label: "${(n.title || n.id || "Step").replace(/"/g, "'")}"`);
    if (kind === "agent") {
      lines.push(`    agent: ${daemonAgentId(n.harness || "codex")}`);
      if (n.prompt) lines.push(`    prompt: "${n.prompt.replace(/\n/g, " ").replace(/"/g, "'")}"`);
    } else if (kind === "command" && n.command) {
      lines.push(`    command: "${n.command.replace(/"/g, "'")}"`);
    }
    if (n.deps && n.deps.length > 0) {
      lines.push(`    deps: [${n.deps.join(", ")}]`);
    }
  }
  return lines.join("\n");
}

function savedWorkflowToFlow(rec: WorkflowRecord, session: number): Flow {
  let fid = flowIdToNum.get(rec.id);
  if (fid === undefined) {
    fid = nextFlowNum++;
    flowIdToNum.set(rec.id, fid);
  }
  flowNumToSavedWorkflow.set(fid, rec);
  const parsed = templateToFlow(
    {
      id: rec.id,
      name: rec.name,
      description: rec.description,
      source: "saved",
      rel_path: null,
      yaml_source: rec.yaml_source,
    },
    session,
  );
  return { ...parsed, id: fid };
}

async function buildSnapshot(args: Record<string, unknown>) {
  await ensureBootstrapped();

  const [status, wsRes, agentRes, attnRes, tplRes, savedWfRes] = await Promise.all([
    transport.call("daemon.status", {}),
    transport.call("workspace.list", {}),
    transport.call("agent.list", {}),
    transport.call("attention.list", { include_resolved: true }),
    transport.call("workflow.templates", { workspace_id: activeWorkspaceId ?? undefined }),
    transport.call("workflow.list", {}).catch(() => ({ workflows: [] as WorkflowRecord[] })),
  ]);

  cachedStatus = status;
  if (status.latest_event_seq > lastDurableSeq) {
    lastDurableSeq = status.latest_event_seq;
  }
  attentionItemsById.clear();
  for (const item of attnRes.items) {
    attentionItemsById.set(item.id, item);
  }
  if (attnRes.latest_seq > lastDurableSeq) {
    lastDurableSeq = attnRes.latest_seq;
  }
  syncAppDockBadge(attnRes.actionable_count);
  if (wsRes.workspaces.length > 0) cachedWorkspaces = wsRes.workspaces;
  recordAgents(agentRes.agents);
  cachedTemplates = tplRes.templates;
  cachedSavedWorkflows = Array.isArray(savedWfRes?.workflows) ? savedWfRes.workflows : [];

  const activeWs =
    cachedWorkspaces.find((w) => w.id === activeWorkspaceId) ??
    cachedWorkspaces[0];
  activeWorkspaceId = activeWs.id;

  const threadLists = await Promise.all(
    cachedWorkspaces.map((w) =>
      transport.call("thread.list", {
        workspace_id: w.id,
        include_archived: true,
      }),
    ),
  );

  const wsById = new Map(cachedWorkspaces.map((w) => [w.id, w]));
  const allThreads: Thread[] = threadLists.flatMap((res) => res.threads);

  const sessions = allThreads.map((th) => {
    const ws = wsById.get(th.workspace_id);
    const cwd = ws && ws.root_path !== "." ? normalizeWorkspacePath(ws.root_path) : null;
    const isArchived = th.archived || archivedThreadIds.has(th.id);
    return {
      session: sessionNum(th.id),
      title: th.title,
      cwd,
      archived: isArchived ? 1 : 0,
      access: "ask" as const,
      last_state: th.active_run_id ? ("running" as const) : ("done" as const),
    };
  });

  const requestedSession = Number(args.session || 0);
  let current = null;
  const activeJobs: unknown[] = [];
  const decisions: unknown[] = [];

  if (requestedSession > 0) {
    const threadUuid = threadNumToUuid.get(requestedSession);
    if (threadUuid) {
      const priorLedger = ledgerByThread.get(threadUuid);
      const snap = await transport.call("thread.get", { thread_id: threadUuid });
      const ws = wsById.get(snap.thread.workspace_id);
      const cwd = ws && ws.root_path !== "." ? normalizeWorkspacePath(ws.root_path) : null;

      // Hydrate M1/M2 live four-shape caches directly from ThreadSnapshot.
      const runs = snap.runs.map(rememberRun);
      runsByThread.set(threadUuid, runs);
      cacheLedgerRead(threadUuid, priorLedger, snap.ledger);
      if (Array.isArray(snap.discussions)) {
        discussionsByThread.set(threadUuid, snap.discussions);
        for (const r of snap.discussions) discussionsById.set(r.id, r);
      }
      if (Array.isArray(snap.worktree_leases)) {
        leasesByThread.set(threadUuid, snap.worktree_leases);
        const byRun = new Map<string, WorktreeLeaseRecord[]>();
        for (const l of snap.worktree_leases) {
          const arr = byRun.get(l.run_id) ?? [];
          arr.push(l);
          byRun.set(l.run_id, arr);
        }
        for (const [rid, arr] of byRun) leasesByRun.set(rid, arr);
      }
      if (Array.isArray(snap.node_artifacts)) {
        const byRun = new Map<string, NodeArtifact[]>();
        for (const a of snap.node_artifacts) {
          const arr = byRun.get(a.run_id) ?? [];
          arr.push(a);
          byRun.set(a.run_id, arr);
        }
        for (const [rid, arr] of byRun) artifactsByRun.set(rid, arr);
      }
      if (Array.isArray(snap.queued_messages)) {
        queuedMessagesByThread.set(threadUuid, snap.queued_messages);
      }

      const patchesByRun = new Map<string, Patch[]>();
      for (const p of snap.patches) {
        patchNum(p.id);
        const list = patchesByRun.get(p.run_id) ?? [];
        list.push(p);
        patchesByRun.set(p.run_id, list);
      }
      cachedPatchesByRun = patchesByRun;

      const nodesByRun = new Map<string, RunNode[]>();
      for (const n of snap.nodes) {
        const list = nodesByRun.get(n.run_id) ?? [];
        list.push(rememberNode(n));
        nodesByRun.set(n.run_id, list);
      }
      for (const [rid, list] of nodesByRun) {
        nodesByRunCache.set(rid, list);
      }

      const activity: {
        id: number;
        turn: number;
        kind: "diff";
        data: { label: string; root: string; path: string; key: string; ok: boolean; body: string };
      }[] = [];

      const rbCutoff = rolledBackCutoffByThread.get(snap.thread.id);
      const survivingRunIdsFromMsgs = new Set(
        snap.messages.map((m) => m.run_id).filter((id): id is string => Boolean(id)),
      );
      const maxSurvivingMsgTs = snap.messages.reduce(
        (max, m) => Math.max(max, m.created_at),
        0,
      );
      const orderedRuns = [...runs]
        .sort((a, b) => a.created_at - b.created_at)
        .filter((run) => {
          const active =
            run.status === "queued" ||
            run.status === "running" ||
            run.status === "waiting_approval";
          if (active || run.status === "interrupted") return true;
          if (
            rbCutoff &&
            (run.id === rbCutoff.targetRunId ||
              (rbCutoff.cutoffCreatedAt > 0 && run.created_at >= rbCutoff.cutoffCreatedAt))
          ) {
            return false;
          }
          // After a `CodeAndChat` rollback persists across reloads, rolled-back runs have their
          // messages truncated while earlier surviving runs still have messages in `snap.messages`.
          if (
            snap.messages.length > 0 &&
            (run.shape === "single" || run.shape === "dag") &&
            !survivingRunIdsFromMsgs.has(run.id) &&
            run.created_at > maxSurvivingMsgTs
          ) {
            return false;
          }
          return true;
        });

      // Synthesize historical read-only turns for forked threads (`ForkThread` clones messages
      // with `run_id = null` and zero/subsequent runs) so forked conversations render in full!
      const earliestRunTs = orderedRuns.length > 0 ? orderedRuns[0]!.created_at : Number.MAX_SAFE_INTEGER;
      const orphanMsgs = snap.messages
        .filter(
          (m) =>
            !m.run_id &&
            m.tag !== "followup_question" &&
            m.tag !== "followup_answer" &&
            m.tag !== "compare_pending" &&
            (orderedRuns.length === 0 || m.created_at < earliestRunTs),
        )
        .sort((a, b) => a.created_at - b.created_at);

      type ForkedTurnBucket = {
        turn: number;
        harness: string;
        prompt: string;
        reply: string;
      };
      const forkedBuckets: ForkedTurnBucket[] = [];
      let forkedIdx = 0;
      for (const m of orphanMsgs) {
        if (m.role === "user") {
          forkedIdx += 1;
          forkedBuckets.push({
            turn: turnNum(`fork:${snap.thread.id}:${forkedIdx}:${m.id}`),
            harness: uiHarnessId(m.agent_id ?? "claude"),
            prompt: m.content_md,
            reply: "",
          });
        } else if (m.role === "assistant") {
          if (forkedBuckets.length === 0) {
            forkedIdx += 1;
            forkedBuckets.push({
              turn: turnNum(`fork:${snap.thread.id}:${forkedIdx}:${m.id}`),
              harness: uiHarnessId(m.agent_id ?? "claude"),
              prompt: "",
              reply: m.content_md,
            });
          } else {
            const cur = forkedBuckets[forkedBuckets.length - 1]!;
            if (m.agent_id) cur.harness = uiHarnessId(m.agent_id);
            cur.reply = cur.reply ? `${cur.reply}\n\n${m.content_md}` : m.content_md;
          }
        }
      }

      const forkedTurns = forkedBuckets.map((b) => ({
        turn: b.turn,
        state: "done" as const,
        harness: b.harness,
        prompt: b.prompt,
        error: null,
        partial: undefined,
        streamCursor: undefined,
        cancel_requested: 0,
        plan_mode: 0,
        written: undefined,
        options: {
          access: "ask" as const,
          model: undefined,
        },
        handoff: null,
        failoverOffer: null,
        round: undefined,
      }));

      const runTurns = orderedRuns.map((run) => {
        const tnum = turnNum(run.id);
        const rNodes = nodesByRun.get(run.id) ?? [];
        const rPatches = patchesByRun.get(run.id) ?? [];
        const firstNode = rNodes[0];
        const harness = uiHarnessId(firstNode?.agent_id ?? "claude");
        const state = mapRunState(run.status);

        if (state === "running" || state === "queued" || state === "waiting") {
          activeJobs.push({
            turn: tnum,
            session: requestedSession,
            state,
            harness,
          });
        }

        for (const p of rPatches) {
          for (const f of p.files_changed) {
            activity.push({
              id: patchNum(p.id),
              turn: tnum,
              kind: "diff",
              data: {
                label: p.title,
                root: cwd ?? ".",
                path: f.path,
                key: p.id,
                ok: p.verification_status !== "failed",
                body: p.summary,
              },
            });
          }
        }

        const partial =
          streamByRun.get(run.id) ??
          (firstNode ? streamByNode.get(firstNode.id) ?? firstNode.output_md : "");

        const receipt = handoffByRun.get(run.id);
        const failoverOffer = failoverOfferByRun.get(run.id) ?? null;
        const handoff = receipt
          ? {
              mode:
                receipt.mode === "hot_resume"
                  ? ("resume" as const)
                  : receipt.mode === "cross_agent_packet"
                    ? ("verbatim" as const)
                    : ("new" as const),
              items: receipt.rules_count + receipt.diff_files_count,
              transferred: [] as number[],
              summary: receipt.summary_preview || undefined,
              fromAgent: receipt.from_agent_id ? uiHarnessId(receipt.from_agent_id) : undefined,
              toAgent: uiHarnessId(receipt.to_agent_id),
              rulesCount: receipt.rules_count,
              memoryIds: receipt.memory_ids ?? [],
              runUuid: run.id,
              diffFilesCount: receipt.diff_files_count,
            }
          : null;

        const isMulti = run.shape === "compare" || run.shape === "discuss";
        const round = isMulti
          ? {
              anchor: tnum,
              session: requestedSession,
              title: run.prompt,
              cwd: cwd ?? ".",
              mode: run.shape === "discuss" ? ("talk" as const) : ("compare" as const),
              state:
                run.status === "queued" ? ("queued" as const) :
                run.status === "succeeded"
                  ? ("choice" as const)
                  : run.status === "failed"
                    ? ("failed" as const)
                    : run.status === "interrupted"
                      ? ("interrupted" as const)
                      : ("running" as const),
              prompt: run.prompt,
              meta: {
                team: rNodes.map((n) => ({
                  harness: uiHarnessId(n.agent_id ?? "claude"),
                  model: n.model ?? "",
                  effort: "",
                  access: "ask" as const,
                })),
                limit: 4,
                steps: rNodes.length,
                immediate: true,
              },
              members: rNodes.map((n, idx) => {
                const nodePatches = rPatches.filter((p) => p.node_id === n.id);
                return {
                  session: requestedSession * 100 + idx + 1,
                  slot: idx,
                  prefs: {
                    harness: uiHarnessId(n.agent_id ?? "claude"),
                    model: n.model ?? "",
                    effort: "",
                    access: "ask" as const,
                  },
                  kind: "original" as const,
                  state: mapNodeState(n.status),
                  turn: tnum,
                  reply: streamByNode.get(n.id) ?? n.output_md,
                  activity: n.status === "running" ? "正在执行…" : null,
                  error: n.error_code,
                  patches: nodePatches.flatMap((p) =>
                    p.files_changed.map((f) => ({
                      path: f.path,
                      patch: p.summary,
                    })),
                  ),
                  checks: [],
                };
              }),
              lines: rNodes.map((n, idx) => ({
                slot: idx,
                body: streamByNode.get(n.id) ?? n.output_md,
                turn: tnum,
                harness: uiHarnessId(n.agent_id ?? "claude"),
              })),
            }
          : undefined;

        if (round && round.state === "choice") {
          decisions.push(round);
        }

        return {
          turn: tnum,
          state,
          waitingReason: run.status === "queued" ? run.waiting_reason : undefined,
          interruptedEpoch: run.status === "interrupted" && run.shape !== "discuss" && rNodes.length > 0 &&
            !(run.shape === "single" && rNodes.some(node => node.node_key === "fusion_chef"))
            ? run.run_epoch : undefined,
          harness,
          prompt: run.prompt,
          error: run.error_detail,
          partial: state === "running" ? partial : undefined,
          streamCursor: state === "running" ? partial.length + 1 : undefined,
          cancel_requested: run.status === "cancelled" ? 1 : 0,
          plan_mode: 0,
          written: rPatches.filter((p) => p.apply_status === "applied").length || undefined,
          options: {
            access: "ask" as const,
            model: firstNode?.model ?? undefined,
          },
          handoff,
          failoverOffer,
          round,
        };
      });

      const turns = [...forkedTurns, ...runTurns];
      const messages: {
        turn: number;
        seq: number;
        role: "user" | "assistant";
        body: string;
        tag?: string | null;
      }[] = [];
      let seq = 1;
      for (const b of forkedBuckets) {
        if (b.prompt) {
          messages.push({ turn: b.turn, seq: seq++, role: "user", body: b.prompt });
        }
        if (b.reply) {
          messages.push({ turn: b.turn, seq: seq++, role: "assistant", body: b.reply });
        }
      }
      for (const run of orderedRuns) {
        const tnum = turnNum(run.id);
        messages.push({ turn: tnum, seq: seq++, role: "user", body: run.prompt });
        const rNodes = nodesByRun.get(run.id) ?? [];
        if (run.shape === "single") {
          const combined = rNodes
            .map((n) => streamByNode.get(n.id) ?? n.output_md)
            .filter(Boolean)
            .join("\n\n");
          if (combined) {
            messages.push({
              turn: tnum,
              seq: seq++,
              role: "assistant",
              body: combined,
            });
          }
        } else if (run.shape === "dag") {
          const summary =
            run.summary_md?.trim() ||
            rNodes
              .map((n) => streamByNode.get(n.id) ?? n.output_md)
              .filter(Boolean)
              .slice(-1)[0] ||
            "";
          if (summary) {
            messages.push({
              turn: tnum,
              seq: seq++,
              role: "assistant",
              body: summary,
            });
          }
        }
        for (const tagged of snap.messages) {
          if (
            tagged.run_id === run.id &&
            (tagged.tag === "followup_question" || tagged.tag === "followup_answer")
          ) {
            messages.push({
              turn: tnum,
              seq: seq++,
              role: tagged.role === "user" ? "user" : "assistant",
              body: tagged.content_md,
              tag: tagged.tag,
            });
          }
        }
      }

      current = {
        session: requestedSession,
        title: snap.thread.title,
        cwd,
        archived: snap.thread.archived || archivedThreadIds.has(snap.thread.id) ? 1 : 0,
        access: "ask" as const,
        last_state: snap.thread.active_run_id ? ("running" as const) : ("done" as const),
        queue: { token: "v2", entries: [] },
        tasks: { rev: 0, items: [] },
        policy: { mode: "ask", target: "", rev: 0 },
        versions: [],
        guidance: [],
        kept: [],
        capacities: [],
        activity,
        turns,
        messages,
        bindings: [],
      };
    }
  }

  const readyReal = cachedAgents.filter((a) => a.availability === "ready").length;
  const visibleAgents = cachedAgents.filter(
    (a) => a.id !== "legato-demo" || readyReal === 0,
  );
  const hub = visibleAgents.map(toUiAgent);

  const tools: Record<string, boolean> = {
    auto: readyReal > 0 || hub.some((a) => a.usable),
    codex: false,
    claude: false,
    node: true,
    sdk: true,
    runtime: true,
  };
  for (const a of hub) {
    tools[a.id] = a.usable;
  }

  const actionableItems = attnRes.items.filter(
    (a) => a.blocking && (a.status === "pending" || a.status === "needs_redo"),
  );
  const inbox = actionableItems.map(mapAttentionToLegacyQuestion);

  const projectPaths = [
    ...new Set(
      cachedWorkspaces
        .map((w) => normalizeWorkspacePath(w.root_path))
        .filter((p) => p && p !== "."),
    ),
  ];

  const places = cachedWorkspaces.map((w) => ({
    id: w.id,
    name: w.name,
    waiting: actionableItems.filter((a) => a.workspace_id === w.id).length,
  }));

  const templateFlows = cachedTemplates.map((tpl) =>
    templateToFlow(tpl, requestedSession),
  );
  const savedFlows = cachedSavedWorkflows.map((rec) =>
    savedWorkflowToFlow(rec, requestedSession),
  );
  const work: Work = {
    ...emptyWork,
    items: savedFlows,
    templates: templateFlows.map((f) => ({
      id: f.id,
      title: f.title,
      graph: f.versions[0] ?? { title: f.title, nodes: [] },
    })),
  };

  return {
    coordination: { runs: [], records: [], pending: [] },
    rescues: [],
    reviews: [],
    desk: {
      id: activeWs.id,
      places,
      projects: projectPaths,
      points: [],
      links: [],
      branches: [],
      advice: [],
    },
    hub,
    automation: {
      rules: [],
      notes: [],
      login: false,
      notify: 0,
      paused: 0,
    },
    pendingMemory: [],
    work,
    decisions,
    sessions,
    active: activeJobs,
    current,
    inbox,
    worker: true,
    draining: false,
    tools,
  };
}

function uiStorageKey(spaceId: string): string {
  return `legato.v2.ui.${spaceId || "default"}`;
}

export async function v2Request<T>(op: string, rawArgs: object = {}): Promise<T> {
  try {
    return await v2RequestInner<T>(op, rawArgs);
  } catch (err) {
    if (err instanceof DaemonRpcError) {
      const localized = errorMessage(err.rpcError.code);
      throw new Error(
        err.rpcError.detail ? `${localized} (${err.rpcError.detail})` : localized,
      );
    }
    throw err;
  }
}

async function v2RequestInner<T>(op: string, rawArgs: object = {}): Promise<T> {
  const args = rawArgs as Record<string, unknown>;

  if (op === "pickFolder") {
    const picked = await transport.pickFolder();
    if (typeof picked === "string" && picked.trim()) {
      const clean = normalizeWorkspacePath(picked);
      try {
        await resolveWorkspaceByPathOrCreate(clean);
        emitPush("structural");
      } catch {
        // Still return selected folder path even if workspace creation fails.
      }
      return clean as unknown as T;
    }
    return picked as unknown as T;
  }

  if (op === "snapshot") {
    return (await buildSnapshot(args)) as unknown as T;
  }

  if (op === "tail") {
    const turnIdNum = Number(args.turn || 0);
    const cursor = Number(args.cursor || 0);
    const runUuid = runNumToUuid.get(turnIdNum);
    const full = runUuid ? streamByRun.get(runUuid) ?? "" : "";
    const delta = cursor > 0 ? full.slice(Math.max(0, cursor - 1)) : full;
    return {
      cursor: full.length + 1,
      text: delta,
      state: runUuid && streamByRun.has(runUuid) ? "running" : null,
      marks: [],
    } as unknown as T;
  }

  if (op === "send") {
    await ensureBootstrapped();
    const text = String(args.text ?? "").trim();
    const titleInput = typeof args.titleInput === "string" ? args.titleInput.trim() : undefined;
    const reqSession = Number(args.session || 0);
    const cwd = typeof args.cwd === "string" ? args.cwd : null;
    const ws = await resolveWorkspaceByPathOrCreate(cwd);

    let threadUuid = reqSession > 0 ? threadNumToUuid.get(reqSession) : undefined;
    if (!threadUuid) {
      const created = await transport.call("thread.create", {
        workspace_id: ws.id,
        title: titleInput || "新会话",
        title_is_placeholder: true,
        mode: cwd ? "engineering" : "calm",
      });
      threadUuid = created.id;
    }

    const teamArg = Array.isArray(args.team)
      ? (args.team as {
          harness: string;
          model?: string;
          effort?: string;
          nativePermission?: NativePermissionSelection;
          smartRiskAssist?: boolean;
        }[])
      : [];
    const singleNativePerm = (args.nativePermission ?? undefined) as
      | NativePermissionSelection
      | undefined;
    const singleSmartAssist =
      typeof args.smartRiskAssist === "boolean" ? args.smartRiskAssist : undefined;
    const multiMode = String(args.mode ?? "compare");
    let shape: RunShape = "single";
    let agents: AgentSelection[] = [];

    if (teamArg.length > 1) {
      shape = multiMode === "talk" ? "discuss" : "compare";
      agents = teamArg.map((m) => ({
        agent_id: daemonAgentId(m.harness),
        model: m.model || undefined,
        reasoning_effort: m.effort || undefined,
        native_permission: m.nativePermission,
        smart_risk_assist: m.smartRiskAssist,
      }));
    } else {
      const rawHarness = String(args.harness ?? "auto");
      const harness = rawHarness === "auto" ? "auto" : daemonAgentId(rawHarness);
      agents = [
        {
          agent_id: harness,
          model: typeof args.model === "string" && args.model ? args.model : undefined,
          reasoning_effort:
            typeof args.effort === "string" && args.effort ? args.effort : undefined,
          native_permission: singleNativePerm,
          smart_risk_assist: singleSmartAssist,
        },
      ];
    }

    const access = String(args.access ?? "ask");
    // Plan mode is labelled read-only in the composer, so it must never reach a writable sandbox.
    const planMode = args.plan === true;
    const defaultIso = v2DefaultIsolation();
    const isolation: IsolationMode =
      access === "read" || planMode
        ? "read_only"
        : shape === "compare"
          ? "worktree_cow"
          : defaultIso;
    const permissionMode: PermissionMode =
      access === "read" || planMode
        ? "read_only"
        : access === "smart"
          ? "smart"
          : access === "full" || access === "auto" || access === "write"
            ? "auto"
            : "ask";

    const rawExclude = Array.isArray(args.exclude) ? (args.exclude as string[]) : [];
    const excludedMemoryIds = rawExclude
      .map((k) => (k.startsWith("mem:") ? k.slice(4) : k.startsWith("mem_") ? k : ""))
      .filter(Boolean);

    const rawRefs = Array.isArray(args.refs)
      ? (args.refs as { id?: number | string; live?: boolean }[])
      : [];
    const references: EntityReference[] = [];
    const seenRefKeys = new Set<string>();
    const inlineReferenceBlocks: string[] = [];
    for (const refArg of rawRefs) {
      const cid = Number(refArg?.id || 0);
      if (!cid) continue;
      const cited = citedMaterials.get(cid);
      if (!cited) continue;
      const srcKind = String(cited.source.kind ?? "");
      if (cited.entityRef) {
        const dedupKey = `${cited.entityRef.kind}:${cited.entityRef.id}`;
        if (!seenRefKeys.has(dedupKey)) {
          seenRefKeys.add(dedupKey);
          references.push(cited.entityRef);
        }
      }
      if (srcKind !== "file" && srcKind !== "patch" && cited.text.trim()) {
        const snippet = cited.text.slice(0, 12_000);
        inlineReferenceBlocks.push(`[Legato 引用 · ${cited.name}]\n${snippet}`);
      } else if (srcKind === "file" && !cited.entityRef && cited.text.trim()) {
        inlineReferenceBlocks.push(`[Legato 引用 · ${cited.name}]\n${cited.text.slice(0, 12_000)}`);
      }
    }
    const finalPrompt =
      inlineReferenceBlocks.length > 0
        ? `${text}\n\n${inlineReferenceBlocks.join("\n\n")}`
        : text;

    const started = await transport.call("run.start", {
      thread_id: threadUuid,
      prompt: finalPrompt,
      title_input: titleInput,
      ...(args.drawing && shape === "single" && ["auto","codex"].includes(agents[0].agent_id)
        ? { board_enabled: true, drawing: args.drawing as DrawingOptions } : {}),
      shape,
      agents,
      isolation_mode: isolation,
      permission_mode: permissionMode,
      native_permission: singleNativePerm,
      smart_risk_assist: singleSmartAssist,
      references,
      excluded_memory_ids: excludedMemoryIds,
    });

    return {
      session: sessionNum(threadUuid),
      turn: turnNum(started.run.id),
    } as unknown as T;
  }

  if (op === "cancel") {
    const turnIdNum = Number(args.id || args.turn || 0);
    const runUuid = runNumToUuid.get(turnIdNum);
    if (runUuid) {
      await transport.call("run.cancel", { run_id: runUuid });
    }
    return { ok: true } as unknown as T;
  }

  if (op === "rename") {
    const sid = Number(args.session || 0);
    const uuid = threadNumToUuid.get(sid);
    const title = String(args.title ?? "").trim();
    if (!uuid || !title) throw new Error(errorMessage("INVALID_PARAMS"));
    await transport.call("thread.rename", { thread_id: uuid, title });
    return { ok: true } as unknown as T;
  }

  if (op === "archive") {
    const sid = Number(args.session || 0);
    const uuid = threadNumToUuid.get(sid);
    if (uuid) {
      if (args.archive) archivedThreadIds.add(uuid);
      else archivedThreadIds.delete(uuid);
      persistArchivedThreads();
      emitPush("structural");
    }
    return { ok: true } as unknown as T;
  }

  if (op === "models") {
    await ensureBootstrapped();
    if (cachedAgents.length === 0) {
      const res = await transport.call("agent.list", {});
      recordAgents(res.agents);
    }
    const target = daemonAgentId(String(args.harness ?? "claude"));
    let found = cachedAgents.find((a) => a.id === target);
    if (!found || (found.model_catalog.length === 0 && found.models.length === 0 && found.availability === "ready")) {
      await probeAgentsDedup();
      found = cachedAgents.find((a) => a.id === target);
    }
    return (found ? toUiModels(found) : []) as unknown as T;
  }

  if (op === "checkAgent") {
    await probeAgentsDedup();
    const target = daemonAgentId(String(args.harness ?? args.id ?? "claude"));
    const found = cachedAgents.find((a) => a.id === target);
    return (found ? toUiAgent(found).cap : { state: "missing", models: [] }) as unknown as T;
  }

  if (op === "hub") {
    await ensureBootstrapped();
    const action = String(args.action ?? "");
    if (action === "choices") {
      try {
        const wsRoot = typeof args.cwd === "string" && args.cwd ? args.cwd : undefined;
        const ws = wsRoot ? cachedWorkspaces.find((w) => w.root_path === wsRoot) : undefined;
        const [skillRes, mcpRes] = await Promise.all([
          transport.call("skill.list", {
            workspace_id: ws?.id,
            workspace_root: wsRoot,
          }),
          transport.call("mcp.list", { workspace_id: ws?.id }),
        ]);
        cachedSkills = skillRes.skills;
        cachedMcpServers = mcpRes.servers;
        const allUiAgents = cachedAgents.map((a) => uiHarnessId(a.id));
        const mentions = skillRes.skills
          .filter((s) => s.enabled)
          .map((s) => ({
            name: s.slug,
            title: s.name,
            description: s.description,
            enabled: s.enabled,
            holders:
              s.harnesses.length > 0
                ? s.harnesses.map((h) => uiHarnessId(h))
                : allUiAgents.length > 0
                  ? allUiAgents
                  : ["claude", "codex", "antigravity", "kimi", "opencode", "dsh", "pi"],
          }));
        return {
          skills: skillRes.skills.map((s) => s.slug),
          mentions,
        } as unknown as T;
      } catch {
        return { skills: [], mentions: [] } as unknown as T;
      }
    }
    if (action === "settings") {
      const readyId = uiHarnessId(
        cachedAgents.find((a) => a.availability === "ready")?.id ?? "claude",
      );
      const doc = {
        extensions: [],
        rules: [],
        preferred: readyId,
        classifier: "",
        fallback: "",
      };
      return {
        native: [],
        config: { doc, rev: 1, undo: 0 },
        effective: { doc },
      } as unknown as T;
    }
    if (action === "recommend") {
      try {
        const promptText = String(args.prompt ?? args.text ?? "");
        const accessMode = String(args.access ?? "ask");
        const iso: IsolationMode =
          accessMode === "read" ? "read_only" : v2DefaultIsolation();
        const decision = await transport.call("auto_routing.preview", {
          prompt: promptText,
          isolation_mode: iso,
        });
        const label = decision.slot.label
          ? `${decision.reason} · ${decision.slot.label}`
          : decision.reason;
        return {
          id: uiHarnessId(decision.slot.agent_id),
          reason: label,
          eligible: cachedAgents
            .filter((a) => a.availability === "ready")
            .map((a) => uiHarnessId(a.id)),
          rev: 1,
        } as unknown as T;
      } catch {
        const ready = cachedAgents.find((a) => a.availability === "ready");
        return {
          id: uiHarnessId(ready?.id ?? "claude"),
          reason: "基于本地已就绪 Agent 自动路由",
          eligible: cachedAgents
            .filter((a) => a.availability === "ready")
            .map((a) => uiHarnessId(a.id)),
          rev: 1,
        } as unknown as T;
      }
    }
    if (action === "install" || action === "login") {
      const agentId = daemonAgentId(String(args.harness ?? args.id ?? "claude"));
      await transport.call("agent.setup", {
        agent_id: agentId,
        action: action === "install" ? "install" : "login",
      });
      return { ok: true } as unknown as T;
    }
    return {} as unknown as T;
  }

  if (op === "desk") {
    await ensureBootstrapped();
    const action = String(args.action ?? "");
    const spaceId = String(args._space ?? activeWorkspaceId ?? "default");
    if (action === "loadUI") {
      try {
        const raw = await Storage.getItem(uiStorageKey(spaceId));
        return (raw ? JSON.parse(raw) : null) as unknown as T;
      } catch {
        return null as unknown as T;
      }
    }
    if (action === "saveUI") {
      try {
        await Storage.setItem(uiStorageKey(spaceId), JSON.stringify(args.value ?? null));
      } catch {
        // Ignore storage errors.
      }
      return { ok: true } as unknown as T;
    }
    if (action === "search") {
      const query = String(args.query ?? "").trim();
      if (!query) return [] as unknown as T;
      const res = await transport.call("thread.search", { query, limit: 24 });
      return res.hits.map((h) => {
        const runs = runsByThread.get(h.thread_id) ?? [];
        const matchedRun =
          runs.find((r) => Math.abs(r.created_at - h.created_at) < 120_000) ?? runs[runs.length - 1];
        const tnum = matchedRun ? turnNum(matchedRun.id) : 0;
        return {
          session: sessionNum(h.thread_id),
          turn: tnum,
          matches: tnum ? [tnum] : [],
          title: h.thread_title || "未命名会话",
          text: h.snippet,
        };
      }) as unknown as T;
    }
    if (action === "createSpace" || action === "link") {
      const rawPath = typeof args.path === "string" && args.path.trim() ? args.path.trim() : ".";
      const path = rawPath === "." ? "." : normalizeWorkspacePath(rawPath);
      if (path !== ".") {
        const existing = cachedWorkspaces.find((w) => normalizeWorkspacePath(w.root_path) === path);
        if (existing) {
          activeWorkspaceId = existing.id;
          emitPush("structural");
          return { id: existing.id } as unknown as T;
        }
      }
      const name =
        typeof args.name === "string" && args.name.trim()
          ? args.name.trim()
          : path.split("/").filter(Boolean).pop() || "Workspace";
      const requestedMode =
        args.mode === "calm" || args.mode === "engineering"
          ? args.mode
          : path !== "."
            ? "engineering"
            : "calm";
      const requestedIsolation =
        args.default_isolation === "direct_snapshot" ||
        args.default_isolation === "worktree_cow" ||
        args.default_isolation === "read_only"
          ? args.default_isolation
          : path !== "."
            ? "worktree_cow"
            : "direct_snapshot";
      const created = await transport.call("workspace.create", {
        name,
        root_path: path,
        mode: requestedMode,
        default_isolation: requestedIsolation,
      });
      cachedWorkspaces = [...cachedWorkspaces, created];
      activeWorkspaceId = created.id;
      emitPush("structural");
      return { id: created.id } as unknown as T;
    }
    if (action === "switch") {
      const target = String(args.id ?? args._space ?? "");
      if (target) activeWorkspaceId = target;
      return { ok: true } as unknown as T;
    }
    if (action === "newSession") {
      const path = typeof args.path === "string" ? args.path : null;
      const ws = await resolveWorkspaceByPathOrCreate(path);
      const created = await transport.call("thread.create", {
        workspace_id: ws.id,
        title: String(args.name ?? "新会话"),
        title_is_placeholder: args.name == null,
        mode: path ? "engineering" : "calm",
      });
      return { session: sessionNum(created.id) } as unknown as T;
    }
    return { ok: true } as unknown as T;
  }

  if (op === "memory") {
    await ensureBootstrapped();
    const action = String(args.action ?? "list");
    const ws = workspaceForPath(typeof args.path === "string" ? args.path : undefined);
    const workspaceId =
      typeof args.workspace_id === "string" && args.workspace_id
        ? args.workspace_id
        : ws?.id ?? activeWorkspaceId ?? undefined;

    if (action === "list") {
      const res = await transport.call("memory.list", {
        workspace_id: workspaceId,
      });
      return {
        root: ws?.root_path ?? ".",
        bytes: res.items.reduce((n, r) => n + r.content_md.length, 0),
        compressed: false,
        entries: res.items.map(mapMemoryItemToLegacyEntry),
        materials: [],
        native: [],
        flows: [],
      } as unknown as T;
    }
    if (action === "add" || action === "save" || action === "edit") {
      const body = String(args.body ?? "").trim();
      if (body) {
        const rawScope = String(args.scope ?? "personal");
        const scope: MemoryScope =
          rawScope === "user" || rawScope === "personal" ? "personal" : "workspace";
        const kind: MemoryKind =
          args.kind === "rule" || rawScope === "instruction" ? "rule" : "memory";
        const idNum = Number(args.id || 0);
        const existingId =
          typeof args.memory_id === "string" && args.memory_id
            ? args.memory_id
            : idNum > 0
              ? ruleNumToUuid.get(idNum)
              : undefined;
        await transport.call("memory.upsert", {
          id: existingId,
          scope,
          workspace_id: scope === "workspace" ? workspaceId : undefined,
          kind,
          storage: args.storage === "shared_agents_md" ? "shared_agents_md" : "local",
          content_md: body,
        });
        emitPush("structural");
      }
      return { ok: true } as unknown as T;
    }
    if (action === "delete" || action === "remove") {
      const idNum = Number(args.id || 0);
      const uuid =
        typeof args.memory_id === "string" && args.memory_id
          ? args.memory_id
          : ruleNumToUuid.get(idNum);
      if (uuid) {
        await transport.call("memory.delete", { id: uuid });
        emitPush("structural");
      }
      return { ok: true } as unknown as T;
    }
    if (action === "undo") {
      const idNum = Number(args.id || 0);
      const uuid =
        typeof args.memory_id === "string" && args.memory_id
          ? args.memory_id
          : ruleNumToUuid.get(idNum);
      if (uuid) {
        await transport.call("memory.undo", { id: uuid });
        emitPush("structural");
      }
      return { ok: true } as unknown as T;
    }
    if (action === "approve" || action === "dismiss") {
      const idNum = Number(args.id || 0);
      const uuid =
        typeof args.memory_id === "string" && args.memory_id
          ? args.memory_id
          : ruleNumToUuid.get(idNum);
      if (uuid) {
        await transport.call("memory.resolve_suggestion", {
          id: uuid,
          accept: action === "approve",
        });
        emitPush("structural");
      }
      return { ok: true } as unknown as T;
    }
    return { ok: true } as unknown as T;
  }

  if (op === "answer") {
    const qid = Number(args.id || 0);
    const uuid =
      typeof args.item_id === "string" && args.item_id
        ? args.item_id
        : approvalNumToUuid.get(qid);
    if (uuid) {
      // Explicit action contract ONLY — never infer approval from free-form text!
      const rawAction = String(args.action ?? "");
      const validActions: AttentionDecisionAction[] = [
        "allow",
        "allow_similar",
        "deny",
        "answer",
        "choose_candidate",
        "accept_failover",
        "decline_failover",
      ];
      if (!validActions.includes(rawAction as AttentionDecisionAction)) {
        throw new Error(`explicit decision action required, got "${rawAction}"`);
      }
      const current = attentionItemsById.get(uuid);
      await v2AttentionResolve({
        item_id: uuid,
        expected_version: Number(args.expected_version ?? current?.version ?? 1),
        action: rawAction as AttentionDecisionAction,
        selected_option_ids: Array.isArray(args.selected_option_ids)
          ? (args.selected_option_ids as string[])
          : undefined,
        answer_text: typeof args.answer_text === "string" ? args.answer_text : undefined,
        note: typeof args.note === "string" ? args.note : undefined,
        chosen_node_id: typeof args.chosen_node_id === "string" ? args.chosen_node_id : undefined,
      });
    }
    return { ok: true } as unknown as T;
  }

  if (op === "round") {
    const action = String(args.action ?? "");
    const anchor = Number(args.anchor || 0);
    const runUuid = runNumToUuid.get(anchor);
    if (runUuid) {
      if (action === "discuss" || action === "crossReview") {
        await transport.call("run.cross_discuss", {
          source_run_id: runUuid,
          focus_prompt: typeof args.prompt === "string" ? args.prompt : undefined,
        });
      } else if (action === "invite" && typeof args.harness === "string") {
        await transport.call("run.invite_agent", {
          source_run_id: runUuid,
          agent: { agent_id: daemonAgentId(args.harness) },
        });
      } else if (action === "adopt") {
        const patches = cachedPatchesByRun.get(runUuid) ?? [];
        const requestedPatchId =
          typeof args.patchId === "string" && args.patchId.trim() ? args.patchId.trim() : undefined;
        const requestedNodeId =
          typeof args.nodeId === "string" && args.nodeId.trim() ? args.nodeId.trim() : undefined;
        const requestedHarness =
          typeof args.harness === "string" && args.harness.trim()
            ? daemonAgentId(args.harness.trim())
            : undefined;
        const targetPatch =
          (requestedPatchId ? patches.find((p) => p.id === requestedPatchId) : undefined) ??
          (requestedNodeId ? patches.find((p) => p.node_id === requestedNodeId) : undefined) ??
          (requestedHarness
            ? patches.find((p) => p.title.toLowerCase().includes(requestedHarness.toLowerCase()))
            : undefined) ??
          (patches.length === 1 ? patches[0] : undefined);
        if (!targetPatch && !requestedNodeId) {
          throw new Error("请明确指定要采纳的候选方案");
        }
        await transport.call("run.fuse", {
          source_run_id: runUuid,
          strategy: "adopt_candidate",
          adopt_patch_id: targetPatch?.id,
          adopt_node_id: requestedNodeId,
          apply_immediately: true,
        });
        emitPush("structural");
      } else if (action === "fuse") {
        const synthHarness =
          typeof args.harness === "string" && args.harness.trim()
            ? daemonAgentId(args.harness.trim())
            : "claude";
        await transport.call("run.fuse", {
          source_run_id: runUuid,
          strategy: "agent_synthesize",
          synthesizer: { agent_id: synthHarness },
          instructions: typeof args.instructions === "string" ? args.instructions : undefined,
          apply_immediately: false,
        });
        emitPush("structural");
      } else if (action === "discard") {
        await transport.call("run.discard_compare", {
          source_run_id: runUuid,
          reason: typeof args.reason === "string" ? args.reason : undefined,
        });
        emitPush("structural");
      } else if (action === "mixPreview") {
        const patches = cachedPatchesByRun.get(runUuid) ?? [];
        const files: Array<{
          path: string;
          candidates: Array<{ patchId: string; title: string; additions: number; deletions: number; hunkIds: string[] }>;
        }> = [];
        const byPath = new Map<
          string,
          Array<{ patchId: string; title: string; additions: number; deletions: number; hunkIds: string[] }>
        >();
        for (const p of patches) {
          try {
            const detail = await transport.call("patch.get_diff", { patch_id: p.id });
            for (const f of detail.files) {
              const list = byPath.get(f.path) ?? [];
              list.push({
                patchId: p.id,
                title: p.title,
                additions: f.additions,
                deletions: f.deletions,
                hunkIds: f.hunks.map((h) => h.hunk_id),
              });
              byPath.set(f.path, list);
            }
          } catch {
            // Skip unreadable candidate diff.
          }
        }
        for (const [path, candidates] of byPath.entries()) {
          files.push({ path, candidates });
        }
        const conflicts = files.filter((f) => f.candidates.length > 1).map((f) => f.path);
        return { files, conflicts } as unknown as T;
      } else if (action === "mix") {
        const hunkPicks = Array.isArray(args.hunkPicks)
          ? (args.hunkPicks as Array<{ patch_id: string; file_path: string; hunk_ids: string[] }>)
          : [];
        const filePicks = Array.isArray(args.filePicks)
          ? (args.filePicks as Array<{ file_path: string; patch_id: string }>)
          : [];
        const res = await transport.call("run.fuse", {
          source_run_id: runUuid,
          strategy: hunkPicks.length > 0 ? "mix_by_hunk" : "mix_by_file",
          hunk_picks: hunkPicks,
          file_picks: filePicks,
          verify_before_apply: true,
          apply_immediately: args.apply !== false,
        });
        emitPush("structural");
        return res as unknown as T;
      }
    }
    return { ok: true } as unknown as T;
  }

  if (op === "auto") {
    await ensureBootstrapped();
    const action = String(args.action ?? "");
    if (action === "compose") {
      const prompt = String(args.text ?? "").trim();
      const ws = await resolveWorkspaceByPathOrCreate(
        typeof args.cwd === "string" ? args.cwd : null,
      );
      const reqSession = Number(args.session || 0);
      let threadUuid = reqSession ? threadNumToUuid.get(reqSession) : undefined;
      if (!threadUuid) {
        const created = await transport.call("thread.create", {
          workspace_id: ws.id,
          title: prompt.slice(0, 48) || "新工作流",
          mode: "engineering",
        });
        threadUuid = created.id;
        sessionNum(created.id);
      }
      const proposalTurn = nextAutoProposalTurn++;
      try {
        const draft = await transport.call("workflow.plan_from_prompt", {
          thread_id: threadUuid,
          prompt,
        });
        const graph: Graph = {
          title: draft.title,
          nodes: draft.steps.map((s, idx) => ({
            id: s.id,
            title: s.label,
            kind:
              s.kind === "command"
                ? "check"
                : s.kind === "gate"
                  ? "human"
                  : ("write" as StepKind),
            prompt: s.prompt ?? "",
            deps: s.deps,
            harness: uiHarnessId(s.agent_id ?? "claude"),
            command: s.command ?? undefined,
            x: 40 + idx * 240,
            y: 80,
          })),
        };
        pendingAutoProposals.set(proposalTurn, {
          state: "done",
          draft: { kind: "workflow", graph },
        });
      } catch (err) {
        pendingAutoProposals.set(proposalTurn, {
          state: "error",
          error: err instanceof Error ? err.message : String(err),
        });
      }
      return { turn: proposalTurn } as unknown as T;
    }
    if (action === "proposal") {
      const t = Number(args.turn || 0);
      const hit = pendingAutoProposals.get(t);
      if (hit) {
        pendingAutoProposals.delete(t);
        return hit as unknown as T;
      }
      return { state: "error", error: "拟定草稿已过期，请重试" } as unknown as T;
    }
    return { state: "error", error: "未知拟定动作" } as unknown as T;
  }

  if (op === "changes") {
    const turnIdNum = Number(args.turn || 0);
    const runUuid = runNumToUuid.get(turnIdNum);
    const patches = runUuid
      ? cachedPatchesByRun.get(runUuid) ?? []
      : [...cachedPatchesByRun.values()].flat();
    const out = [];
    for (const p of patches) {
      try {
        const detail = await transport.call("patch.get_diff", { patch_id: p.id });
        for (const f of detail.files) {
          out.push({
            root: p.worktree_path ?? ".",
            path: f.path,
            diff: detail.diff_text,
            conflict: false,
            kind: p.apply_status,
          });
        }
      } catch {
        // Skip unreadable patch.
      }
    }
    return out as unknown as T;
  }

  if (op === "flow") {
    await ensureBootstrapped();
    const action = String(args.action ?? "");
    const fid = Number(args.flow || args.id || 0);
    const reqSession = Number(args.session || 0);
    const ws = await resolveWorkspaceByPathOrCreate(
      typeof args.cwd === "string" ? args.cwd : null,
    );

    if (action === "save" || action === "plan") {
      const graph = (args.graph as Graph | undefined) ?? { title: "新工作流", nodes: [] };
      let session = reqSession;
      if (!session) {
        const created = await transport.call("thread.create", {
          workspace_id: ws.id,
          title: graph.title || "新工作流",
          mode: "engineering",
        });
        session = sessionNum(created.id);
      }
      const existingRec = fid ? flowNumToSavedWorkflow.get(fid) : undefined;
      const yamlSource = graphToWorkflowYaml(graph);
      const saved = await transport.call("workflow.save", {
        id: existingRec?.id,
        workspace_id: ws.id,
        yaml_source: yamlSource,
        schedule_enabled: existingRec?.schedule_enabled ?? false,
      });
      cachedSavedWorkflows = [
        saved,
        ...cachedSavedWorkflows.filter((w) => w.id !== saved.id),
      ];
      const flowView = savedWorkflowToFlow(saved, session);
      emitPush("structural");
      return { ok: true, flow: flowView.id, session } as unknown as T;
    }

    if (action === "delete" && fid) {
      const existingRec = flowNumToSavedWorkflow.get(fid);
      if (existingRec) {
        await transport.call("workflow.delete", { workflow_id: existingRec.id });
        cachedSavedWorkflows = cachedSavedWorkflows.filter((w) => w.id !== existingRec.id);
        flowNumToSavedWorkflow.delete(fid);
      }
      emitPush("structural");
      return { ok: true } as unknown as T;
    }

    if (action === "run" || action === "restart") {
      const savedRec = fid ? flowNumToSavedWorkflow.get(fid) : undefined;
      const tpl = fid ? flowNumToTemplate.get(fid) : undefined;
      const yaml = savedRec?.yaml_source ?? tpl?.yaml_source;
      const title = savedRec?.name ?? tpl?.name ?? "Workflow";
      if (yaml) {
        let threadUuid = reqSession ? threadNumToUuid.get(reqSession) : undefined;
        if (!threadUuid) {
          const created = await transport.call("thread.create", {
            workspace_id: ws.id,
            title,
            mode: "engineering",
          });
          threadUuid = created.id;
          sessionNum(created.id);
        }
        await transport.call("run.start", {
          thread_id: threadUuid,
          prompt: tpl?.description || title,
          shape: "dag",
          agents: [],
          isolation_mode: "direct_snapshot",
          workflow_yaml: yaml,
          references: [],
        });
        emitPush("structural");
      }
      return { ok: true } as unknown as T;
    }
    return { ok: true } as unknown as T;
  }

  if (op === "files") {
    await ensureBootstrapped();
    const ws = await resolveWorkspaceByPathOrCreate(
      typeof args.root === "string" ? args.root : typeof args.cwd === "string" ? args.cwd : null,
    );
    const query = typeof args.query === "string" && args.query.trim() ? args.query.trim() : undefined;
    const limit = typeof args.limit === "number" && args.limit > 0 ? Math.min(2000, Math.floor(args.limit)) : 2000;
    const res = await transport.call("workspace.list_files", {
      workspace_id: ws.id,
      query,
      limit,
    });
    return res.files.map((path) => ({ path, folder: false })) as unknown as T;
  }

  if (op === "read") {
    await ensureBootstrapped();
    const ws = await resolveWorkspaceByPathOrCreate(
      typeof args.root === "string" ? args.root : typeof args.cwd === "string" ? args.cwd : null,
    );
    const relPath = String(args.path ?? "");
    const res = await transport.call("workspace.read_file", {
      workspace_id: ws.id,
      rel_path: relPath,
    });
    if (typeof res.mtime_ms === "number") {
      fileMtimeByKey.set(fileMtimeKey(ws.id, relPath), res.mtime_ms);
    }
    return res.content as unknown as T;
  }

  if (op === "save") {
    await ensureBootstrapped();
    const ws = await resolveWorkspaceByPathOrCreate(
      typeof args.root === "string" ? args.root : typeof args.cwd === "string" ? args.cwd : null,
    );
    const relPath = String(args.path ?? "");
    const key = fileMtimeKey(ws.id, relPath);
    const expectedMtime = args.force ? undefined : fileMtimeByKey.get(key);
    const written = await transport.call("workspace.write_file", {
      workspace_id: ws.id,
      rel_path: relPath,
      content: String(args.text ?? args.value ?? args.content ?? ""),
      expected_mtime_ms: expectedMtime,
    });
    if (typeof written.mtime_ms === "number") {
      fileMtimeByKey.set(key, written.mtime_ms);
    }
    return { ok: true, mtime_ms: written.mtime_ms } as unknown as T;
  }

  if (op === "ide") {
    const requestedEditor =
      typeof args.editor === "string"
        ? args.editor
        : typeof args.app === "string"
          ? args.app
          : "";
    if ((args.open || typeof args.app === "string") && requestedEditor) {
      await ensureBootstrapped();
      const ws = await resolveWorkspaceByPathOrCreate(
        typeof args.root === "string" ? args.root : null,
      );
      await transport.call("workspace.open_external", {
        workspace_id: ws.id,
        editor: requestedEditor as "cursor" | "vscode" | "zed" | "finder",
        rel_path: typeof args.path === "string" ? args.path : undefined,
      });
      return { ok: true } as unknown as T;
    }
    return ["cursor", "vscode", "zed", "finder"] as unknown as T;
  }

  if (op === "git") {
    await ensureBootstrapped();
    const ws = await resolveWorkspaceByPathOrCreate(
      typeof args.root === "string" ? args.root : typeof args.cwd === "string" ? args.cwd : null,
    );
    const action = String(args.action ?? "view");
    if (action === "files") {
      const res = await transport.call("workspace.list_files", {
        workspace_id: ws.id,
        limit: 200,
      });
      return res.files as unknown as T;
    }
    const buildBrief = async () => {
      const st = await transport.call("git.status", { workspace_id: ws.id });
      if (!st.is_repo) {
        return { isRepo: false };
      }
      const norm = (p: string) => p.replace(/\/+$/, "");
      const curRoot = norm(ws.root_path);
      const worktrees = st.worktrees.map((w) => ({
        path: w.path,
        branch: w.branch ?? "",
        current: norm(w.path) === curRoot,
      }));
      const curIdx = worktrees.findIndex((w) => w.current);
      const isWorktree = worktrees.length > 1 && curIdx > 0;
      const worktreeBranches = worktrees
        .filter((w) => !w.current && w.branch)
        .map((w) => w.branch);
      const branches = [
        ...new Set(
          [st.branch, ...worktrees.map((w) => w.branch)].filter(
            (b): b is string => Boolean(b),
          ),
        ),
      ];
      return {
        isRepo: true,
        branch: st.branch ?? "",
        head: st.head_sha ?? "",
        dirty: st.files.length > 0,
        isWorktree,
        branches,
        worktreeBranches,
        worktrees,
      };
    };
    const isSafeBranchRef = (b: string) =>
      /^[A-Za-z0-9._/-]+$/.test(b) &&
      !b.startsWith("-") &&
      !b.startsWith("/") &&
      !b.endsWith("/") &&
      !b.includes("..") &&
      !b.includes("//");
    if (action === "brief") {
      return (await buildBrief()) as unknown as T;
    }
    if (action === "quickSwitch") {
      const branch = String(args.branch ?? "").trim();
      if (!isSafeBranchRef(branch)) {
        throw new Error(`无效分支名：${branch}`);
      }
      const create = args.create === true;
      const block = await transport.call("terminal.run", {
        workspace_id: ws.id,
        command: `git switch ${create ? "-c " : ""}'${branch}'`,
      });
      if (block.exit_code !== 0) {
        throw new Error(block.output.trim() || `切换分支失败：${branch}`);
      }
      return (await buildBrief()) as unknown as T;
    }
    if (action === "newWorktree") {
      const raw = String(args.branch ?? "").trim();
      const suffix = Math.random().toString(36).slice(2, 10);
      const branch = raw || `wt/${suffix}`;
      if (!isSafeBranchRef(branch)) {
        throw new Error(`无效分支名：${branch}`);
      }
      const destId = `${Date.now().toString(36)}-${suffix}`;
      const block = await transport.call("terminal.run", {
        workspace_id: ws.id,
        command: `mkdir -p "$HOME/.legato-v2/manual-worktrees" && git worktree add -b '${branch}' "$HOME/.legato-v2/manual-worktrees/${destId}" HEAD && (cd "$HOME/.legato-v2/manual-worktrees/${destId}" && pwd -P)`,
      });
      if (block.exit_code !== 0) {
        throw new Error(block.output.trim() || `新建工作树失败：${branch}`);
      }
      const resolvedPath =
        block.output
          .split(/\r?\n/)
          .map((l) => l.trim())
          .filter(Boolean)
          .pop() ?? "";
      return { path: resolvedPath, branch } as unknown as T;
    }
    if (action === "view" || action === "status") {
      const st = await transport.call("git.status", { workspace_id: ws.id });
      return {
        head: st.head_sha ?? "",
        branch: st.branch ?? "HEAD",
        files: st.files.map((f) => ({ state: f.status, staged: f.staged, path: f.path })),
        log: "",
        trees: st.worktrees.map((w) => `${w.branch ?? "detached"} ${w.path}`).join("\n"),
        branches: st.branch ? [st.branch] : [],
        grants: { stage: true, commit: true, push: true },
        links: [],
      } as unknown as T;
    }
    if (action === "diff") {
      const path = String(args.path ?? "");
      if (!path) return { path: "", staged: false, patch: "" } as unknown as T;
      return (await transport.call("git.diff", {
        workspace_id: ws.id,
        path,
        staged: args.staged === true,
      })) as unknown as T;
    }
    if (action === "stage" || action === "unstage") {
      const pathList = Array.isArray(args.paths)
        ? args.paths.map((p) => String(p)).filter(Boolean)
        : typeof args.path === "string" && args.path
          ? [args.path]
          : [];
      if (args.confirm && pathList.length > 0) {
        await transport.call("git.stage", {
          workspace_id: ws.id,
          paths: pathList,
          stage: action === "stage",
        });
        return { ok: true } as unknown as T;
      }
      const label = pathList.join(", ");
      return {
        stamp: String(Date.now()),
        title: `${action === "stage" ? "暂存" : "取消暂存"} ${label}`,
        detail: label,
        head: "",
      } as unknown as T;
    }
    if (action === "commit") {
      const message =
        String(args.message ?? "").trim() ||
        (await transport.call("git.generate_commit", { workspace_id: ws.id })).message;
      if (args.confirm) {
        return (await transport.call("git.commit", {
          workspace_id: ws.id,
          message,
        })) as unknown as T;
      }
      return {
        stamp: String(Date.now()),
        title: "提交变更",
        detail: message,
        head: "",
      } as unknown as T;
    }
    if (action === "push") {
      if (args.confirm) {
        await transport.call("git.push", { workspace_id: ws.id });
        return { ok: true } as unknown as T;
      }
      return {
        stamp: String(Date.now()),
        title: "推送到远端",
        detail: "git push",
        head: "",
      } as unknown as T;
    }
    return "" as unknown as T;
  }

  if (op === "forge") {
    await ensureBootstrapped();
    const ws = await resolveWorkspaceByPathOrCreate(
      typeof args.root === "string" ? args.root : typeof args.cwd === "string" ? args.cwd : null,
    );
    if (args.number) {
      const kind = args.kind === "issue" ? "issue" : "pr";
      return (await transport.call("git.fetch_forge", {
        workspace_id: ws.id,
        kind,
        number: String(args.number),
      })) as unknown as T;
    }
    return { items: [], available: true } as unknown as T;
  }

  if (op === "terminal" || op === "pty") {
    await ensureBootstrapped();
    const ws = await resolveWorkspaceByPathOrCreate(
      typeof args.cwd === "string" ? args.cwd : null,
    );
    if (typeof args.command === "string" && args.command.trim()) {
      return (await transport.call("terminal.run", {
        workspace_id: ws.id,
        command: args.command,
      })) as unknown as T;
    }
    return {
      ok: true,
      blocks: [...terminalBlocks.values()],
      buffers: Object.fromEntries(terminalBuffers.entries()),
    } as unknown as T;
  }

  if (op === "start") {
    cachedStatus = await transport.call("daemon.status", {});
    return cachedStatus as unknown as T;
  }

  if (op === "stop") {
    await transport.call("daemon.shutdown_for_upgrade", {
      reason: "user_stop",
      grace_period_ms: 2000,
    });
    return { ok: true } as unknown as T;
  }

  if (op === "defaults") {
    const cwdKey = typeof args.cwd === "string" ? args.cwd : "";
    const accessVal = typeof args.access === "string" ? args.access : "";
    if (cwdKey && accessVal) {
      defaultAccessByCwd.set(cwdKey, accessVal);
    }
    return ((cwdKey && defaultAccessByCwd.get(cwdKey)) || accessVal || "ask") as unknown as T;
  }

  if (op === "media") {
    if (args.discard) {
      return { ok: true } as unknown as T;
    }
    if (typeof args.preview === "string" && args.preview) {
      throw new Error(tr("当前版本暂不支持图片附件预览。", "Image attachment preview is not available in this build."));
    }
    const meta = args.metadata as Record<string, unknown> | undefined;
    const name =
      (typeof meta?.name === "string" && meta.name) ||
      (typeof args.name === "string" && args.name) ||
      "attachment";
    if (IMAGE_EXT_RE.test(name)) {
      throw new Error(
        tr(
          "当前版本暂不支持向执行者发送图片附件，请粘贴文字或使用 # 引用代码文件。",
          "Image attachments are not yet supported in v2 runs — paste text or reference files with # instead.",
        ),
      );
    }
    if (typeof args.base64 === "string" && args.base64) {
      const decoded = decodeBase64Utf8(args.base64);
      return { name, text: decoded } as unknown as T;
    }
    if (typeof args.path === "string" && args.path) {
      await ensureBootstrapped();
      const absPath = args.path.replace(/\/+$/, "");
      const matchedWs = cachedWorkspaces.find(
        (w) => absPath === w.root_path || absPath.startsWith(w.root_path.replace(/\/+$/, "") + "/"),
      );
      if (matchedWs) {
        const relPath = absPath.slice(matchedWs.root_path.replace(/\/+$/, "").length + 1);
        const res = await transport.call("workspace.read_file", {
          workspace_id: matchedWs.id,
          rel_path: relPath,
        });
        return { name, text: res.content.slice(0, 192 * 1024) } as unknown as T;
      }
      throw new Error(
        tr(
          "请从文件选择器选择或拖入当前项目目录内的文本文件。",
          "Pick the file from the file picker or drop a text file from the active workspace.",
        ),
      );
    }
    return { name, text: "" } as unknown as T;
  }

  if (op === "cite") {
    await ensureBootstrapped();
    const action = String(args.action ?? "pin");
    if (action === "preview") {
      const cid = Number(args.id || 0);
      const existing = cid ? citedMaterials.get(cid) : undefined;
      if (!existing) {
        throw new Error(tr("找不到该引用记录。", "Citation record not found."));
      }
      let nextText = existing.text;
      let changed = false;
      if (existing.source.kind === "file" && typeof existing.source.path === "string") {
        const rootPath = typeof existing.source.root === "string" ? existing.source.root : null;
        const ws = await resolveWorkspaceByPathOrCreate(rootPath);
        try {
          const res = await transport.call("workspace.read_file", {
            workspace_id: ws.id,
            rel_path: existing.source.path,
          });
          const fresh = res.content.slice(0, 160_000);
          changed = fresh !== existing.text;
          if (args.live) {
            nextText = fresh;
            existing.text = fresh;
          }
        } catch {
          // Keep snapshot text if file was removed/unreadable
        }
      }
      return {
        id: existing.id,
        name: existing.name,
        parent: existing.parent,
        text: nextText,
        rev: existing.rev,
        source: existing.source,
        live: Boolean(args.live ?? existing.live),
        changed,
      } as unknown as T;
    }

    const src = (args.source as Record<string, unknown> | undefined) ?? {};
    const kind = String(src.kind ?? "");
    let name =
      (typeof src.title === "string" && src.title) ||
      (typeof src.path === "string" && src.path) ||
      (kind || "citation");
    let parent: string | undefined;
    let textVal =
      (typeof src.text === "string" && src.text) ||
      (typeof src.excerpt === "string" && src.excerpt) ||
      "";
    let entityRef: EntityReference | undefined;

    if (kind === "file" && typeof src.path === "string" && src.path) {
      const relPath = src.path;
      const cut = relPath.lastIndexOf("/");
      name = cut >= 0 ? relPath.slice(cut + 1) : relPath;
      parent = cut >= 0 ? relPath.slice(0, cut) : undefined;
      const rootPath = typeof src.root === "string" ? src.root : null;
      const ws = await resolveWorkspaceByPathOrCreate(rootPath);
      const res = await transport.call("workspace.read_file", {
        workspace_id: ws.id,
        rel_path: relPath,
      });
      textVal = res.content.slice(0, 160_000);
      entityRef = { kind: "file", id: relPath, label: relPath };
    } else if (kind === "answer" && typeof src.id === "number") {
      const runUuid = runNumToUuid.get(src.id);
      name = tr(`回答 #${src.id}`, `Reply #${src.id}`);
      if (runUuid) {
        const nodes = nodesByRunCache.get(runUuid) ?? [];
        const outputs = nodes
          .map((n) => (n.output_md || streamByNode.get(n.id) || "").trim())
          .filter(Boolean);
        textVal = outputs.join("\n\n") || (streamByRun.get(runUuid) ?? "").trim();
        const tid = typeof src.session === "number" ? threadNumToUuid.get(src.session) : undefined;
        if (tid) {
          entityRef = { kind: "thread", id: tid, label: name };
        }
      }
    } else if (kind === "diff" && typeof src.id === "number") {
      const patchUuid = patchNumToUuid.get(src.id);
      name = `Diff #${src.id}`;
      if (patchUuid) {
        for (const list of cachedPatchesByRun.values()) {
          const hit = list.find((p) => p.id === patchUuid);
          if (hit) {
            const firstFile = hit.files_changed[0]?.path;
            if (firstFile) name = firstFile;
            textVal = hit.summary.slice(0, 160_000);
            break;
          }
        }
        try {
          const diffRes = await transport.call("patch.get_diff", { patch_id: patchUuid });
          const firstFile = diffRes.patch.files_changed[0]?.path;
          if (firstFile) name = firstFile;
          if (diffRes.diff_text) textVal = diffRes.diff_text.slice(0, 160_000);
        } catch {
          // Keep cached summary fallback when patch diff cannot be loaded.
        }
        entityRef = { kind: "patch", id: patchUuid, label: name };
      }
    } else if (kind === "session" && typeof src.session === "number") {
      const tid = threadNumToUuid.get(src.session);
      name = tr(`会话 #${src.session}`, `Chat #${src.session}`);
      if (tid) {
        const runs = runsByThread.get(tid) ?? [];
        const lines = runs.slice(-6).map((r) => {
          const nodes = nodesByRunCache.get(r.id) ?? [];
          const reply =
            nodes.map((n) => (n.output_md || "").trim()).filter(Boolean).join(" ") ||
            (streamByRun.get(r.id) ?? "").trim();
          return `User: ${r.prompt.slice(0, 240)}\nAssistant: ${reply.slice(0, 400)}`;
        });
        textVal = lines.join("\n\n");
        entityRef = { kind: "thread", id: tid, label: name };
      }
    }

    const id = nextCiteNum++;
    const record: CitedMaterialRecord = {
      id,
      name,
      parent,
      text: textVal,
      rev: "1",
      source: src,
      live: kind === "file" ? Boolean(args.live ?? true) : Boolean(args.live),
      entityRef,
    };
    citedMaterials.set(id, record);
    return {
      id: record.id,
      name: record.name,
      parent: record.parent,
      text: record.text,
      rev: record.rev,
      source: record.source,
      live: record.live,
    } as unknown as T;
  }

  if (op === "storage") {
    return {
      physical: 0,
      images: 0,
      versions: 0,
      messages: 0,
      points: 0,
      candidates: 0,
      cleaned: 0,
    } as unknown as T;
  }

  if (op === "meter") {
    const targets = Array.isArray(args.targets)
      ? (args.targets as { harness?: string }[])
      : [];
    const promptStr = typeof args.prompt === "string" ? args.prompt : "";
    const estInputTokens = Math.ceil(promptStr.length / 4);
    const list = targets.map((t) => ({
      target: String(t?.harness ?? "claude"),
      inputTokens: estInputTokens,
      records: 0,
      used: 0,
      counts: [0, 0, 0, 0],
      images: Array.isArray(args.images) ? args.images.length : 0,
      resume: false,
      compressed: false,
      earlier: [],
    }));
    return list as unknown as T;
  }

  return null as unknown as T;
}

// ---------------------------------------------------------------------------
// Direct typed v2 Rules & Memory RPC wrappers (`memory.*`)
// ---------------------------------------------------------------------------

export function v2CachedWorkspaces(): Workspace[] {
  return cachedWorkspaces;
}

export function v2ActiveWorkspaceId(): string | null {
  return activeWorkspaceId ?? cachedWorkspaces[0]?.id ?? null;
}

export function v2WorkspaceForPath(path?: string | null): Workspace | undefined {
  return workspaceForPath(path);
}

export function v2ThreadUuidForSession(sid: number): string | undefined {
  return threadNumToUuid.get(sid);
}

export async function v2EnsureThread(
  cwd?: string | null,
  title?: string,
): Promise<{ threadId: string; sessionNum: number }> {
  await ensureBootstrapped();
  const ws = await resolveWorkspaceByPathOrCreate(cwd ?? null);
  const created = await transport.call("thread.create", {
    workspace_id: ws.id,
    title: (title || "").trim().slice(0, 60) || "新会话",
    mode: "engineering",
  });
  const num = sessionNum(created.id);
  return { threadId: created.id, sessionNum: num };
}

export function v2RunUuidForTurn(turn: number): string | undefined {
  return runNumToUuid.get(turn);
}

export function v2CachedMemoryItems(): MemoryItem[] {
  return cachedMemoryItems;
}

export function v2SuggestedMemoryCount(): number {
  return cachedMemoryItems.filter((m) => m.state === "suggested").length;
}

export async function v2RefreshMemoryCache(): Promise<MemoryItem[]> {
  await ensureBootstrapped();
  const res = await transport.call("memory.list", {});
  const items = Array.isArray(res?.items) ? res.items : [];
  cachedMemoryItems = items;
  return items;
}

export async function v2MemoryList(params: MemoryListParams = {}): Promise<MemoryListResult> {
  await ensureBootstrapped();
  const res = await transport.call("memory.list", params);
  const items = Array.isArray(res?.items) ? res.items : [];
  if (!params.scope && !params.workspace_id && !params.kind && !params.state && !params.query) {
    cachedMemoryItems = items;
  } else {
    // Merge freshly listed items into cache so lookup by ID (e.g. MemoryUsageChip) stays fresh.
    const byId = new Map(cachedMemoryItems.map((m) => [m.id, m]));
    for (const item of items) byId.set(item.id, item);
    cachedMemoryItems = [...byId.values()];
  }
  return {
    items,
    global_rev: res?.global_rev ?? 0,
    rules_tokens_est: res?.rules_tokens_est ?? 0,
    rules_over_budget: Boolean(res?.rules_over_budget),
  };
}

export async function v2MemoryUpsert(params: MemoryUpsertParams): Promise<MemoryItem> {
  await ensureBootstrapped();
  const item = await transport.call("memory.upsert", params);
  const idx = cachedMemoryItems.findIndex((m) => m.id === item.id);
  cachedMemoryItems =
    idx === -1
      ? [item, ...cachedMemoryItems]
      : cachedMemoryItems.map((m, i) => (i === idx ? item : m));
  emitPush("structural");
  return item;
}

export async function v2MemoryDelete(id: string): Promise<MemoryDeleteResult> {
  await ensureBootstrapped();
  const res = await transport.call("memory.delete", { id });
  cachedMemoryItems = cachedMemoryItems.filter((m) => m.id !== id);
  emitPush("structural");
  return res;
}

export async function v2MemoryUndo(id: string): Promise<MemoryUndoResult> {
  await ensureBootstrapped();
  const res = await transport.call("memory.undo", { id });
  const idx = cachedMemoryItems.findIndex((m) => m.id === res.item.id);
  cachedMemoryItems =
    idx === -1
      ? [res.item, ...cachedMemoryItems]
      : cachedMemoryItems.map((m, i) => (i === idx ? res.item : m));
  emitPush("structural");
  return res;
}

export async function v2MemoryRevisions(memoryId: string): Promise<MemoryRevisionsResult> {
  await ensureBootstrapped();
  return transport.call("memory.revisions", { memory_id: memoryId });
}

export async function v2MemoryResolveSuggestion(
  params: MemoryResolveSuggestionParams,
): Promise<MemoryItem> {
  await ensureBootstrapped();
  const item = await transport.call("memory.resolve_suggestion", params);
  if (item.state === "archived") {
    cachedMemoryItems = cachedMemoryItems.filter((m) => m.id !== item.id);
  } else {
    const idx = cachedMemoryItems.findIndex((m) => m.id === item.id);
    cachedMemoryItems =
      idx === -1
        ? [item, ...cachedMemoryItems]
        : cachedMemoryItems.map((m, i) => (i === idx ? item : m));
    if (params.replace_memory_id) {
      cachedMemoryItems = cachedMemoryItems.filter((m) => m.id !== params.replace_memory_id);
    }
  }
  emitPush("structural");
  return item;
}

export async function v2MemoryPreviewInjection(
  params: MemoryPreviewInjectionParams,
): Promise<MemoryPreviewInjectionResult> {
  await ensureBootstrapped();
  return transport.call("memory.preview_injection", params);
}

export async function v2MemoryImportScan(
  params: MemoryImportScanParams = {},
): Promise<MemoryImportScanResult> {
  await ensureBootstrapped();
  return transport.call("memory.import_scan", params);
}

export async function v2MemoryImportApply(
  params: MemoryImportApplyParams,
): Promise<MemoryImportApplyResult> {
  await ensureBootstrapped();
  const res = await transport.call("memory.import_apply", params);
  const byId = new Map(cachedMemoryItems.map((m) => [m.id, m]));
  for (const item of res.imported) byId.set(item.id, item);
  cachedMemoryItems = [...byId.values()];
  emitPush("structural");
  return res;
}

export async function v2MemoryExportToCli(
  params: MemoryExportToCliParams,
): Promise<MemoryExportToCliResult> {
  await ensureBootstrapped();
  return transport.call("memory.export_to_cli", params);
}

export async function v2MemorySettingsGet(): Promise<MemoryAutoSettings> {
  await ensureBootstrapped();
  return transport.call("memory.settings_get", {});
}

export async function v2MemorySettingsSet(
  settings: MemoryAutoSettings,
): Promise<MemoryAutoSettings> {
  await ensureBootstrapped();
  const updated = await transport.call("memory.settings_set", settings);
  emitPush("structural");
  return updated;
}

export async function v2ThreadRollbackPreview(
  params: ThreadRollbackParams,
): Promise<ThreadRollbackPreviewResult> {
  await ensureBootstrapped();
  return transport.call("thread.rollback_preview", params);
}

export async function v2ThreadRollback(
  threadId: string,
  targetRunId: string,
  mode: RollbackMode,
): Promise<ThreadRollbackResult> {
  await ensureBootstrapped();
  const res = await transport.call("thread.rollback", {
    thread_id: threadId,
    target_run_id: targetRunId,
    mode,
  });
  if (res.thread_id !== threadId || res.mode !== mode || !Array.isArray(res.irreversible_side_effects)) {
    throw new Error(tr("回执不完整或与所选操作不符。", "The receipt is incomplete or doesn’t match your selection."));
  }
  if (mode === "code_and_chat") {
    const existingRuns = runsByThread.get(threadId) ?? [];
    const target = existingRuns.find((r) => r.id === targetRunId);
    const cutoffCreatedAt = target?.created_at ?? 0;
    rolledBackCutoffByThread.set(threadId, { targetRunId, cutoffCreatedAt });
    for (const r of existingRuns) {
      if (r.id === targetRunId || (cutoffCreatedAt > 0 && r.created_at >= cutoffCreatedAt)) {
        streamByRun.delete(r.id);
        for (const n of v2RunNodesForRun(r.id)) {
          streamByNode.delete(n.id);
        }
      }
    }
  } else if (mode === "fork_thread" && res.forked_thread_id) {
    sessionNum(res.forked_thread_id);
  }
  emitPush("structural");
  return res;
}

export async function v2ThreadQueueMessage(
  threadId: string,
  prompt: string,
  agents: AgentSelection[] = [],
  userInput?: string,
  drawing?: DrawingOptions,
): Promise<QueuedThreadMessage> {
  await ensureBootstrapped();
  const res = await transport.call("thread.queue_message", {
    thread_id: threadId,
    user_input: userInput,
    ...(drawing && agents.length === 1 && agents[0].agent_id === "codex"
      ? { board_enabled: true, drawing } : {}),
    prompt,
    agents,
  });
  emitPush("structural");
  return res;
}

export async function v2ThreadQueueUpdate(
  params: ThreadQueueUpdateParams,
): Promise<QueuedThreadMessage> {
  await ensureBootstrapped();
  const res = await transport.call("thread.queue_update", params);
  emitPush("structural");
  return res;
}

export async function v2ThreadQueueDelete(id: string): Promise<ThreadQueueDeleteResult> {
  await ensureBootstrapped();
  const res = await transport.call("thread.queue_delete", { id });
  emitPush("structural");
  return res;
}

export async function v2RunSteer(runId: string, text: string): Promise<RunSteerResult> {
  await ensureBootstrapped();
  const res = await transport.call("run.steer", { run_id: runId, text });
  emitPush("structural");
  return res;
}

export function v2LatestRun(runId: string): Run | undefined {
  return latestRuns.get(runId);
}

// Inbox activity may point to a thread that has never been selected in this window.
export async function v2CheckInterruption(threadId: string, runId: string): Promise<void> {
  await ensureBootstrapped();
  const snap = await transport.call("thread.get", { thread_id: threadId });
  const run = snap.runs.find((r) => r.id === runId && r.thread_id === threadId);
  if (run) rememberRun(run);
  else {
    for (const item of attentionItemsById.values()) {
      if (item.kind === "run_interrupted" && item.run_id === runId && item.thread_id === threadId) {
        missingInterruptionIds.add(item.id);
      }
    }
  }
  emitPush("structural");
}

export async function v2RunResume(runId: string): Promise<RunStartResult> {
  await ensureBootstrapped();
  const result = await transport.call("run.resume", { run_id: runId });
  rememberRun(result.run);
  nodesByRunCache.set(runId, result.nodes.map(rememberNode));
  emitPush("structural");
  return result;
}

export async function v2RunStart(params: RunStartParams): Promise<RunStartResult> {
  await ensureBootstrapped();
  const res = await transport.call("run.start", params);
  turnNum(res.run.id);
  sessionNum(res.run.thread_id);
  emitPush("structural");
  return res;
}

export async function v2DiscussionGet(roomId: string): Promise<DiscussionDetailResult> {
  await ensureBootstrapped();
  const res = await transport.call("discussion.get", { room_id: roomId });
  discussionsById.set(res.room.id, res.room);
  roomMessagesByRoom.set(res.room.id, res.messages);
  return res;
}

export async function v2DiscussionInterject(
  params: DiscussionInterjectParams,
): Promise<RoomMessage> {
  await ensureBootstrapped();
  const msg = await transport.call("discussion.interject", params);
  const prev = roomMessagesByRoom.get(params.room_id) ?? [];
  if (!prev.some((m) => m.id === msg.id)) {
    roomMessagesByRoom.set(params.room_id, [...prev, msg]);
  }
  emitPush("structural");
  return msg;
}

export async function v2DiscussionConverge(
  params: DiscussionConvergeParams,
): Promise<DiscussionRoom> {
  await ensureBootstrapped();
  const room = await transport.call("discussion.converge", params);
  discussionsById.set(room.id, room);
  emitPush("structural");
  return room;
}

export async function v2DiscussionDecideTradeoff(
  params: DiscussionDecideTradeoffParams,
): Promise<DiscussionRoom> {
  await ensureBootstrapped();
  const room = await transport.call("discussion.decide_tradeoff", params);
  discussionsById.set(room.id, room);
  emitPush("structural");
  return room;
}

export async function v2DiscussionAddParticipant(
  params: DiscussionAddParticipantParams,
): Promise<DiscussionRoom> {
  await ensureBootstrapped();
  const room = await transport.call("discussion.add_participant", params);
  discussionsById.set(room.id, room);
  emitPush("structural");
  return room;
}

export async function v2RunEscalateCompare(
  params: RunEscalateCompareParams,
): Promise<RunStartResult> {
  await ensureBootstrapped();
  const res = await transport.call("run.escalate_compare", params);
  turnNum(res.run.id);
  emitPush("structural");
  return res;
}

export async function v2RunReverifyCompare(
  params: RunReverifyCompareParams,
): Promise<WorktreeLeaseRecord> {
  await ensureBootstrapped();
  const res = await transport.call("run.reverify_compare", params);
  emitPush("structural");
  return res;
}

export async function v2RunDiscardCompare(
  params: RunDiscardCompareParams,
): Promise<RunDiscardCompareResult> {
  await ensureBootstrapped();
  const res = await transport.call("run.discard_compare", params);
  emitPush("structural");
  return res;
}

export async function v2RunFuse(params: RunFuseParams): Promise<RunFuseResult> {
  await ensureBootstrapped();
  const res = await transport.call("run.fuse", params);
  emitPush("structural");
  return res;
}

export async function v2RunCrossDiscuss(
  params: RunCrossDiscussParams,
): Promise<RunStartResult> {
  await ensureBootstrapped();
  const res = await transport.call("run.cross_discuss", params);
  turnNum(res.run.id);
  emitPush("structural");
  return res;
}

export async function v2MergeSettings(workspace_id: string, enabled?: boolean) {
  await ensureBootstrapped();
  return transport.call("patch.merge_settings", { workspace_id, enabled });
}

export async function v2ApplyPatch(patch_id: string, hunk_ids?: string[]) {
  await ensureBootstrapped();
  const patch = hunk_ids
    ? await transport.call("patch.apply_hunks", { patch_id, hunk_ids })
    : await transport.call("patch.apply", { patch_id });
  emitPush("structural");
  return patch;
}

export async function v2ForceMerge({ patch_id, token, hunk_ids, adopt_candidate }: MergeFailure) {
  await ensureBootstrapped();
  const patch = await transport.call("patch.force_merge", { patch_id, token, hunk_ids, adopt_candidate });
  emitPush("structural");
  return patch;
}

export async function v2RepairMerge({ patch_id, token, hunk_ids }: MergeFailure, agent: AgentSelection) {
  await ensureBootstrapped();
  const result = await transport.call("patch.repair_merge", {
    patch_id, token, hunk_ids, agent: { ...agent, agent_id: daemonAgentId(agent.agent_id) },
  });
  turnNum(result.run.id);
  emitPush("structural");
  return result;
}

export async function v2PatchDiff(patchId: string): Promise<PatchGetDiffResult> {
  await ensureBootstrapped();
  return transport.call("patch.get_diff", { patch_id: patchId });
}

export async function v2WorkflowResumeFromNode(
  params: WorkflowResumeParams,
): Promise<RunStartResult> {
  await ensureBootstrapped();
  const res = await transport.call("workflow.resume_from_node", params);
  emitPush("structural");
  return res;
}

export function v2RunActivitiesForRun(runId: string): RunActivityEvent[] {
  return activitiesByRun.get(runId) ?? [];
}

export function v2DiscussionsForThread(threadId: string): DiscussionRoom[] {
  return discussionsByThread.get(threadId) ?? [];
}

export function v2DiscussionById(roomId: string): DiscussionRoom | undefined {
  return discussionsById.get(roomId);
}

export function v2DiscussionForRun(threadId: string, runId: string): DiscussionRoom | undefined {
  return (discussionsByThread.get(threadId) ?? []).find((r) => r.run_id === runId);
}

export function v2RoomMessages(roomId: string): RoomMessage[] {
  return roomMessagesByRoom.get(roomId) ?? [];
}

export function v2WorktreeLeasesForThread(threadId: string): WorktreeLeaseRecord[] {
  return leasesByThread.get(threadId) ?? [];
}

export function v2WorktreeLeasesForRun(runId: string): WorktreeLeaseRecord[] {
  return leasesByRun.get(runId) ?? [];
}

export function v2NodeArtifactsForRun(runId: string): NodeArtifact[] {
  return artifactsByRun.get(runId) ?? [];
}

export function v2QueuedMessagesForThread(threadId: string): QueuedThreadMessage[] {
  return queuedMessagesByThread.get(threadId) ?? [];
}

export function v2LatestLedgerForThread(threadId: string): ThreadLedger | undefined {
  return ledgerByThread.get(threadId);
}

export function v2RunsForThread(threadId: string): Run[] {
  return runsByThread.get(threadId) ?? [];
}

export function v2RunNodesForRun(runId: string): RunNode[] {
  return nodesByRunCache.get(runId) ?? [];
}

export function v2PatchesForRun(runId: string): Patch[] {
  return cachedPatchesByRun.get(runId) ?? [];
}

export function v2AutoSavedMemories(): MemoryItem[] {
  return [...autoSavedMemories];
}

export function v2DismissAutoSavedMemory(memoryId: string): void {
  const idx = autoSavedMemories.findIndex((e) => e.id === memoryId);
  if (idx >= 0) {
    autoSavedMemories.splice(idx, 1);
    emitPush("structural");
  }
}

function cacheLedgerRead(threadId: string, before: ThreadLedger | undefined, result?: ThreadLedger | null): void {
  // A push or a new snapshot may win the race. Rollback can legitimately lower the rev or clear it.
  if (ledgerByThread.get(threadId) !== before) return;
  if (result === null) ledgerByThread.delete(threadId);
  else if (result?.thread_id === threadId) ledgerByThread.set(threadId, result);
}

export async function v2ThreadLedgerGet(
  threadId: string,
  rev?: number,
): Promise<ThreadLedgerGetResult> {
  await ensureBootstrapped();
  const before = ledgerByThread.get(threadId);
  const res = await transport.call("thread.ledger_get", { thread_id: threadId, rev });
  if (rev === undefined) cacheLedgerRead(threadId, before, res.ledger);
  return res;
}

export async function v2WorkflowPlanFromPrompt(
  params: WorkflowPlanParams,
): Promise<LivingPlanDraft> {
  await ensureBootstrapped();
  return transport.call("workflow.plan_from_prompt", params);
}

export async function v2MemoryRunDreaming(workspaceId?: string): Promise<DreamingReport> {
  await ensureBootstrapped();
  const report = await transport.call("memory.run_dreaming", {
    workspace_id: workspaceId,
  });
  emitPush("structural");
  return report;
}

export async function v2IntentAnalyze(
  params: IntentAnalyzeParams,
): Promise<IntentAnalyzeResult> {
  await ensureBootstrapped();
  return transport.call("intent.analyze", params);
}

export async function v2ThreadQueueReorder(
  threadId: string,
  orderedIds: string[],
): Promise<ThreadQueueReorderResult> {
  await ensureBootstrapped();
  const res = await transport.call("thread.queue_reorder", {
    thread_id: threadId,
    ordered_ids: orderedIds,
  });
  queuedMessagesByThread.set(threadId, res.items);
  emitPush("structural");
  return res;
}

export async function v2ThreadContextReceipt(
  threadId: string,
  runId?: string | null,
): Promise<ContextReceiptDetail | null> {
  await ensureBootstrapped();
  const res: ThreadContextReceiptResult = await transport.call("thread.context_receipt", {
    thread_id: threadId,
    run_id: runId ?? null,
  });
  return res.receipt ?? null;
}

export async function v2ThreadSummarizeContinue(
  params: ThreadSummarizeContinueParams,
): Promise<ThreadSummarizeContinueResult> {
  await ensureBootstrapped();
  const res = await transport.call("thread.summarize_continue", params);
  emitPush("structural");
  return res;
}

export async function v2RunCompareJudge(sourceRunId: string): Promise<CompareJudgeResult> {
  await ensureBootstrapped();
  return transport.call("run.compare_judge", { source_run_id: sourceRunId });
}

export async function v2PatchWalkthrough(
  params: PatchWalkthroughParams,
): Promise<PatchWalkthroughResult> {
  await ensureBootstrapped();
  return transport.call("patch.walkthrough", params);
}

export async function v2PatchQuickReview(
  params: PatchQuickReviewParams,
): Promise<QuickReviewResult> {
  await ensureBootstrapped();
  return transport.call("patch.quick_review", params);
}

export async function v2GitTurnDiff(params: GitTurnDiffParams): Promise<GitTurnDiffResult> {
  await ensureBootstrapped();
  return transport.call("git.turn_diff", params);
}

export async function v2WorktreeSpotlightStatus(workspaceId: string): Promise<SpotlightStatus> {
  await ensureBootstrapped();
  const st = await transport.call("worktree.spotlight_status", { workspace_id: workspaceId });
  spotlightByWorkspace.set(st.workspace_id, st);
  return st;
}

export async function v2WorktreeSpotlightEnable(
  params: WorktreeSpotlightEnableParams,
): Promise<SpotlightStatus> {
  await ensureBootstrapped();
  const st = await transport.call("worktree.spotlight_enable", params);
  spotlightByWorkspace.set(st.workspace_id, st);
  emitPush("structural");
  return st;
}

export async function v2WorktreeSpotlightDisable(workspaceId: string): Promise<SpotlightStatus> {
  await ensureBootstrapped();
  const st = await transport.call("worktree.spotlight_disable", { workspace_id: workspaceId });
  spotlightByWorkspace.set(st.workspace_id, st);
  emitPush("structural");
  return st;
}

export async function v2CustomAcpList(): Promise<CustomAcpHarnessSpec[]> {
  await ensureBootstrapped();
  const res: CustomAcpListResult = await transport.call("agent.custom_acp_list", {});
  return res.harnesses;
}

export async function v2CustomAcpUpsert(
  params: CustomAcpUpsertParams,
): Promise<CustomAcpHarnessSpec> {
  await ensureBootstrapped();
  const saved = await transport.call("agent.custom_acp_upsert", params);
  emitPush("structural");
  return saved;
}

export async function v2CustomAcpDelete(id: string): Promise<CustomAcpDeleteResult> {
  await ensureBootstrapped();
  const res = await transport.call("agent.custom_acp_delete", { id });
  emitPush("structural");
  return res;
}

// ---------------------------------------------------------------------------
// Wave 3 Governance, Sub-Agent Delegation, Resilient DAG & Budget Guardrails
// ---------------------------------------------------------------------------

export function v2SubrunsForThread(threadId: string): SubRunDelegateRecord[] {
  return subrunsByThread.get(threadId) ?? [];
}

export function v2SessionGoalForThread(threadId: string): SessionGoalConfig | null {
  return goalByThread.get(threadId) ?? null;
}

export function v2CachedResourceGuard(): ResourceGuardSnapshot | null {
  return cachedResourceGuard;
}

export function v2CachedRateLimitHolds(): RateLimitHold[] {
  return cachedRateLimitHolds;
}

export function onV2ResourceUpdate(listener: (snap: ResourceGuardSnapshot) => void): () => void {
  ensureSubscribed();
  resourceListeners.add(listener);
  return () => {
    resourceListeners.delete(listener);
  };
}

export async function v2RunSubruns(params: RunSubrunsParams): Promise<SubRunDelegateRecord[]> {
  await ensureBootstrapped();
  const res = await transport.call("run.subruns", params);
  if (params.thread_id) {
    subrunsByThread.set(params.thread_id, res.subruns);
  }
  return res.subruns;
}

export async function v2RunSubrunSteer(
  params: RunSubrunSteerParams,
): Promise<RunSubrunSteerResult> {
  await ensureBootstrapped();
  const res = await transport.call("run.subrun_steer", params);
  emitPush("structural");
  return res;
}

export async function v2RunSubrunCancel(
  params: RunSubrunCancelParams,
): Promise<RunSubrunCancelResult> {
  await ensureBootstrapped();
  const res = await transport.call("run.subrun_cancel", params);
  for (const [tid, list] of subrunsByThread.entries()) {
    if (list.some((s) => s.id === params.subrun_id)) {
      subrunsByThread.set(
        tid,
        list.map((s) => (s.id === params.subrun_id ? { ...s, status: "cancelled" } : s)),
      );
    }
  }
  emitPush("structural");
  return res;
}

export async function v2ThreadGoalSet(params: ThreadGoalSetParams): Promise<SessionGoalConfig> {
  await ensureBootstrapped();
  const goal = await transport.call("thread.goal_set", params);
  goalByThread.set(goal.thread_id, goal);
  emitPush("structural");
  return goal;
}

export async function v2ThreadGoalGet(threadId: string): Promise<SessionGoalConfig | null> {
  await ensureBootstrapped();
  const res = await transport.call("thread.goal_get", { thread_id: threadId });
  const goal = res.goal ?? null;
  goalByThread.set(threadId, goal);
  return goal;
}

export async function v2ThreadGoalStop(threadId: string): Promise<ThreadGoalStopResult> {
  await ensureBootstrapped();
  const res = await transport.call("thread.goal_stop", { thread_id: threadId });
  const cur = goalByThread.get(threadId);
  if (cur && res.stopped) {
    goalByThread.set(threadId, { ...cur, status: "cancelled" });
  }
  emitPush("structural");
  return res;
}

export async function v2RunDagRework(params: RunDagReworkParams): Promise<RunStartResult> {
  await ensureBootstrapped();
  const res = await transport.call("run.dag_rework", params);
  emitPush("structural");
  return res;
}

export async function v2RunDagBorrow(params: RunDagBorrowParams): Promise<RunDagBorrowResult> {
  await ensureBootstrapped();
  const res = await transport.call("run.dag_borrow", params);
  emitPush("structural");
  return res;
}

export async function v2RunDagResumeAfterChat(
  params: RunDagResumeAfterChatParams,
): Promise<RunStartResult> {
  await ensureBootstrapped();
  const res = await transport.call("run.dag_resume_after_chat", params);
  emitPush("structural");
  return res;
}

export async function v2RunPlanCommentAdd(
  params: RunPlanCommentAddParams,
): Promise<PlanInlineComment> {
  await ensureBootstrapped();
  const res = await transport.call("run.plan_comment_add", params);
  emitPush("structural");
  return res;
}

export async function v2RunPlanCommentsList(
  params: RunPlanCommentsListParams,
): Promise<PlanInlineComment[]> {
  await ensureBootstrapped();
  const res = await transport.call("run.plan_comments_list", params);
  return res.comments;
}

export async function v2WorkflowRpiTemplate(
  task?: string | null,
): Promise<WorkflowRpiTemplateResult> {
  await ensureBootstrapped();
  return transport.call("workflow.rpi_template", { prompt: (task || "").trim() || "Research, plan, and implement" });
}

export async function v2WorkflowList(): Promise<WorkflowRecord[]> {
  await ensureBootstrapped();
  const res = await transport.call("workflow.list", {});
  return res.workflows;
}

export async function v2WorkflowTemplates(
  workspaceId?: string | null,
): Promise<WorkflowTemplate[]> {
  await ensureBootstrapped();
  const res = await transport.call("workflow.templates", {
    workspace_id: workspaceId ?? undefined,
  });
  return res.templates;
}

export async function v2WorkflowSave(params: WorkflowSaveParams): Promise<WorkflowRecord> {
  await ensureBootstrapped();
  const rec = await transport.call("workflow.save", params);
  emitPush("structural");
  return rec;
}

export async function v2WorkflowDelete(id: string): Promise<WorkflowDeleteResult> {
  await ensureBootstrapped();
  const res = await transport.call("workflow.delete", { workflow_id: id });
  emitPush("structural");
  return res;
}

export async function v2WorkflowValidate(
  yamlSource: string,
  workspaceId?: string | null,
): Promise<WorkflowValidateResult> {
  await ensureBootstrapped();
  return transport.call("workflow.validate", {
    yaml_source: yamlSource,
    workspace_id: workspaceId ?? activeWorkspaceId ?? undefined,
  });
}

export async function v2BudgetSummary(): Promise<BudgetSummary> {
  await ensureBootstrapped();
  const sum = await transport.call("orchestration.budget_summary", {});
  cachedBudgetIncidents = sum.active_incidents;
  return sum;
}

export async function v2BudgetUpsert(params: BudgetUpsertParams): Promise<BudgetPolicy> {
  await ensureBootstrapped();
  const pol = await transport.call("orchestration.budget_upsert", params);
  emitPush("structural");
  return pol;
}

export async function v2BudgetDelete(id: string): Promise<BudgetDeleteResult> {
  await ensureBootstrapped();
  const res = await transport.call("orchestration.budget_delete", { id });
  emitPush("structural");
  return res;
}

export async function v2BudgetOverride(
  params: BudgetOverrideParams,
): Promise<BudgetOverrideResult> {
  await ensureBootstrapped();
  const res = await transport.call("orchestration.budget_override", params);
  cachedBudgetIncidents = res.summary.active_incidents;
  emitPush("structural");
  return res;
}

export async function v2ResourceStatus(): Promise<ResourceGuardSnapshot> {
  await ensureBootstrapped();
  const before = cachedResourceGuard;
  const snap = await transport.call("orchestration.resource_status", {});
  // A push or a completed edit can supersede a read in flight.
  if (cachedResourceGuard && cachedResourceGuard !== before) return cachedResourceGuard;
  cachedResourceGuard = snap;
  cachedRateLimitHolds = snap.active_holds;
  return snap;
}

export async function v2SetConcurrencyLimits(limits: ConcurrencyLimits): Promise<ResourceGuardSnapshot> {
  await ensureBootstrapped();
  const snap = await transport.call("orchestration.set_concurrency_limits", limits);
  cachedResourceGuard = snap;
  cachedRateLimitHolds = snap.active_holds;
  return snap;
}

export async function v2RateLimitHolds(): Promise<RateLimitHold[]> {
  await ensureBootstrapped();
  const res = await transport.call("orchestration.rate_limit_holds", {});
  cachedRateLimitHolds = res.holds;
  return res.holds;
}

export async function v2Doctor(params: DoctorParams = {}): Promise<DoctorReport> {
  await ensureBootstrapped();
  return transport.call("orchestration.doctor", params);
}

export async function v2McpApproveQuarantine(
  params: McpApproveQuarantineParams,
): Promise<McpServerView> {
  await ensureBootstrapped();
  const srv = await transport.call("mcp.approve_quarantine", params);
  emitPush("structural");
  return srv;
}

export async function v2McpSurfacePolicyGet(): Promise<McpSurfacePolicy> {
  await ensureBootstrapped();
  return transport.call("mcp.surface_policy_get", {});
}

export async function v2McpSurfacePolicySet(
  params: McpSurfacePolicySetParams,
): Promise<McpSurfacePolicy> {
  await ensureBootstrapped();
  const pol = await transport.call("mcp.surface_policy_set", params);
  emitPush("structural");
  return pol;
}

export async function v2McpDiscoveryConfigGet(): Promise<McpDiscoveryConfig> {
  await ensureBootstrapped();
  return transport.call("mcp.discovery_config_get", {});
}

export async function v2McpDiscoveryConfigSet(
  params: McpDiscoveryConfigSetParams,
): Promise<McpDiscoveryConfig> {
  await ensureBootstrapped();
  const cfg = await transport.call("mcp.discovery_config_set", params);
  emitPush("structural");
  return cfg;
}

export async function v2PolicyList(params: PolicyListParams = {}): Promise<PolicyListResult> {
  await ensureBootstrapped();
  return transport.call("policy.list", params);
}

export async function v2PolicyUpsert(params: PolicyUpsertParams): Promise<PolicyRule> {
  await ensureBootstrapped();
  const rule = await transport.call("policy.upsert", params);
  emitPush("structural");
  return rule;
}

export async function v2PolicyDelete(params: PolicyDeleteParams): Promise<PolicyDeleteResult> {
  await ensureBootstrapped();
  const res = await transport.call("policy.delete", params);
  emitPush("structural");
  return res;
}

export async function v2PolicyListSessionGrants(
  params: PolicyListSessionGrantsParams,
): Promise<PolicyRule[]> {
  await ensureBootstrapped();
  const res = await transport.call("policy.list_session_grants", params);
  return res.rules;
}

export async function v2PolicyRevoke(params: PolicyRevokeParams): Promise<PolicyDeleteResult> {
  await ensureBootstrapped();
  const res = await transport.call("policy.revoke", params);
  emitPush("structural");
  return res;
}

export async function v2PolicySetWorkflowStrict(
  params: PolicyWorkflowStrictParams,
): Promise<PolicyWorkflowStrictResult> {
  await ensureBootstrapped();
  const res = await transport.call("policy.set_workflow_strict", params);
  emitPush("structural");
  return res;
}

export type { ClaudeNativeMemoryMode, ExitPlanAction };
