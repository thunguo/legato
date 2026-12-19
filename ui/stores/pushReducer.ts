import type {
  AgentInfo,
  Approval,
  DaemonStatus,
  FailoverOfferEvent,
  HandoffReceipt,
  Message,
  Patch,
  PushEvent,
  Run,
  RunNode,
  SetupEvent,
  TerminalBlock,
  Thread,
} from "../generated/protocol.ts";

export interface ThreadRuntimeView {
  threads: Thread[];
  activeThreadId: string | null;
  messages: Message[];
  runs: Run[];
  nodes: RunNode[];
  patches: Patch[];
  approvals: Approval[];
  agents: AgentInfo[];
  daemonStatus: DaemonStatus | null;
  /** Live streaming chunk accumulator keyed by `node_id`. */
  streamingBuffers: Record<string, string>;
  /** Latest Live Context Spine receipt keyed by `run_id`. */
  handoffsByRun: Record<string, HandoffReceipt>;
  /** Pending mid-write failover handoff offers keyed by `run_id`. */
  failoverOffersByRun: Record<string, FailoverOfferEvent>;
  /** Streaming Magpie setup logs keyed by `agent_id`. */
  setupLogsByAgent: Record<string, SetupEvent[]>;
  /** OSC-133 terminal blocks ordered oldest -> newest. */
  terminalBlocks: TerminalBlock[];
  /** Live streaming terminal chunks keyed by `block_id`. */
  terminalBuffers: Record<string, string>;
}

export function createEmptyRuntimeView(): ThreadRuntimeView {
  return {
    threads: [],
    activeThreadId: null,
    messages: [],
    runs: [],
    nodes: [],
    patches: [],
    approvals: [],
    agents: [],
    daemonStatus: null,
    streamingBuffers: {},
    handoffsByRun: {},
    failoverOffersByRun: {},
    setupLogsByAgent: {},
    terminalBlocks: [],
    terminalBuffers: {},
  };
}

function upsertById<T extends { id: string }>(items: T[], item: T, prepend = false): T[] {
  const index = items.findIndex((existing) => existing.id === item.id);
  if (index === -1) {
    return prepend ? [item, ...items] : [...items, item];
  }
  const next = items.slice();
  next[index] = item;
  return next;
}

/** Pure deterministic reducer for server-pushed `PushEvent` frames (zero polling). */
export function applyPushEvent(state: ThreadRuntimeView, push: PushEvent): ThreadRuntimeView {
  switch (push.event) {
    case "daemon_status":
      return { ...state, daemonStatus: push.data };

    case "thread_updated":
      return {
        ...state,
        threads: upsertById(state.threads, push.data, true),
      };

    case "message_created": {
      if (state.activeThreadId && push.data.thread_id !== state.activeThreadId) {
        return state;
      }
      return {
        ...state,
        messages: upsertById(state.messages, push.data),
      };
    }

    case "run_updated": {
      if (state.activeThreadId && push.data.thread_id !== state.activeThreadId) {
        return state;
      }
      return {
        ...state,
        runs: upsertById(state.runs, push.data, true),
      };
    }

    case "run_node_updated": {
      const nextBuffers = { ...state.streamingBuffers };
      if (
        push.data.status === "succeeded" ||
        push.data.status === "failed" ||
        push.data.status === "cancelled"
      ) {
        delete nextBuffers[push.data.id];
      }
      return {
        ...state,
        nodes: upsertById(state.nodes, push.data),
        streamingBuffers: nextBuffers,
      };
    }

    case "run_delta": {
      const prev = state.streamingBuffers[push.data.node_id] ?? "";
      const nextBuffers = { ...state.streamingBuffers };
      if (push.data.done) {
        if (push.data.chunk) {
          nextBuffers[push.data.node_id] = prev + push.data.chunk;
        }
      } else {
        nextBuffers[push.data.node_id] = prev + push.data.chunk;
      }
      return {
        ...state,
        streamingBuffers: nextBuffers,
      };
    }

    case "patch_updated": {
      if (state.activeThreadId && push.data.thread_id !== state.activeThreadId) {
        return state;
      }
      return {
        ...state,
        patches: upsertById(state.patches, push.data, true),
      };
    }

    case "approval_changed":
      return {
        ...state,
        approvals: upsertById(state.approvals, push.data, true),
      };

    case "handoff_prepared":
      return {
        ...state,
        handoffsByRun: {
          ...state.handoffsByRun,
          [push.data.run_id]: push.data,
        },
      };

    case "agent_status_changed":
      return {
        ...state,
        agents: upsertById(state.agents, push.data),
      };

    case "agent_setup_progress": {
      const prev = state.setupLogsByAgent[push.data.agent_id] ?? [];
      const next = [...prev.slice(-49), push.data];
      return {
        ...state,
        setupLogsByAgent: {
          ...state.setupLogsByAgent,
          [push.data.agent_id]: next,
        },
      };
    }

    case "terminal_output": {
      const prev = state.terminalBuffers[push.data.block_id] ?? "";
      return {
        ...state,
        terminalBuffers: {
          ...state.terminalBuffers,
          [push.data.block_id]: prev + push.data.chunk,
        },
      };
    }

    case "terminal_block_updated": {
      const nextBuffers = { ...state.terminalBuffers };
      if (!push.data.running) {
        delete nextBuffers[push.data.id];
      }
      return {
        ...state,
        terminalBlocks: upsertById(state.terminalBlocks, push.data),
        terminalBuffers: nextBuffers,
      };
    }

    case "failover_offered":
      return {
        ...state,
        failoverOffersByRun: {
          ...state.failoverOffersByRun,
          [push.data.run_id]: push.data,
        },
      };

    case "agent_auth_updated":
    case "setup_pty_output":
    case "gateway_updated":
      return state;
  }
}
