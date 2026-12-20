// Six focused domain stores provided via NSH built-in `context()`.
// Replaces v0.21's monolithic client store with explicit boundaries.

import { cleanup, colorScheme, context, type JSX, setColorScheme, signal } from "nsh";
import { toast } from "nsh-longbridge";
import {
  type AgentInfo,
  type AgentSelection,
  type AttentionItem,
  type DaemonStatus,
  type EntityReference,
  type ExternalEditor,
  type FilePatchPick,
  type ForgeKind,
  type FuseStrategy,
  type GitStatusSummary,
  type HandoffReceipt,
  type IsolationMode,
  type Message,
  type MessageSearchHit,
  type Patch,
  type PatchGetDiffResult,
  PROTOCOL_VERSION,
  type Project,
  type PushEvent,
  type RuleCategory,
  type RuleMemory,
  type RuleScope,
  type Run,
  type RunNode,
  type RunShape,
  type SetupAction,
  type SetupEvent,
  type SnapshotSummary,
  type TerminalBlock,
  type Thread,
  type WorkflowDef,
  type WorkflowTemplate,
  type WorkflowValidation,
  type Workspace,
  type WorkspaceMode,
} from "../generated/protocol.ts";
import { errorMessage, t } from "../i18n/index.ts";
import {
  createDefaultTransport,
  DaemonRpcError,
  type DaemonTransport,
} from "../transport/daemon.ts";
import {
  addEntityReference,
  createInitialComposerState,
  deriveRunShape,
  type MultiAgentMode,
  removeEntityReference,
  toggleAgentSelection,
  updateAgentModel,
  updateAgentReasoningEffort,
} from "./composerLogic.ts";
import { PushEventBatcher } from "./deltaBatcher.ts";
import { applyPushEvent, createEmptyRuntimeView } from "./pushReducer.ts";

export type AppPage = "threads" | "approvals" | "rules" | "settings";
export type RightPaneTab = "patch" | "dag" | "compare" | "discuss" | "git";
export type AppearanceSetting = "system" | "light" | "dark";

// ---------------------------------------------------------------------------
// 1. ConnectionStore — legatod health, handshake, Magpie setup & agents
// ---------------------------------------------------------------------------

export interface ConnectionStore {
  state: () => "connecting" | "connected" | "disconnected";
  status: () => DaemonStatus | null;
  agents: () => AgentInfo[];
  setupEventsFor: (agentId: string) => SetupEvent[];
  appearance: () => AppearanceSetting;
  defaultIsolation: () => IsolationMode;
  setAppearance: (next: AppearanceSetting) => void;
  toggleAppearance: () => void;
  setDefaultIsolation: (next: IsolationMode) => void;
  reconnect: () => Promise<void>;
  probeAgents: () => Promise<void>;
  startAgentSetup: (agentId: string, action: SetupAction) => Promise<void>;
  shutdownForUpgrade: () => Promise<void>;
}

// ---------------------------------------------------------------------------
// 2. WorkspaceStore — workspaces, projects, files, Rules & Memory, mode
// ---------------------------------------------------------------------------

export interface WorkspaceStore {
  workspaces: () => Workspace[];
  projects: () => Project[];
  activeWorkspaceId: () => string | null;
  activeWorkspace: () => Workspace | null;
  mode: () => WorkspaceMode;
  page: () => AppPage;
  sidebarOpen: () => boolean;
  toggleSidebar: () => void;
  searchOpen: () => boolean;
  setSearchOpen: (open: boolean) => void;
  toggleSearch: () => void;
  rules: () => RuleMemory[];
  setPage: (page: AppPage) => void;
  setMode: (mode: WorkspaceMode) => void;
  selectWorkspace: (workspaceId: string) => Promise<void>;
  createWorkspaceFromPicker: () => Promise<void>;
  listFiles: (query?: string) => Promise<string[]>;
  refreshRules: () => Promise<void>;
  upsertRule: (params: {
    scope: RuleScope;
    scopeId?: string;
    category: RuleCategory;
    title: string;
    contentMd: string;
    pinned?: boolean;
  }) => Promise<void>;
  deleteRule: (ruleId: string) => Promise<void>;
  terminalOpen: () => boolean;
  toggleTerminal: () => void;
  terminalBlocks: () => TerminalBlock[];
  terminalBuffers: () => Record<string, string>;
  runTerminalCommand: (command: string) => Promise<void>;
  troubleshootTerminalBlock: (blockId: string) => Promise<void>;
}

// ---------------------------------------------------------------------------
// 3. ThreadStore — threads, messages, runs, nodes, patches, handoffs, snapshots
// ---------------------------------------------------------------------------

