import type { LivingPlanDraft, LivingPlanStep, NodeKind, WorkflowDef, WorkflowNode } from "./generated/protocol.ts";

export type CanvasOrientation = "TB" | "LR";
export type PortLinkKind = "dep" | "on_fail";

export interface Point {
  x: number;
  y: number;
}

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface SpatialNodeInput {
  id: string;
  deps: string[];
}

export interface PositionedNode {
  id: string;
  x: number;
  y: number;
  lane: number;
  order: number;
}

export const CANVAS_NODE_W = 224;
export const CANVAS_NODE_H = 92;
export const CANVAS_GAP_X = 44;
export const CANVAS_GAP_Y = 56;

/**
 * Pure cycle check: returns true if adding dependency `fromId -> toId`
 * (`toId` depends on `fromId`) would introduce a cycle.
 */
export function wouldCreateCycle(
  nodes: readonly SpatialNodeInput[],
  fromId: string,
  toId: string,
): boolean {
  if (fromId === toId) return true;
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const visited = new Set<string>();
  const stack = [fromId];
  while (stack.length > 0) {
    const cur = stack.pop()!;
    if (cur === toId) return true;
    if (visited.has(cur)) continue;
    visited.add(cur);
    const node = byId.get(cur);
    if (!node) continue;
    for (const dep of node.deps) stack.push(dep);
  }
  return false;
}

/**
 * Computes layered topological layout in either Top->Bottom (`TB`) or Left->Right (`LR`)
 * orientation, with barycenter sibling ordering to minimize edge crossings on fan-out/fan-in DAGs.
 */
export function computeSpatialLayout(
  nodes: readonly SpatialNodeInput[],
  orientation: CanvasOrientation,
  overrides?: ReadonlyMap<string, Point>,
): PositionedNode[] {
  if (nodes.length === 0) return [];
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const indexOf = new Map(nodes.map((n, i) => [n.id, i]));
  const depthCache = new Map<string, number>();
  const visiting = new Set<string>();

  function depth(id: string): number {
    const cached = depthCache.get(id);
    if (cached !== undefined) return cached;
    const node = byId.get(id);
    if (!node || visiting.has(id)) return 0;
    visiting.add(id);
    const validDeps = node.deps.filter((d) => byId.has(d));
    const d = validDeps.length > 0 ? 1 + Math.max(...validDeps.map(depth)) : 0;
    visiting.delete(id);
    depthCache.set(id, d);
    return d;
  }

  const byLane = new Map<number, SpatialNodeInput[]>();
  let maxLane = 0;
  for (const n of nodes) {
    const lane = depth(n.id);
    if (lane > maxLane) maxLane = lane;
    const bucket = byLane.get(lane);
    if (bucket) bucket.push(n);
    else byLane.set(lane, [n]);
  }

  // Barycenter pass: order nodes within each lane by average slot of their upstream dependencies.
  const slotById = new Map<string, number>();
  const orderedByLane = new Map<number, SpatialNodeInput[]>();
  for (let lane = 0; lane <= maxLane; lane++) {
    const bucket = (byLane.get(lane) ?? []).slice();
    if (lane > 0) {
      bucket.sort((a, b) => {
        const score = (item: SpatialNodeInput) => {
          const parents = item.deps.map((d) => slotById.get(d)).filter((v): v is number => v !== undefined);
          if (parents.length === 0) return indexOf.get(item.id) ?? 0;
          return parents.reduce((acc, v) => acc + v, 0) / parents.length;
        };
        const diff = score(a) - score(b);
        if (Math.abs(diff) > 1e-4) return diff;
        return (indexOf.get(a.id) ?? 0) - (indexOf.get(b.id) ?? 0);
      });
    }
    bucket.forEach((n, idx) => slotById.set(n.id, idx));
    orderedByLane.set(lane, bucket);
  }

  let maxPeers = 1;
  for (const bucket of orderedByLane.values()) {
    if (bucket.length > maxPeers) maxPeers = bucket.length;
  }

  const positioned = new Map<string, PositionedNode>();
  for (let lane = 0; lane <= maxLane; lane++) {
    const bucket = orderedByLane.get(lane) ?? [];
    const peers = bucket.length;
    bucket.forEach((n, col) => {
      const custom = overrides?.get(n.id);
      if (custom) {
        positioned.set(n.id, { id: n.id, x: custom.x, y: custom.y, lane, order: col });
        return;
      }
      if (orientation === "TB") {
        const x = ((maxPeers - peers) / 2 + col) * (CANVAS_NODE_W + CANVAS_GAP_X);
        const y = lane * (CANVAS_NODE_H + CANVAS_GAP_Y);
        positioned.set(n.id, { id: n.id, x, y, lane, order: col });
      } else {
        const x = lane * (CANVAS_NODE_W + CANVAS_GAP_X + 24);
        const y = ((maxPeers - peers) / 2 + col) * (CANVAS_NODE_H + CANVAS_GAP_Y - 12);
        positioned.set(n.id, { id: n.id, x, y, lane, order: col });
      }
    });
  }

  return nodes.map((n) => positioned.get(n.id)!);
}

