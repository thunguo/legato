import type { NodeKind, WorkflowDef, WorkflowNode } from "../generated/protocol.ts";

/**
 * Compute topological visual layers for the interactive DAG Canvas.
 * Independent sibling nodes with satisfied deps appear side-by-side in the same layer.
 */
export function computeDagLayers(nodes: WorkflowNode[]): WorkflowNode[][] {
  if (nodes.length === 0) return [];
  const layers: WorkflowNode[][] = [];
  const placed = new Set<string>();
  let remaining = nodes.slice();

  while (remaining.length > 0) {
    const layer = remaining.filter((n) =>
      (n.deps ?? []).every((dep) => placed.has(dep)),
    );
    if (layer.length === 0) {
      // Fallback for cyclic drafts so canvas still renders every node for repair.
      layers.push(remaining);
      break;
    }
    layers.push(layer);
    for (const node of layer) {
      placed.add(node.id);
    }
    remaining = remaining.filter((n) => !placed.has(n.id));
  }

  return layers;
}

/** Append a new `agent`, `command`, or `gate` node wired after the last existing node. */
export function appendDagNode(def: WorkflowDef, kind: NodeKind): WorkflowDef {
  const index = def.nodes.length + 1;
  let id = `${kind}_${index}`;
  while (def.nodes.some((n) => n.id === id)) {
    id = `${id}_x`;
  }
  const prevId = def.nodes.length > 0 ? def.nodes[def.nodes.length - 1].id : null;
  const deps = prevId ? [prevId] : [];

  const nextNode: WorkflowNode =
    kind === "agent"
      ? {
          id,
          kind: "agent",
          label: `Agent Step ${index}`,
          deps,
          join_policy: "all_success",
          read_only: false,
          agent: "claude",
          prompt: "Describe the task for this step",
        }
      : kind === "command"
        ? {
            id,
            kind: "command",
            label: `Command Check ${index}`,
            deps,
            join_policy: "all_success",
            read_only: false,
            command: "cargo test --workspace",
          }
        : {
            id,
            kind: "gate",
            label: `Approval Gate ${index}`,
            deps,
            join_policy: "all_success",
            read_only: false,
            gate_prompt: "Review prior outputs before continuing",
          };

  return {
    ...def,
    nodes: [...def.nodes, nextNode],
  };
}

/** Remove a node from a DAG and prune any dangling `deps` references. */
export function removeDagNode(def: WorkflowDef, nodeId: string): WorkflowDef {
  return {
    ...def,
    nodes: def.nodes
      .filter((n) => n.id !== nodeId)
      .map((n) => ({
        ...n,
        deps: (n.deps ?? []).filter((d) => d !== nodeId),
      })),
  };
}

/** Toggle a dependency edge `depId -> nodeId`, preventing self-loops. */
export function toggleDagDependency(
  def: WorkflowDef,
  nodeId: string,
  depId: string,
): WorkflowDef {
  if (nodeId === depId) return def;
  return {
    ...def,
    nodes: def.nodes.map((n) => {
      if (n.id !== nodeId) return n;
      const current = n.deps ?? [];
      const next = current.includes(depId)
        ? current.filter((d) => d !== depId)
        : [...current, depId];
      return { ...n, deps: next };
    }),
  };
}