export interface ThreadStore {
  threads: () => Thread[];
  activeThreadId: () => string | null;
  activeThread: () => Thread | null;
  messages: () => Message[];
  runs: () => Run[];
  nodes: () => RunNode[];
  patches: () => Patch[];
  snapshots: () => SnapshotSummary[];
  handoffsByRun: () => Record<string, HandoffReceipt>;
  streamingBuffers: () => Record<string, string>;
  searchQuery: () => string;
  searchHits: () => MessageSearchHit[];
  setSearchQuery: (query: string) => Promise<void>;
  selectThread: (threadId: string) => Promise<void>;
  startFreshThread: () => void;
  createThread: (title?: string, placeholder?: boolean) => Promise<Thread | null>;
  cancelRun: (runId: string) => Promise<void>;
  restoreSnapshot: (snapshotId: string) => Promise<void>;
}

// ---------------------------------------------------------------------------
// 4. ComposerStore — click-first agent/model/effort, 4 shapes, safe @ chips
// ---------------------------------------------------------------------------

export interface ComposerStore {
  text: () => string;
  setText: (value: string) => void;
  selectedAgents: () => AgentSelection[];
  references: () => EntityReference[];
  multiMode: () => MultiAgentMode;
  setMultiMode: (mode: MultiAgentMode) => void;
  dagEnabled: () => boolean;
  setDagEnabled: (enabled: boolean) => void;
  workflowYaml: () => string;
  setWorkflowYaml: (yaml: string) => void;
  shape: () => RunShape;
  submitting: () => boolean;
  toggleAgent: (agent: AgentInfo) => void;
  selectSingleAgent: (agent: AgentInfo) => void;
  setAgentModel: (agentId: string, model: string) => void;
  setAgentReasoningEffort: (agentId: string, effort: string) => void;
  setAgentRoleTag: (agentId: string, roleTag: string) => void;
  addReference: (ref: EntityReference) => void;
  removeReference: (kind: EntityReference["kind"], id: string) => void;
  submit: () => Promise<void>;
  startCrossDiscuss: (sourceRunId: string, focusPrompt?: string) => Promise<void>;
  inviteAgentToRun: (sourceRunId: string, agent: AgentInfo) => Promise<void>;
  fuseRun: (params: {
    sourceRunId: string;
    strategy: FuseStrategy;
    adoptPatchId?: string;
    filePicks?: FilePatchPick[];
    synthesizer?: AgentSelection;
    instructions?: string;
    applyImmediately?: boolean;
  }) => Promise<void>;
  promoteRunToDecision: (runId: string, title: string) => Promise<void>;
}

// ---------------------------------------------------------------------------
// 5. RightPaneStore — Patch & Verify / DAG Canvas <-> YAML / Compare / Discuss
// ---------------------------------------------------------------------------

export interface RightPaneStore {
  open: () => boolean;
  setOpen: (open: boolean) => void;
  toggle: () => void;
  tab: () => RightPaneTab;
  setTab: (tab: RightPaneTab) => void;
  openWithTab: (tab: RightPaneTab) => void;
  activePatchDetail: () => PatchGetDiffResult | null;
  openPatchDiff: (patchId: string) => Promise<void>;
  verifyPatch: (patchId: string, command: string) => Promise<void>;
  applyPatch: (patchId: string) => Promise<void>;
  applyPatchHunks: (patchId: string, hunkIds: string[]) => Promise<void>;
  revertPatch: (patchId: string) => Promise<void>;
  addPatchComment: (
    patchId: string,
    filePath: string,
    lineNumber: number,
    body: string,
  ) => Promise<void>;
  dispatchPatchFix: (
    patchId: string,
    instruction: string,
    agent: AgentSelection,
    commentId?: string,
  ) => Promise<void>;
  readWorkspaceFile: (relPath: string, worktreePath?: string | null) => Promise<string | null>;
  writeWorkspaceFile: (
    relPath: string,
    content: string,
    worktreePath?: string | null,
  ) => Promise<boolean>;
  openInExternalEditor: (
    editor: ExternalEditor,
    relPath?: string,
    worktreePath?: string | null,
    line?: number,
  ) => Promise<void>;
  validation: () => WorkflowValidation | null;
  parsedWorkflow: () => WorkflowDef | null;
  workflowTemplates: () => WorkflowTemplate[];
  validateYaml: (yaml: string) => Promise<void>;
  renderWorkflowYaml: (workflow: WorkflowDef) => Promise<void>;
  refreshWorkflowTemplates: () => Promise<void>;
  saveRepoWorkflow: (slug: string, yaml: string) => Promise<void>;
  gitStatus: () => GitStatusSummary | null;
  refreshGitStatus: () => Promise<void>;
  toggleGitStage: (path: string, stage: boolean) => Promise<void>;
  generateCommitMessage: () => Promise<string | null>;
  commitGit: (message: string) => Promise<boolean>;
  pushGit: () => Promise<void>;
  importForgeContext: (kind: ForgeKind, number: string) => Promise<void>;
}

// ---------------------------------------------------------------------------
// 6. ApprovalStore — unified 1-click inbox
// ---------------------------------------------------------------------------

export interface ApprovalStore {
  approvals: () => AttentionItem[];
  pendingCount: () => number;
  resolve: (
    itemId: string,
    approve: boolean,
    options?: { approveSimilarInThread?: boolean; comment?: string },
  ) => Promise<void>;
}

