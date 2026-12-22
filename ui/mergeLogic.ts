import type { AttentionItem, RpcError } from "./generated/protocol.ts";

export interface MergeFailure {
  patch_id: string;
  token: string;
  log: string;
  adopt_candidate?: boolean;
  hunk_ids?: string[];
}

// Never derive an override from a cached log, arbitrary command output or a policy error.
export function mergeFailureFromError(error: unknown, scope: {
  patchId?: string | null;
  adoptCandidate?: boolean;
  hunkIds?: string[];
}): MergeFailure | undefined {
  const rpc = (error as { rpcError?: RpcError } | null)?.rpcError;
  if (rpc?.code !== "PATCH_APPLY_CONFLICT") return;
  const match = /^merge_verification_failed patch_id=(\S+) token=([a-f0-9]{64})(?:\r?\n|$)/.exec(rpc.detail);
  if (!match || (scope.patchId && scope.patchId !== match[1])) return;
  return {
    patch_id: match[1], token: match[2], log: rpc.detail.slice(match[0].length),
    ...(scope.adoptCandidate ? { adopt_candidate: true } : {}),
    ...(scope.hunkIds ? { hunk_ids: [...scope.hunkIds] } : {}),
  };
}

export const mergeDecisions = { force_merge: "allow", ai_repair: "answer", cancel: "deny" } as const;
export type MergeChoice = keyof typeof mergeDecisions;

export function mergeGate(item: AttentionItem): { log: string } | undefined {
  if (item.kind !== "human_gate") return;
  try {
    const evidence = JSON.parse(item.evidence_json);
    if (evidence?.kind === "merge_verification_failed") {
      return { log: typeof evidence.log === "string" ? evidence.log : "" };
    }
  } catch {
    // A malformed payload must not turn a force option back into a one-click approval.
  }
  if (item.options.some(o => o.id === "force_merge")) return { log: "" };
}

export function mergeDecision(item: AttentionItem, choice: MergeChoice) {
  if (!mergeGate(item) || !item.blocking || !["pending", "needs_redo"].includes(item.status)) return;
  const action = mergeDecisions[choice];
  if (!item.options.some(o => o.id === choice && o.action === action)) return;
  return { action, selected_option_ids: [choice] };
}