/** Bounding box of all positioned nodes in world coordinates. */
export function computeGraphBounds(nodes: readonly PositionedNode[]): Rect {
  if (nodes.length === 0) {
    return { x: 0, y: 0, w: CANVAS_NODE_W, h: CANVAS_NODE_H };
  }
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const n of nodes) {
    if (n.x < minX) minX = n.x;
    if (n.y < minY) minY = n.y;
    if (n.x + CANVAS_NODE_W > maxX) maxX = n.x + CANVAS_NODE_W;
    if (n.y + CANVAS_NODE_H > maxY) maxY = n.y + CANVAS_NODE_H;
  }
  return {
    x: minX,
    y: minY,
    w: Math.max(CANVAS_NODE_W, maxX - minX + 48),
    h: Math.max(CANVAS_NODE_H, maxY - minY + 32),
  };
}

/** Screen-space anchor coordinates for a node's Input, Output, and Self-Heal ports. */
export function portAnchors(
  screenPos: Point,
  zoom: number,
  orientation: CanvasOrientation,
): { input: Point; output: Point; healOut: Point; healIn: Point } {
  const w = CANVAS_NODE_W * zoom;
  const h = CANVAS_NODE_H * zoom;
  if (orientation === "TB") {
    return {
      input: { x: screenPos.x + w / 2, y: screenPos.y },
      output: { x: screenPos.x + w / 2, y: screenPos.y + h },
      healOut: { x: screenPos.x + w, y: screenPos.y + h * 0.5 },
      healIn: { x: screenPos.x + w, y: screenPos.y + h * 0.5 },
    };
  }
  return {
    input: { x: screenPos.x, y: screenPos.y + h / 2 },
    output: { x: screenPos.x + w, y: screenPos.y + h / 2 },
    healOut: { x: screenPos.x + w * 0.5, y: screenPos.y + h },
    healIn: { x: screenPos.x + w * 0.5, y: screenPos.y + h },
  };
}

/** Hit-test a pointer coordinate in viewport space against all node bounding boxes (with generous port margin). */
export function hitTestNodeAtPoint(
  screenPoints: ReadonlyMap<string, Point>,
  zoom: number,
  point: Point,
  excludeId?: string,
  margin = 14,
): string | null {
  const w = CANVAS_NODE_W * zoom;
  const h = CANVAS_NODE_H * zoom;
  for (const [id, pos] of screenPoints.entries()) {
    if (id === excludeId) continue;
    if (
      point.x >= pos.x - margin &&
      point.x <= pos.x + w + margin &&
      point.y >= pos.y - margin &&
      point.y <= pos.y + h + margin
    ) {
      return id;
    }
  }
  return null;
}

/** Toggle a normal dependency (`fromId -> toId`) or `on_fail_target` edge with cycle guard. */
export function applyCanvasLink(
  steps: readonly LivingPlanStep[],
  fromId: string,
  toId: string,
  kind: PortLinkKind,
): { steps: LivingPlanStep[]; changed: boolean; action: "linked" | "unlinked" | "cycle_blocked" | "noop" } {
  if (!fromId || !toId || fromId === toId) {
    return { steps: steps.slice(), changed: false, action: "noop" };
  }
  const hasFrom = steps.some((s) => s.id === fromId);
  const hasTo = steps.some((s) => s.id === toId);
  if (!hasFrom || !hasTo) {
    return { steps: steps.slice(), changed: false, action: "noop" };
  }

  if (kind === "on_fail") {
    const src = steps.find((s) => s.id === fromId)!;
    const same = src.on_fail_target === toId;
    const next = steps.map((s) =>
      s.id === fromId ? { ...s, on_fail_target: same ? null : toId } : s,
    );
    return { steps: next, changed: true, action: same ? "unlinked" : "linked" };
  }

  const target = steps.find((s) => s.id === toId)!;
  const exists = target.deps.includes(fromId);
  if (!exists && wouldCreateCycle(steps, fromId, toId)) {
    return { steps: steps.slice(), changed: false, action: "cycle_blocked" };
  }
  const next = steps.map((s) =>
    s.id === toId
      ? {
          ...s,
          deps: exists ? s.deps.filter((d) => d !== fromId) : [...s.deps, fromId],
        }
      : s,
  );
  return { steps: next, changed: true, action: exists ? "unlinked" : "linked" };
}