// ---------------------------------------------------------------------------
// Context instances (NSH built-in `context()`)
// ---------------------------------------------------------------------------

function missingProvider(name: string): never {
  throw new Error(`${name} must be read inside <AppProviders>`);
}

export const ConnectionCtx = context<ConnectionStore | null>(null);
export const WorkspaceCtx = context<WorkspaceStore | null>(null);
export const ThreadCtx = context<ThreadStore | null>(null);
export const ComposerCtx = context<ComposerStore | null>(null);
export const RightPaneCtx = context<RightPaneStore | null>(null);
export const ApprovalCtx = context<ApprovalStore | null>(null);

export const useConnection = (): ConnectionStore =>
  ConnectionCtx() ?? missingProvider("ConnectionStore");
export const useWorkspace = (): WorkspaceStore =>
  WorkspaceCtx() ?? missingProvider("WorkspaceStore");
export const useThreads = (): ThreadStore =>
  ThreadCtx() ?? missingProvider("ThreadStore");
export const useComposer = (): ComposerStore =>
  ComposerCtx() ?? missingProvider("ComposerStore");
export const useRightPane = (): RightPaneStore =>
  RightPaneCtx() ?? missingProvider("RightPaneStore");
export const useApprovals = (): ApprovalStore =>
  ApprovalCtx() ?? missingProvider("ApprovalStore");

function notifyError(err: unknown): void {
  if (err instanceof DaemonRpcError) {
    toast(errorMessage(err.rpcError.code), {
      kind: "error",
      description: err.rpcError.detail,
    });
    return;
  }
  toast(errorMessage("INTERNAL_ERROR"), {
    kind: "error",
    description: err instanceof Error ? err.message : String(err),
  });
}

