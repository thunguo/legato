// Six focused domain stores provided via NSH built-in `context()`.
// Replaces v0.21's 1,400-line monolithic client store with explicit boundaries.

import { cleanup, context, type JSX, setColorScheme, signal } from "nsh";
import { toast } from "nsh-longbridge";
import {
  type AgentInfo,
  type AgentSelection,
  type Approval,
  type DaemonStatus,
  type IsolationMode,
  type Message,
  type MessageSearchHit,
  type Patch,
  PROTOCOL_VERSION,
  type Project,
  type PushEvent,
  type Run,
  type RunNode,
  type RunShape,
  type Thread,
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
  createInitialComposerState,
  deriveRunShape,
  type MultiAgentMode,
  toggleAgentSelection,
  updateAgentModel,
} from "./composerLogic.ts";
import { applyPushEvent, createEmptyRuntimeView } from "./pushReducer.ts";

export type AppPage = "threads" | "approvals" | "settings";
export type RightPaneTab = "patch" | "dag" | "compare" | "discuss";
export type AppearanceSetting = "system" | "light" | "dark";

// ---------------------------------------------------------------------------
// 1. ConnectionStore — legatod health, handshake, agents, hot-upgrade
// ---------------------------------------------------------------------------

export interface ConnectionStore {
  state: () => "connecting" | "connected" | "disconnected";
  status: () => DaemonStatus | null;
  agents: () => AgentInfo[];
  appearance: () => AppearanceSetting;
  defaultIsolation: () => IsolationMode;
  setAppearance: (next: AppearanceSetting) => void;
  setDefaultIsolation: (next: IsolationMode) => void;
  reconnect: () => Promise<void>;
  shutdownForUpgrade: () => Promise<void>;
}

// ---------------------------------------------------------------------------
// 2. WorkspaceStore — workspaces, projects, Calm <-> Engineering mode
// ---------------------------------------------------------------------------

export interface WorkspaceStore {
  workspaces: () => Workspace[];
  projects: () => Project[];
  activeWorkspaceId: () => string | null;
  activeWorkspace: () => Workspace | null;
  mode: () => WorkspaceMode;
  page: () => AppPage;
  setPage: (page: AppPage) => void;
  setMode: (mode: WorkspaceMode) => void;
  selectWorkspace: (workspaceId: string) => Promise<void>;
  createWorkspaceFromPicker: () => Promise<void>;
}

// ---------------------------------------------------------------------------
// 3. ThreadStore — threads, messages, runs, nodes, patches, live deltas, FTS5
// ---------------------------------------------------------------------------

export interface ThreadStore {
  threads: () => Thread[];
  activeThreadId: () => string | null;
  activeThread: () => Thread | null;
  messages: () => Message[];
  runs: () => Run[];
  nodes: () => RunNode[];
  patches: () => Patch[];
  streamingBuffers: () => Record<string, string>;
  searchQuery: () => string;
  searchHits: () => MessageSearchHit[];
  setSearchQuery: (query: string) => Promise<void>;
  selectThread: (threadId: string) => Promise<void>;
  createThread: (title?: string) => Promise<Thread | null>;
  cancelRun: (runId: string) => Promise<void>;
}

// ---------------------------------------------------------------------------
// 4. ComposerStore — click-first agent/model picker, 4 polymorphic shapes
// ---------------------------------------------------------------------------

export interface ComposerStore {
  text: () => string;
  setText: (value: string) => void;
  selectedAgents: () => AgentSelection[];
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
  submit: () => Promise<void>;
  startCrossDiscuss: (sourcePrompt: string) => Promise<void>;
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
  validation: () => WorkflowValidation | null;
  validateYaml: (yaml: string) => Promise<void>;
}

// ---------------------------------------------------------------------------
// 6. ApprovalStore — unified 1-click inbox
// ---------------------------------------------------------------------------