/** Bounded immutable undo/redo state for canvas authoring. */
export interface CanvasHistoryState<T> {
  past: T[];
  future: T[];
}

export function createCanvasHistory<T>(): CanvasHistoryState<T> {
  return { past: [], future: [] };
}

export function pushCanvasHistory<T>(
  history: CanvasHistoryState<T>,
  snapshot: T,
  maxEntries = 40,
): CanvasHistoryState<T> {
  const nextPast = [...history.past, snapshot];
  if (nextPast.length > maxEntries) {
    nextPast.splice(0, nextPast.length - maxEntries);
  }
  return { past: nextPast, future: [] };
}

export function undoCanvasHistory<T>(
  history: CanvasHistoryState<T>,
  current: T,
): { history: CanvasHistoryState<T>; value: T | null } {
  if (history.past.length === 0) return { history, value: null };
  const prev = history.past[history.past.length - 1]!;
  return {
    history: {
      past: history.past.slice(0, -1),
      future: [current, ...history.future].slice(0, 40),
    },
    value: prev,
  };
}

export function redoCanvasHistory<T>(
  history: CanvasHistoryState<T>,
  current: T,
): { history: CanvasHistoryState<T>; value: T | null } {
  if (history.future.length === 0) return { history, value: null };
  const next = history.future[0]!;
  return {
    history: {
      past: [...history.past, current].slice(-40),
      future: history.future.slice(1),
    },
    value: next,
  };
}

/** Pure projection from world coordinates into a minimap box + visible viewport rect. */
export function computeMinimapProjection(
  nodes: readonly PositionedNode[],
  bounds: Rect,
  viewportW: number,
  viewportH: number,
  zoom: number,
  offset: Point,
  mapW: number,
  mapH: number,
  pad = 8,
): {
  nodeRects: { id: string; x: number; y: number; w: number; h: number }[];
  viewportRect: Rect;
  scale: number;
  originX: number;
  originY: number;
} {
  const usableW = Math.max(20, mapW - pad * 2);
  const usableH = Math.max(20, mapH - pad * 2);
  const worldW = Math.max(CANVAS_NODE_W, bounds.w);
  const worldH = Math.max(CANVAS_NODE_H, bounds.h);
  const scale = Math.min(usableW / worldW, usableH / worldH);
  const originX = (mapW - worldW * scale) / 2;
  const originY = (mapH - worldH * scale) / 2;

  const nodeRects = nodes.map((n) => ({
    id: n.id,
    x: originX + (n.x - bounds.x) * scale,
    y: originY + (n.y - bounds.y) * scale,
    w: Math.max(6, CANVAS_NODE_W * scale),
    h: Math.max(4, CANVAS_NODE_H * scale),
  }));

  // Inverse of screenPos: screenX = viewportW/2 + offset.x + (worldX - bounds.x - bounds.w/2) * zoom
  const z = Math.max(0.1, zoom);
  const visLeftWorld = bounds.x + bounds.w / 2 - (viewportW / 2 + offset.x) / z;
  const visTopWorld = bounds.y + bounds.h / 2 - ((viewportH - 48) / 2 + offset.y) / z;
  const visWWorld = viewportW / z;
  const visHWorld = Math.max(40, viewportH - 48) / z;

  const viewportRect: Rect = {
    x: originX + (visLeftWorld - bounds.x) * scale,
    y: originY + (visTopWorld - bounds.y) * scale,
    w: visWWorld * scale,
    h: visHWorld * scale,
  };

  return { nodeRects, viewportRect, scale, originX, originY };
}

/**
 * Parse workflow YAML (including Wave 3 `read_only`, `on_fail.target_node_key`, `deps`,
 * and all 5 `NodeKind`s) directly into a `LivingPlanDraft` for instant canvas editing.
 */
