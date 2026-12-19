import type {
  AgentSelection,
  EntityReference,
  RunShape,
} from "../generated/protocol.ts";

export type MultiAgentMode = "compare" | "discuss";

export const MAX_COMPOSER_AGENTS = 4;

export const DEFAULT_WORKFLOW_YAML = `name: Plan, Verify & Approve
description: Draft changes with an agent, run verification command, then pause for human approval
isolation: worktree_cow
nodes:
  - id: plan
    kind: agent
    label: Analyze & Draft
    agent: legato-demo
    prompt: Analyze the task and outline concrete changes
  - id: verify
    kind: command
    label: Run Checks
    deps: [plan]
    command: echo "verification passed"
  - id: review
    kind: gate
    label: Human Approval
    deps: [verify]
    gate_prompt: Review the output above and approve continuing
`;

export interface ComposerDraftState {
  text: string;
  selectedAgents: AgentSelection[];
  multiMode: MultiAgentMode;
  dagEnabled: boolean;
  workflowYaml: string;
}

export function createInitialComposerState(): ComposerDraftState {
  return {
    text: "",
    selectedAgents: [{ agent_id: "legato-demo", model: "studio-v2-preview" }],
    multiMode: "compare",
    dagEnabled: false,
    workflowYaml: DEFAULT_WORKFLOW_YAML,
  };
}

/**
 * Derive the unified RunShape strictly from explicit UI state — NEVER by fragile
 * natural-language regex guessing on user prose.
 */
export function deriveRunShape(state: Pick<ComposerDraftState, "selectedAgents" | "multiMode" | "dagEnabled">): RunShape {
  if (state.dagEnabled) return "dag";
  if (state.selectedAgents.length >= 2) return state.multiMode;
  return "single";
}

/** Toggle an agent inside the click-first picker (1..4 agents). */
export function toggleAgentSelection(
  current: AgentSelection[],
  agentId: string,
  defaultModel?: string | null,
): { next: AgentSelection[]; hitLimit: boolean } {
  const exists = current.some((item) => item.agent_id === agentId);
  if (exists) {
    // Keep at least one agent selected so the composer stays ready.
    if (current.length <= 1) {
      return { next: current, hitLimit: false };
    }
    return {
      next: current.filter((item) => item.agent_id !== agentId),
      hitLimit: false,
    };
  }
  if (current.length >= MAX_COMPOSER_AGENTS) {
    return { next: current, hitLimit: true };
  }
  return {
    next: [
      ...current,
      { agent_id: agentId, model: defaultModel ?? undefined },
    ],
    hitLimit: false,
  };
}

export function updateAgentModel(
  current: AgentSelection[],
  agentId: string,
  model: string,
): AgentSelection[] {
  return current.map((item) =>
    item.agent_id === agentId ? { ...item, model } : item,
  );
}

export function updateAgentReasoningEffort(
  current: AgentSelection[],
  agentId: string,
  reasoningEffort: string,
): AgentSelection[] {
  return current.map((item) =>
    item.agent_id === agentId
      ? { ...item, reasoning_effort: reasoningEffort }
      : item,
  );
}

/** Add an explicitly selected entity chip without duplicates. */
export function addEntityReference(
  current: EntityReference[],
  ref: EntityReference,
): EntityReference[] {
  if (current.some((item) => item.kind === ref.kind && item.id === ref.id)) {
    return current;
  }
  return [...current, ref];
}

/** Remove an explicitly selected entity chip. */
export function removeEntityReference(
  current: EntityReference[],
  kind: EntityReference["kind"],
  id: string,
): EntityReference[] {
  return current.filter((item) => !(item.kind === kind && item.id === id));
}

export interface MentionTrigger {
  sigil: "@" | "/";
  query: string;
  start: number;
  end: number;
}

/**
 * Detect safe `@` (reference) or `/` (explicit slash command) triggers.
 *
 * Guarantees:
 * - Never triggers on `#` (`#include`, `#123`), `$` (`$PATH`, `$HOME`), or emails (`a@b.com`).
 * - Never triggers on scoped npm packages like `@types/node` (rejects `/` inside `@` query).
 * - Only triggers when the sigil is at index 0 or immediately preceded by whitespace.
 * - `/` commands only trigger at the very start of the prompt.
 */
export function detectComposerTrigger(text: string, cursor: number): MentionTrigger | null {
  const safeCursor = Math.max(0, Math.min(cursor, text.length));
  const prefix = text.slice(0, safeCursor);

  // Slash command only at the start of input, single token without whitespace.
  if (prefix.startsWith("/") && !/\s/.test(prefix)) {
    return {
      sigil: "/",
      query: prefix.slice(1),
      start: 0,
      end: safeCursor,
    };
  }

  // Find the nearest `@` before the cursor that is NOT separated by whitespace.
  let idx = safeCursor - 1;
  while (idx >= 0 && !/\s/.test(prefix[idx])) {
    if (prefix[idx] === "@") {
      // Must be at index 0 or immediately after whitespace (rejects emails like foo@bar).
      if (idx > 0 && !/\s/.test(prefix[idx - 1])) {
        return null;
      }
      const query = prefix.slice(idx + 1, safeCursor);
      // Reject scoped package names like `@types/node` or `@scope/pkg`.
      if (query.includes("/")) {
        return null;
      }
      return {
        sigil: "@",
        query,
        start: idx,
        end: safeCursor,
      };
    }
    idx -= 1;
  }

  return null;
}

/**
 * Determine whether pressing Enter submits the prompt directly.
 *
 * Plain prose in any language (Chinese, English, code snippets) is NEVER hijacked
 * by keyword regexes — only Shift+Enter inserts a newline.
 */
export function shouldSubmitOnEnter(
  text: string,
  shiftKey: boolean,
  isComposing: boolean,
): boolean {
  if (shiftKey || isComposing) return false;
  return text.trim().length > 0;
}
