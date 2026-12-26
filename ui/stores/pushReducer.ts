import type {
  AgentInfo,
  AttentionItem,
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
  attentionItems: AttentionItem[];
  agents: AgentInfo[];
  daemonStatus: DaemonStatus | null;
  /** Live streaming chunk accumulator keyed by `node_id`. */
  streamingBuffers: Record<string, string>;
  /** Latest Live Context Spine receipt keyed by `run_id`. */
  handoffsByRun: Record<string, HandoffReceipt>;
  /** Pending mid-write failover handoff offers keyed by `run_id`. */
  failoverOffersByRun: Record<string, FailoverOfferEvent>;
  /** Streaming setup logs keyed by `agent_id`. */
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
    attentionItems: [],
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

    case "thread_stage_summary_changed":
      // Handled by the lightweight preview store. No transcript changes.
      return state;

    case "thread_updated": {
      // A run can publish an older thread snapshot after a title update.
      // Keep its run state without reverting a generated or manual title.
      const current = state.threads.find((thread) => thread.id === push.data.id);
      const incoming = push.data;
      const keepTitle = current && (
        (current.title_source === "manual" && incoming.title_source !== "manual") ||
        (current.title_source === "generated" && incoming.title_source === "placeholder")
      );
      const thread = keepTitle
        ? { ...incoming, title: current.title, title_source: current.title_source }
        : incoming;
      return {
        ...state,
        threads: upsertById(state.threads, thread, true),
      };
    }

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

    case "attention_changed":
      return {
        ...state,
        attentionItems: upsertById(state.attentionItems, push.data, true),
      };

    case "attention_message_added": {
      const msg = push.data;
      const idx = state.attentionItems.findIndex((i) => i.id === msg.item_id);
      if (idx === -1) return state;
      const target = state.attentionItems[idx];
      const nextMsgs = upsertById(target.messages ?? [], msg);
      const nextItems = state.attentionItems.slice();
      nextItems[idx] = { ...target, messages: nextMsgs };
      return {
        ...state,
        attentionItems: nextItems,
      };
    }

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
    case "mcp_state_changed":
    case "mcp_oauth_updated":
    case "mcp_bridge_notification":
    case "skill_state_changed":
    case "memory_suggested":
    case "memory_auto_saved":
    case "memory_updated":
    case "memory_dreaming_completed":
    case "run_board_changed":
    case "run_activity":
    case "thread_ledger_updated":
    case "discussion_updated":
    case "room_message_created":
    case "worktree_lease_updated":
    case "node_artifact_created":
    case "thread_queue_updated":
    case "pty_block_completed":
    case "spotlight_changed":
    case "sub_run_updated":
    case "budget_alert":
    case "session_goal_updated":
    case "resource_guard_updated":
    case "rate_limit_hold_updated":
      return state;
  }
}