export function AppProviders(props: {
  transport?: DaemonTransport;
  children?: JSX.Element;
}) {
  const transport = props.transport ?? createDefaultTransport();

  const view = signal(createEmptyRuntimeView());
  const connState = signal<"connecting" | "connected" | "disconnected">("connecting");
  const appearance = signal<AppearanceSetting>("system");
  const defaultIsolation = signal<IsolationMode>("direct_snapshot");

  const workspaces = signal<Workspace[]>([]);
  const projects = signal<Project[]>([]);
  const activeWorkspaceId = signal<string | null>(null);
  const mode = signal<WorkspaceMode>("calm");
  const page = signal<AppPage>("threads");
  const sidebarOpen = signal(true);
  const searchOpen = signal(false);
  const rules = signal<RuleMemory[]>([]);

  const snapshots = signal<SnapshotSummary[]>([]);
  const searchQuery = signal("");
  const searchHits = signal<MessageSearchHit[]>([]);

  const initialComposer = createInitialComposerState();
  const composerText = signal(initialComposer.text);
  const selectedAgents = signal<AgentSelection[]>(initialComposer.selectedAgents);
  const references = signal<EntityReference[]>([]);
  const multiMode = signal<MultiAgentMode>(initialComposer.multiMode);
  const dagEnabled = signal(initialComposer.dagEnabled);
  const workflowYaml = signal(initialComposer.workflowYaml);
  const submitting = signal(false);

  const rightOpen = signal(false);
  const rightTab = signal<RightPaneTab>("patch");
  const activePatchDetail = signal<PatchGetDiffResult | null>(null);
  const yamlValidation = signal<WorkflowValidation | null>(null);
  const parsedWorkflow = signal<WorkflowDef | null>(null);
  const workflowTemplates = signal<WorkflowTemplate[]>([]);
  const gitStatus = signal<GitStatusSummary | null>(null);
  const terminalOpen = signal(false);

  const batcher = new PushEventBatcher((events) => {
    let next = view();
    for (const push of events) {
      next = applyPushEvent(next, push);
    }
    view.set(next);
  }, 32);

  const handlePush = (_seq: number, push: PushEvent) => {
    batcher.enqueue(push);
  };

  async function loadThreadSnapshot(threadId: string): Promise<void> {
    const [snap, snapList] = await Promise.all([
      transport.call("thread.get", { thread_id: threadId }),
      transport.call("snapshot.list", { thread_id: threadId }),
    ]);
    snapshots.set(snapList.snapshots);
    view.set({
      ...view(),
      activeThreadId: snap.thread.id,
      messages: snap.messages,
      runs: snap.runs,
      nodes: snap.nodes,
      patches: snap.patches,
      streamingBuffers: {},
    });
    if (snap.patches.length > 0) {
      const detail = await transport.call("patch.get_diff", {
        patch_id: snap.patches[0].id,
      });
      activePatchDetail.set(detail);
    } else {
      activePatchDetail.set(null);
    }
  }

  async function refreshRules(): Promise<void> {
    const res = await transport.call("rule.list", {});
    rules.set(res.rules);
  }

  async function bootstrap(): Promise<void> {
    connState.set("connecting");
    try {
      const hello = await transport.call("daemon.hello", {
        client_name: "legato-ui",
        client_version: "2.0.0-alpha.1",
        protocol_version: PROTOCOL_VERSION,
      });
      const [wsRes, agentRes, attnRes, ruleRes] = await Promise.all([
        transport.call("workspace.list", {}),
        transport.call("agent.list", {}),
        transport.call("attention.list", { include_resolved: true }),
        transport.call("rule.list", {}),
      ]);

      let wsList = wsRes.workspaces;
      if (wsList.length === 0) {
        const created = await transport.call("workspace.create", {
          name: "Legato Studio",
          root_path: ".",
          mode: "calm",
          default_isolation: "direct_snapshot",
        });
        wsList = [created];
      }

      workspaces.set(wsList);
      projects.set(wsRes.projects);
      rules.set(ruleRes.rules);
      const firstWs = wsList[0];
      activeWorkspaceId.set(firstWs.id);
      mode.set(firstWs.mode);

      const threadRes = await transport.call("thread.list", {
        workspace_id: firstWs.id,
        include_archived: false,
      });

      view.set({
        ...view(),
        daemonStatus: hello.status,
        agents: agentRes.agents,
        attentionItems: attnRes.items,
        threads: threadRes.threads,
      });

      const preferred =
        agentRes.agents.find((a: AgentInfo) => a.availability === "ready") ??
        agentRes.agents.find((a: AgentInfo) => a.availability === "mock");
      if (preferred) {
        selectedAgents.set([
          { agent_id: preferred.id, model: preferred.default_model ?? undefined },
        ]);
      }

      // Only open an existing thread automatically if it already has runs/messages;
      // otherwise greet the user with the iconic Legato Studio blank canvas.
      if (threadRes.threads.length > 0) {
        const snap = await transport.call("thread.get", {
          thread_id: threadRes.threads[0].id,
        });
        if (snap.runs.length > 0 || snap.messages.length > 0) {
          await loadThreadSnapshot(threadRes.threads[0].id);
        }
      }
      connState.set("connected");
    } catch (err) {
      connState.set("disconnected");
      notifyError(err);
    }
  }

  const unsubscribe = transport.subscribe(handlePush);
  cleanup(() => {
    unsubscribe();
    batcher.dispose();
  });
  // Defer initial daemon bootstrap out of component render so signal writes
  // never trigger NSH's reactive write-during-render warning.
  void Promise.resolve().then(() => bootstrap());

  const connectionStore: ConnectionStore = {
    state: connState,
    status: () => view().daemonStatus,
    agents: () => view().agents,
    setupEventsFor: (agentId) => view().setupLogsByAgent[agentId] ?? [],
    appearance,
    defaultIsolation,
    setAppearance: (next) => {
      appearance.set(next);
      setColorScheme(next);
    },
    toggleAppearance: () => {
      const next: AppearanceSetting = colorScheme() === "dark" ? "light" : "dark";
      appearance.set(next);
      setColorScheme(next);
    },
    setDefaultIsolation: (next) => defaultIsolation.set(next),
    reconnect: bootstrap,
    probeAgents: async () => {
      try {
        const res = await transport.call("agent.probe", {});
        view.set({ ...view(), agents: res.agents });
      } catch (err) {
        notifyError(err);
      }
    },
    startAgentSetup: async (agentId, action) => {
      try {
        await transport.call("agent.setup", { agent_id: agentId, action });
      } catch (err) {
        notifyError(err);
      }
    },
    shutdownForUpgrade: async () => {
      try {
        await transport.call("daemon.shutdown_for_upgrade", {
          reason: "user_requested_upgrade",
          grace_period_ms: 2000,
        });
        connState.set("disconnected");
        toast(t("header.daemonDisconnected"), { kind: "info" });
      } catch (err) {
        notifyError(err);
      }
    },
  };

  const workspaceStore: WorkspaceStore = {
    workspaces,
    projects,
    activeWorkspaceId,
    activeWorkspace: () =>
      workspaces().find((w: Workspace) => w.id === activeWorkspaceId()) ?? null,
    mode,
    page,
    sidebarOpen,
    toggleSidebar: () => sidebarOpen.set(!sidebarOpen()),
    searchOpen,
    setSearchOpen: (open) => {
      searchOpen.set(open);
      if (!open) {
        searchQuery.set("");
        searchHits.set([]);
      }
    },
    toggleSearch: () => {
      const next = !searchOpen();
      searchOpen.set(next);
      if (!next) {
        searchQuery.set("");
        searchHits.set([]);
      }
    },
    rules,
    setPage: (next) => page.set(next),
    setMode: (next) => {
      mode.set(next);
      if (next === "engineering") {
        rightOpen.set(true);
      }
    },
    selectWorkspace: async (workspaceId) => {
      activeWorkspaceId.set(workspaceId);
      const found = workspaces().find((w: Workspace) => w.id === workspaceId);
      if (found) mode.set(found.mode);
      try {
        const res = await transport.call("thread.list", {
          workspace_id: workspaceId,
          include_archived: false,
        });
        view.set({
          ...view(),
          threads: res.threads,
          activeThreadId: res.threads[0]?.id ?? null,
          messages: [],
          runs: [],
          nodes: [],
          patches: [],
        });
        if (res.threads[0]) {
          await loadThreadSnapshot(res.threads[0].id);
        }
      } catch (err) {
        notifyError(err);
      }
    },
    createWorkspaceFromPicker: async () => {
      try {
        const folder = await transport.pickFolder();
        if (!folder) return;
        const segments = folder.replace(/\/+$/, "").split("/");
        const name = segments[segments.length - 1] || "Workspace";
        const created = await transport.call("workspace.create", {
          name,
          root_path: folder,
          mode: "engineering",
          default_isolation: "worktree_cow",
        });
        workspaces.set([...workspaces(), created]);
        await workspaceStore.selectWorkspace(created.id);
      } catch (err) {
        notifyError(err);
      }
    },
    listFiles: async (query) => {
      const wsId = activeWorkspaceId();
      if (!wsId) return [];
      try {
        const res = await transport.call("workspace.list_files", {
          workspace_id: wsId,
          query,
          limit: 30,
        });
        return res.files;
      } catch {
        return [];
      }
    },
    refreshRules,
    upsertRule: async (params) => {
      try {
        await transport.call("rule.upsert", {
          scope: params.scope,
          scope_id: params.scopeId,
          category: params.category,
          title: params.title,
          content_md: params.contentMd,
          pinned: params.pinned ?? true,
        });
        await refreshRules();
        toast(t("rules.savedToast"), { kind: "success" });
      } catch (err) {
        notifyError(err);
      }
    },
    deleteRule: async (ruleId) => {
      try {
        await transport.call("rule.delete", { rule_id: ruleId });
        await refreshRules();
      } catch (err) {
        notifyError(err);
      }
    },
    terminalOpen,
    toggleTerminal: () => terminalOpen.set(!terminalOpen()),
    terminalBlocks: () => {
      const wsId = activeWorkspaceId();
      return view().terminalBlocks.filter((b: TerminalBlock) => !wsId || b.workspace_id === wsId);
    },
    terminalBuffers: () => view().terminalBuffers,
    runTerminalCommand: async (command) => {
      const wsId = activeWorkspaceId();
      if (!wsId || !command.trim()) return;
      try {
        await transport.call("terminal.run", { workspace_id: wsId, command });
      } catch (err) {
        notifyError(err);
      }
    },
    troubleshootTerminalBlock: async (blockId) => {
      try {
        let threadId = threadStore.activeThreadId();
        if (!threadId) {
          const created = await threadStore.createThread(t("terminal.troubleshoot"));
          if (!created) return;
          threadId = created.id;
        }
        const primary = selectedAgents()[0] ?? { agent_id: "legato-demo" };
        await transport.call("terminal.troubleshoot", {
          block_id: blockId,
          thread_id: threadId,
          agent: primary,
        });
        page.set("threads");
      } catch (err) {
        notifyError(err);
      }
    },
  };

  const threadStore: ThreadStore = {
    threads: () => view().threads,
    activeThreadId: () => view().activeThreadId,
    activeThread: () =>
      view().threads.find((th: Thread) => th.id === view().activeThreadId) ?? null,
    messages: () => view().messages,
    runs: () => view().runs,
    nodes: () => view().nodes,
    patches: () => view().patches,
    snapshots,
    handoffsByRun: () => view().handoffsByRun,
    streamingBuffers: () => view().streamingBuffers,
    searchQuery,
    searchHits,
    setSearchQuery: async (query) => {
      searchQuery.set(query);
      if (!query.trim()) {
        searchHits.set([]);
        return;
      }
      try {
        const res = await transport.call("thread.search", { query, limit: 12 });
        searchHits.set(res.hits);
      } catch (err) {
        notifyError(err);
      }
    },
    selectThread: async (threadId) => {
      page.set("threads");
      try {
        await loadThreadSnapshot(threadId);
      } catch (err) {
        notifyError(err);
      }
    },
    startFreshThread: () => {
      page.set("threads");
      activePatchDetail.set(null);
      snapshots.set([]);
      view.set({
        ...view(),
        activeThreadId: null,
        messages: [],
        runs: [],
        nodes: [],
        patches: [],
        streamingBuffers: {},
      });
    },
    createThread: async (title, placeholder = !title?.trim()) => {
      const wsId = activeWorkspaceId();
      if (!wsId) return null;
      try {
        const created = await transport.call("thread.create", {
          workspace_id: wsId,
          title: title?.trim() || t("nav.newThread"),
          title_is_placeholder: placeholder,
          mode: mode(),
        });
        page.set("threads");
        await loadThreadSnapshot(created.id);
        return created;
      } catch (err) {
        notifyError(err);
        return null;
      }
    },
    cancelRun: async (runId) => {
      try {
        await transport.call("run.cancel", { run_id: runId });
      } catch (err) {
        notifyError(err);
      }
    },
    restoreSnapshot: async (snapshotId) => {
      try {
        const res = await transport.call("snapshot.restore", {
          snapshot_id: snapshotId,
        });
        toast(t("patch.restoredToast", { restored: res.restored_files }), {
          kind: "success",
        });
      } catch (err) {
        notifyError(err);
      }
    },
  };

  const rightPaneStore: RightPaneStore = {
    open: rightOpen,
    setOpen: (next) => rightOpen.set(next),
    toggle: () => rightOpen.set(!rightOpen()),
    tab: rightTab,
    setTab: (next) => rightTab.set(next),
    openWithTab: (next) => {
      rightTab.set(next);
      rightOpen.set(true);
    },
    activePatchDetail,
    openPatchDiff: async (patchId) => {
      try {
        const detail = await transport.call("patch.get_diff", { patch_id: patchId });
        activePatchDetail.set(detail);
        rightTab.set("patch");
        rightOpen.set(true);
      } catch (err) {
        notifyError(err);
      }
    },
    verifyPatch: async (patchId, command) => {
      try {
        await transport.call("patch.verify", { patch_id: patchId, command });
        await rightPaneStore.openPatchDiff(patchId);
        toast(t("patch.verifiedToast"), { kind: "info" });
      } catch (err) {
        notifyError(err);
      }
    },
    applyPatch: async (patchId) => {
      try {
        await transport.call("patch.apply", { patch_id: patchId });
        await rightPaneStore.openPatchDiff(patchId);
        toast(t("patch.appliedToast"), { kind: "success" });
      } catch (err) {
        notifyError(err);
      }
    },
    applyPatchHunks: async (patchId, hunkIds) => {
      try {
        await transport.call("patch.apply_hunks", {
          patch_id: patchId,
          hunk_ids: hunkIds,
        });
        await rightPaneStore.openPatchDiff(patchId);
        toast(t("patch.appliedToast"), { kind: "success" });
      } catch (err) {
        notifyError(err);
      }
    },
    revertPatch: async (patchId) => {
      try {
        await transport.call("patch.revert", { patch_id: patchId });
        await rightPaneStore.openPatchDiff(patchId);
        toast(t("patch.revertedToast"), { kind: "info" });
      } catch (err) {
        notifyError(err);
      }
    },
    addPatchComment: async (patchId, filePath, lineNumber, body) => {
      try {
        await transport.call("patch.comment", {
          patch_id: patchId,
          file_path: filePath,
          line_number: lineNumber,
          body,
        });
        await rightPaneStore.openPatchDiff(patchId);
      } catch (err) {
        notifyError(err);
      }
    },
    dispatchPatchFix: async (patchId, instruction, agent, commentId) => {
      try {
        await transport.call("patch.dispatch_fix", {
          patch_id: patchId,
          comment_id: commentId,
          instruction,
          agent,
        });
      } catch (err) {
        notifyError(err);
      }
    },
    readWorkspaceFile: async (relPath, worktreePath) => {
      const wsId = activeWorkspaceId();
      if (!wsId) return null;
      try {
        const res = await transport.call("workspace.read_file", {
          workspace_id: wsId,
          rel_path: relPath,
          worktree_path: worktreePath ?? undefined,
        });
        return res.content;
      } catch (err) {
        notifyError(err);
        return null;
      }
    },
    writeWorkspaceFile: async (relPath, content, worktreePath) => {
      const wsId = activeWorkspaceId();
      if (!wsId) return false;
      try {
        await transport.call("workspace.write_file", {
          workspace_id: wsId,
          rel_path: relPath,
          content,
          worktree_path: worktreePath ?? undefined,
        });
        toast(t("patch.fileSavedToast", { path: relPath }), { kind: "success" });
        return true;
      } catch (err) {
        notifyError(err);
        return false;
      }
    },
    openInExternalEditor: async (editor, relPath, worktreePath, line) => {
      const wsId = activeWorkspaceId();
      if (!wsId) return;
      try {
        await transport.call("workspace.open_external", {
          workspace_id: wsId,
          editor,
          rel_path: relPath,
          worktree_path: worktreePath ?? undefined,
          line,
        });
      } catch (err) {
        notifyError(err);
      }
    },
    validation: yamlValidation,
    parsedWorkflow,
    workflowTemplates,
    validateYaml: async (yaml) => {
      try {
        const res = await transport.call("workflow.validate", { yaml_source: yaml });
        yamlValidation.set(res.validation);
        parsedWorkflow.set(res.parsed);
      } catch (err) {
        notifyError(err);
      }
    },
    renderWorkflowYaml: async (workflow) => {
      try {
        const res = await transport.call("workflow.render_yaml", { workflow });
        workflowYaml.set(res.yaml_source);
        yamlValidation.set(res.validation);
        parsedWorkflow.set(workflow);
      } catch (err) {
        notifyError(err);
      }
    },
    refreshWorkflowTemplates: async () => {
      try {
        const res = await transport.call("workflow.templates", {
          workspace_id: activeWorkspaceId() ?? undefined,
        });
        workflowTemplates.set(res.templates);
      } catch (err) {
        notifyError(err);
      }
    },
    saveRepoWorkflow: async (slug, yaml) => {
      const wsId = activeWorkspaceId();
      if (!wsId) return;
      try {
        const res = await transport.call("workflow.save_repo", {
          workspace_id: wsId,
          slug,
          yaml_source: yaml,
        });
        toast(t("dag.savedRepoToast", { path: res.rel_path }), { kind: "success" });
        await rightPaneStore.refreshWorkflowTemplates();
      } catch (err) {
        notifyError(err);
      }
    },
    gitStatus,
    refreshGitStatus: async () => {
      const wsId = activeWorkspaceId();
      if (!wsId) return;
      try {
        const st = await transport.call("git.status", { workspace_id: wsId });
        gitStatus.set(st);
      } catch (err) {
        notifyError(err);
      }
    },
    toggleGitStage: async (path, stage) => {
      const wsId = activeWorkspaceId();
      if (!wsId) return;
      try {
        const st = await transport.call("git.stage", {
          workspace_id: wsId,
          paths: [path],
          stage,
        });
        gitStatus.set(st);
      } catch (err) {
        notifyError(err);
      }
    },
    generateCommitMessage: async () => {
      const wsId = activeWorkspaceId();
      if (!wsId) return null;
      try {
        const res = await transport.call("git.generate_commit", { workspace_id: wsId });
        return res.message;
      } catch (err) {
        notifyError(err);
        return null;
      }
    },
    commitGit: async (message) => {
      const wsId = activeWorkspaceId();
      if (!wsId) return false;
      try {
        const res = await transport.call("git.commit", {
          workspace_id: wsId,
          message,
        });
        toast(t("git.committedToast", { sha: res.commit_sha }), { kind: "success" });
        await rightPaneStore.refreshGitStatus();
        return true;
      } catch (err) {
        notifyError(err);
        return false;
      }
    },
    pushGit: async () => {
      const wsId = activeWorkspaceId();
      if (!wsId) return;
      try {
        await transport.call("git.push", { workspace_id: wsId });
        toast(t("git.pushedToast"), { kind: "success" });
      } catch (err) {
        notifyError(err);
      }
    },
    importForgeContext: async (kind, number) => {
      const wsId = activeWorkspaceId();
      if (!wsId) return;
      try {
        const item = await transport.call("git.fetch_forge", {
          workspace_id: wsId,
          kind,
          number,
        });
        const prefix = `Context from ${item.provider} ${item.kind} #${item.number}: ${item.title}\n${item.body_md.slice(0, 1200)}\n\n`;
        composerText.set(prefix + composerText());
        toast(t("git.forgeImportedToast", { number: item.number }), { kind: "success" });
      } catch (err) {
        notifyError(err);
      }
    },
  };

  const composerStore: ComposerStore = {
    text: composerText,
    setText: (value) => composerText.set(value),
    selectedAgents,
    references,
    multiMode,
    setMultiMode: (next) => multiMode.set(next),
    dagEnabled,
    setDagEnabled: (enabled) => {
      dagEnabled.set(enabled);
      if (enabled) {
        rightPaneStore.openWithTab("dag");
      }
    },
    workflowYaml,
    setWorkflowYaml: (yaml) => workflowYaml.set(yaml),
    shape: () =>
      deriveRunShape({
        selectedAgents: selectedAgents(),
        multiMode: multiMode(),
        dagEnabled: dagEnabled(),
      }),
    submitting,
    toggleAgent: (agent) => {
      const { next, hitLimit } = toggleAgentSelection(
        selectedAgents(),
        agent.id,
        agent.default_model,
      );
      if (hitLimit) {
        toast(t("composer.agentLimit"), { kind: "warning" });
        return;
      }
      selectedAgents.set(next);
    },
    selectSingleAgent: (agent) => {
      selectedAgents.set([
        { agent_id: agent.id, model: agent.default_model ?? undefined },
      ]);
      dagEnabled.set(false);
    },
    setAgentModel: (agentId, model) => {
      selectedAgents.set(updateAgentModel(selectedAgents(), agentId, model));
    },
    setAgentReasoningEffort: (agentId, effort) => {
      selectedAgents.set(
        updateAgentReasoningEffort(selectedAgents(), agentId, effort),
      );
    },
    setAgentRoleTag: (agentId, roleTag) => {
      selectedAgents.set(
        selectedAgents().map((item) =>
          item.agent_id === agentId
            ? { ...item, role_tag: roleTag.trim() || undefined }
            : item,
        ),
      );
    },
    addReference: (ref) => {
      references.set(addEntityReference(references(), ref));
    },
    removeReference: (kind, id) => {
      references.set(removeEntityReference(references(), kind, id));
    },
    submit: async () => {
      const prompt = composerText().trim();
      const shape = composerStore.shape();
      if (!prompt && shape !== "dag") {
        toast(t("composer.emptyPrompt"), { kind: "warning" });
        return;
      }
      submitting.set(true);
      try {
        let threadId = threadStore.activeThreadId();
        const hasPriorMessages = threadId && threadStore.messages().some((m) => m.role === "user");
        if (!threadId) {
          const created = await threadStore.createThread(
            shape === "dag" ? prompt.slice(0, 36) || t("composer.shape.dag") : prompt,
            shape !== "dag",
          );
          if (!created) return;
          threadId = created.id;
        }
        await transport.call("run.start", {
          thread_id: threadId,
          prompt: prompt || t("composer.shape.dag"),
          title_input: shape === "dag" || hasPriorMessages ? undefined : prompt,
          shape,
          agents: selectedAgents(),
          isolation_mode: defaultIsolation(),
          workflow_yaml: shape === "dag" ? workflowYaml() : undefined,
          references: references(),
        });
        composerText.set("");
        references.set([]);
        if (shape === "compare") {
          rightPaneStore.openWithTab("compare");
        } else if (shape === "discuss") {
          rightPaneStore.openWithTab("discuss");
        } else if (shape === "dag") {
          rightPaneStore.openWithTab("dag");
        }
      } catch (err) {
        notifyError(err);
      } finally {
        submitting.set(false);
      }
    },
    startCrossDiscuss: async (sourceRunId, focusPrompt) => {
      try {
        await transport.call("run.cross_discuss", {
          source_run_id: sourceRunId,
          focus_prompt: focusPrompt,
        });
        rightPaneStore.openWithTab("discuss");
      } catch (err) {
        notifyError(err);
      }
    },
    inviteAgentToRun: async (sourceRunId, agent) => {
      try {
        await transport.call("run.invite_agent", {
          source_run_id: sourceRunId,
          agent: {
            agent_id: agent.id,
            model: agent.default_model ?? undefined,
          },
        });
      } catch (err) {
        notifyError(err);
      }
    },
    fuseRun: async (params) => {
      try {
        const res = await transport.call("run.fuse", {
          source_run_id: params.sourceRunId,
          strategy: params.strategy,
          adopt_patch_id: params.adoptPatchId,
          file_picks: params.filePicks,
          synthesizer: params.synthesizer,
          instructions: params.instructions,
          apply_immediately: params.applyImmediately ?? false,
        });
        if (res.patch) {
          toast(t("fuse.fusedToast"), { kind: "success" });
          await rightPaneStore.openPatchDiff(res.patch.id);
        } else {
          rightPaneStore.openWithTab("compare");
        }
      } catch (err) {
        notifyError(err);
      }
    },
    promoteRunToDecision: async (runId, title) => {
      try {
        await transport.call("rule.promote_from_run", {
          run_id: runId,
          title,
          scope: "thread",
          scope_id: threadStore.activeThreadId() ?? undefined,
        });
        await refreshRules();
        toast(t("fuse.decisionPromotedToast"), { kind: "success" });
      } catch (err) {
        notifyError(err);
      }
    },
  };

  const approvalStore: ApprovalStore = {
    approvals: () => view().attentionItems,
    pendingCount: () =>
      view().attentionItems.filter(
        (a: AttentionItem) => a.blocking && (a.status === "pending" || a.status === "needs_redo"),
      ).length,
    resolve: async (itemId, approve, options) => {
      try {
        const current = view().attentionItems.find((a) => a.id === itemId);
        const res = await transport.call("attention.resolve", {
          item_id: itemId,
          expected_version: current?.version ?? 1,
          client_request_id: `store_${Date.now()}_${Math.random().toString(36).slice(2, 10)}`,
          action: approve
            ? options?.approveSimilarInThread
              ? "allow_similar"
              : "allow"
            : "deny",
          note: options?.comment,
        });
        if (approve && res.auto_resolved_ids.length > 0) {
          toast(
            t("approvals.batchApprovedToast", {
              count: res.auto_resolved_ids.length,
            }),
            { kind: "success" },
          );
        } else {
          toast(approve ? t("approvals.approvedToast") : t("approvals.rejectedToast"), {
            kind: approve ? "success" : "info",
          });
        }
      } catch (err) {
        notifyError(err);
      }
    },
  };

  return (
    <ConnectionCtx.Provider value={connectionStore}>
      <WorkspaceCtx.Provider value={workspaceStore}>
        <ThreadCtx.Provider value={threadStore}>
          <ComposerCtx.Provider value={composerStore}>
            <RightPaneCtx.Provider value={rightPaneStore}>
              <ApprovalCtx.Provider value={approvalStore}>
                {props.children}
              </ApprovalCtx.Provider>
            </RightPaneCtx.Provider>
          </ComposerCtx.Provider>
        </ThreadCtx.Provider>
      </WorkspaceCtx.Provider>
    </ConnectionCtx.Provider>
  );
}