export interface ApprovalStore {
  approvals: () => Approval[];
  pendingCount: () => number;
  resolve: (approvalId: string, approve: boolean, comment?: string) => Promise<void>;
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

export const useConnection = (): ConnectionStore => ConnectionCtx() ?? missingProvider("ConnectionStore");
export const useWorkspace = (): WorkspaceStore => WorkspaceCtx() ?? missingProvider("WorkspaceStore");
export const useThreads = (): ThreadStore => ThreadCtx() ?? missingProvider("ThreadStore");
export const useComposer = (): ComposerStore => ComposerCtx() ?? missingProvider("ComposerStore");
export const useRightPane = (): RightPaneStore => RightPaneCtx() ?? missingProvider("RightPaneStore");
export const useApprovals = (): ApprovalStore => ApprovalCtx() ?? missingProvider("ApprovalStore");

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

/**
 * Root provider composing all 6 domain stores and owning the single zero-polling
 * `PushEvent` subscription to `legatod`.
 */
export function AppProviders(props: {
  transport?: DaemonTransport;
  children?: JSX.Element;
}) {
  const transport = props.transport ?? createDefaultTransport();

  // Shared reactive runtime state updated cleanly by `applyPushEvent`.
  const view = signal(createEmptyRuntimeView());
  const connState = signal<"connecting" | "connected" | "disconnected">("connecting");
  const appearance = signal<AppearanceSetting>("system");
  const defaultIsolation = signal<IsolationMode>("direct_snapshot");

  const workspaces = signal<Workspace[]>([]);
  const projects = signal<Project[]>([]);
  const activeWorkspaceId = signal<string | null>(null);
  const mode = signal<WorkspaceMode>("calm");
  const page = signal<AppPage>("threads");

  const searchQuery = signal("");
  const searchHits = signal<MessageSearchHit[]>([]);

  const initialComposer = createInitialComposerState();
  const composerText = signal(initialComposer.text);
  const selectedAgents = signal<AgentSelection[]>(initialComposer.selectedAgents);
  const multiMode = signal<MultiAgentMode>(initialComposer.multiMode);
  const dagEnabled = signal(initialComposer.dagEnabled);
  const workflowYaml = signal(initialComposer.workflowYaml);
  const submitting = signal(false);

  const rightOpen = signal(false);
  const rightTab = signal<RightPaneTab>("patch");
  const yamlValidation = signal<WorkflowValidation | null>(null);

  const handlePush = (_seq: number, push: PushEvent) => {
    view.set(applyPushEvent(view(), push));
  };

  async function loadThreadSnapshot(threadId: string): Promise<void> {
    const snap = await transport.call("thread.get", { thread_id: threadId });
    view.set({
      ...view(),
      activeThreadId: snap.thread.id,
      messages: snap.messages,
      runs: snap.runs,
      nodes: snap.nodes,
      patches: snap.patches,
      streamingBuffers: {},
    });
  }

  async function bootstrap(): Promise<void> {
    connState.set("connecting");
    try {
      const hello = await transport.call("daemon.hello", {
        client_name: "legato-ui",
        client_version: "2.0.0-alpha.1",
        protocol_version: PROTOCOL_VERSION,
      });
      const [wsRes, agentRes, apprRes] = await Promise.all([
        transport.call("workspace.list", {}),
        transport.call("agent.list", {}),
        transport.call("approval.list", {}),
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
        approvals: apprRes.approvals,
        threads: threadRes.threads,
      });

      // Pick the first ready agent (falling back to built-in Studio Demo).
      const preferred =
        agentRes.agents.find((a) => a.availability === "ready") ??
        agentRes.agents.find((a) => a.availability === "mock");
      if (preferred) {
        selectedAgents.set([
          { agent_id: preferred.id, model: preferred.default_model ?? undefined },
        ]);
      }

      if (threadRes.threads.length > 0) {
        await loadThreadSnapshot(threadRes.threads[0].id);
      }
      connState.set("connected");
    } catch (err) {
      connState.set("disconnected");
      notifyError(err);
    }
  }

  const unsubscribe = transport.subscribe(handlePush);
  cleanup(unsubscribe);
  void bootstrap();

  const connectionStore: ConnectionStore = {
    state: connState,
    status: () => view().daemonStatus,
    agents: () => view().agents,
    appearance,
    defaultIsolation,
    setAppearance: (next) => {
      appearance.set(next);
      if (next === "light" || next === "dark") {
        setColorScheme(next);
      }
    },
    setDefaultIsolation: (next) => defaultIsolation.set(next),
    reconnect: bootstrap,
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
    createThread: async (title) => {
      const wsId = activeWorkspaceId();
      if (!wsId) return null;
      try {
        const created = await transport.call("thread.create", {
          workspace_id: wsId,
          title: title?.trim() || t("nav.newThread"),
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
    validation: yamlValidation,
    validateYaml: async (yaml) => {
      try {
        const res = await transport.call("workflow.validate", { yaml_source: yaml });
        yamlValidation.set(res.validation);
      } catch (err) {
        notifyError(err);
      }
    },
  };

  const composerStore: ComposerStore = {
    text: composerText,
    setText: (value) => composerText.set(value),
    selectedAgents,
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
        if (!threadId) {
          const created = await threadStore.createThread(
            prompt.slice(0, 36) || t("composer.shape.dag"),
          );
          if (!created) return;
          threadId = created.id;
        }
        await transport.call("run.start", {
          thread_id: threadId,
          prompt: prompt || t("composer.shape.dag"),
          shape,
          agents: selectedAgents(),
          isolation_mode: defaultIsolation(),
          workflow_yaml: shape === "dag" ? workflowYaml() : undefined,
        });
        composerText.set("");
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
    startCrossDiscuss: async (sourcePrompt) => {
      multiMode.set("discuss");
      dagEnabled.set(false);
      composerText.set(sourcePrompt);
      await composerStore.submit();
    },
  };

  const approvalStore: ApprovalStore = {
    approvals: () => view().approvals,
    pendingCount: () =>
      view().approvals.filter((a: Approval) => a.status === "pending").length,
    resolve: async (approvalId, approve, comment) => {
      try {
        await transport.call("approval.resolve", {
          approval_id: approvalId,
          approve,
          comment,
        });
        toast(approve ? t("approvals.approvedToast") : t("approvals.rejectedToast"), {
          kind: approve ? "success" : "info",
        });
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