export function parseWorkflowYamlToDraft(
  yaml: string,
  fallback?: { id?: string; threadId?: string; title?: string; description?: string },
): LivingPlanDraft | null {
  const lines = yaml.split(/\r?\n/);
  let title = fallback?.title || "Workflow";
  let description = fallback?.description || "";
  const steps: LivingPlanStep[] = [];
  let cur: LivingPlanStep | null = null;
  let inOnFail = false;

  const unquote = (v: string) => {
    const trimmed = v.trim();
    if (
      (trimmed.startsWith('"') && trimmed.endsWith('"')) ||
      (trimmed.startsWith("'") && trimmed.endsWith("'"))
    ) {
      try {
        return String(JSON.parse(trimmed));
      } catch {
        return trimmed.slice(1, -1);
      }
    }
    return trimmed;
  };

  for (const rawLine of lines) {
    const line = rawLine.replace(/\s+$/, "");
    if (!line.trim() || line.trim().startsWith("#")) continue;
    if (/^name:\s*/.test(line)) {
      title = unquote(line.replace(/^name:\s*/, "")) || title;
      continue;
    }
    if (/^description:\s*/.test(line)) {
      description = unquote(line.replace(/^description:\s*/, ""));
      continue;
    }
    const itemStart = line.match(/^\s*-\s+id:\s*(.+)$/);
    if (itemStart) {
      if (cur) steps.push(cur);
      inOnFail = false;
      const id = unquote(itemStart[1]!);
      cur = {
        id,
        kind: "agent",
        label: id,
        deps: [],
        agent_id: null,
        prompt: null,
        command: null,
        gate_prompt: null,
        on_fail_target: null,
        read_only: false,
      };
      continue;
    }
    if (!cur) continue;
    if (/^\s+on_fail:\s*$/.test(line)) {
      inOnFail = true;
      continue;
    }
    if (inOnFail) {
      const targetMatch = line.match(/^\s+target_node_key:\s*(.+)$/);
      if (targetMatch) {
        cur.on_fail_target = unquote(targetMatch[1]!);
        continue;
      }
      if (/^\s{4}[a-z_]+:/.test(line)) inOnFail = false;
      else continue;
    }
    const kv = line.match(/^\s+([a-z_]+):\s*(.*)$/);
    if (!kv) continue;
    const [, key, rawVal] = kv;
    const val = unquote(rawVal || "");
    if (key === "kind" && ["agent", "command", "gate", "discuss", "compare"].includes(val)) {
      cur.kind = val as NodeKind;
    } else if (key === "label") {
      cur.label = val;
    } else if (key === "agent") {
      cur.agent_id = val || null;
    } else if (key === "prompt") {
      cur.prompt = val || null;
    } else if (key === "command") {
      cur.command = val || null;
    } else if (key === "gate_prompt") {
      cur.gate_prompt = val || null;
    } else if (key === "read_only") {
      cur.read_only = val === "true";
    } else if (key === "deps") {
      const inner = (rawVal || "").trim().replace(/^\[/, "").replace(/\]$/, "");
      cur.deps = inner
        .split(",")
        .map((s) => unquote(s))
        .filter(Boolean);
    }
  }
  if (cur) steps.push(cur);
  if (steps.length === 0) return null;

  return {
    id: fallback?.id || `canvas_${Date.now()}`,
    thread_id: fallback?.threadId || "",
    title,
    description,
    steps,
    yaml_source: yaml,
    based_on_habit: null,
    created_at: Date.now(),
  };
}

/** Keep the full daemon definition separate from the editable step projection. */
export function workflowDraft(
  base: Pick<LivingPlanDraft, "id" | "thread_id" | "created_at" | "based_on_habit">,
  workflow: WorkflowDef,
  yaml = serializeWorkflowYaml(workflow),
): LivingPlanDraft {
  return {
    ...base,
    title: workflow.name,
    description: workflow.description ?? "",
    yaml_source: yaml,
    steps: workflow.nodes.map((node) => ({
      id: node.id,
      kind: node.kind,
      label: node.label ?? node.id,
      deps: [...(node.deps ?? [])],
      agent_id: node.agent ?? null,
      prompt: node.prompt ?? null,
      command: node.command ?? null,
      gate_prompt: node.gate_prompt ?? null,
      on_fail_target: node.on_fail?.target_node_key ?? null,
      read_only: node.read_only,
    })),
  };
}

/** The original join belongs at the approval boundary. No conditional edge may bypass it. */
export function insertGateBefore(
  workflow: WorkflowDef,
  targetId: string,
  label: string,
  prompt: string,
): { workflow: WorkflowDef; gateId: string } | null {
  const ids = new Set(workflow.nodes.map((node) => node.id));
  const target = workflow.nodes.find((node) => node.id === targetId);
  if (!target || target.kind === "gate" || ids.size !== workflow.nodes.length) return null;
  const stem = `gate_before_${targetId}`;
  let gateId = stem;
  for (let n = 2; ids.has(gateId); n++) gateId = `${stem}_${n}`;
  const gate: WorkflowNode = {
    id: gateId,
    kind: "gate",
    label,
    gate_prompt: prompt,
    deps: [...(target.deps ?? [])],
    join_policy: target.join_policy,
    read_only: true,
  };
  const nodes = workflow.nodes.flatMap<WorkflowNode>((node) => {
    if (node === target) return [gate, { ...node, deps: [gateId], join_policy: "all_success" }];
    if (!node.routes?.some((route) => route.target_node_id === targetId)) return [node];
    const routes = node.routes.map((route) =>
      route.target_node_id === targetId ? { ...route, target_node_id: gateId } : route,
    );
    return [{ ...node, routes }];
  });
  return { workflow: { ...workflow, nodes, frozen_fingerprint: undefined }, gateId };
}

/** Merge only editable properties, retaining route predicates, retry budgets, models and joins. */
export function workflowWithSteps(
  workflow: WorkflowDef,
  steps: readonly LivingPlanStep[],
): WorkflowDef {
  const originals = new Map(workflow.nodes.map((node) => [node.id, node]));
  const nodes = steps.map((step): WorkflowNode => {
    const original = originals.get(step.id);
    const retry = original?.on_fail ?? { max_retries: 2, inject: [] };
    return {
      join_policy: "all_success",
      ...original,
      id: step.id,
      kind: step.kind,
      label: original && !original.label && step.label === step.id ? original.label : step.label,
      deps: step.deps,
      read_only: step.read_only,
      agent: step.agent_id ?? undefined,
      prompt: step.prompt ?? undefined,
      command: step.command ?? undefined,
      gate_prompt: step.gate_prompt ?? undefined,
      on_fail: step.on_fail_target ? { ...retry, target_node_key: step.on_fail_target } : undefined,
    };
  });
  return { ...workflow, nodes, frozen_fingerprint: undefined };
}

// YAML 1.2 accepts JSON flow values. Quote user strings, including IDs and multiline prompts.
export function serializeWorkflowYaml(workflow: WorkflowDef): string {
  const { nodes, ...header } = workflow;
  const lines: string[] = [];
  function fields(record: object, indent: string) {
    for (const [key, value] of Object.entries(record)) {
      if (value === undefined) continue;
      if (key === "on_fail") {
        lines.push(`${indent}on_fail:`);
        fields(value, indent + "  ");
      } else {
        lines.push(`${indent}${key}: ${JSON.stringify(value)}`);
      }
    }
  }
  fields(header, "");
  lines.push(nodes.length ? "nodes:" : "nodes: []");
  for (const { id, ...properties } of nodes) {
    lines.push(`  - id: ${JSON.stringify(id)}`);
    fields(properties, "    ");
  }
  return lines.join("\n") + "\n";
}

/** Only for creating a new draft. Existing YAML is edited via the parsed WorkflowDef. */
export function serializeDraftToYaml(draft: LivingPlanDraft, steps: readonly LivingPlanStep[]): string {
  const base: WorkflowDef = {
    name: draft.title || "Workflow",
    description: draft.description,
    isolation: "worktree_cow",
    clean_session_per_step: false,
    defer_worktree_until_write: false,
    nodes: [],
  };
  return serializeWorkflowYaml(workflowWithSteps(base, steps));
}

/** Create a clean blank starter canvas draft. */
export function createBlankCanvasDraft(
  threadId: string,
  defaultAgent: string,
  title: string,
  step1Label: string,
  step2Label: string,
): LivingPlanDraft {
  const agent = defaultAgent && defaultAgent !== "auto" ? defaultAgent : "claude";
  const steps: LivingPlanStep[] = [
    {
      id: "research",
      kind: "agent",
      label: step1Label,
      deps: [],
      agent_id: agent,
      prompt: step1Label,
      command: null,
      gate_prompt: null,
      on_fail_target: null,
      read_only: true,
    },
    {
      id: "implement",
      kind: "agent",
      label: step2Label,
      deps: ["research"],
      agent_id: agent,
      prompt: step2Label,
      command: null,
      gate_prompt: null,
      on_fail_target: null,
      read_only: false,
    },
  ];
  const base: LivingPlanDraft = {
    id: `canvas_${Date.now()}`,
    thread_id: threadId,
    title,
    description: "",
    steps,
    yaml_source: "",
    based_on_habit: null,
    created_at: Date.now(),
  };
  return { ...base, yaml_source: serializeDraftToYaml(base, steps) };
}
