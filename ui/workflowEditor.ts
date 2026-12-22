import { computed, effect, linkedSignal, signal } from "nsh";
import {
  type CanvasHistoryState,
  createCanvasHistory,
  insertGateBefore,
  pushCanvasHistory,
  redoCanvasHistory,
  undoCanvasHistory,
  workflowDraft,
  workflowWithSteps,
} from "./canvasLogic";
import type { Client } from "./client";
import type {
  LivingPlanDraft,
  LivingPlanStep,
  WorkflowDef,
  WorkflowIssue,
  WorkflowValidateResult,
} from "./generated/protocol.ts";
import { locale, tr } from "./i18n/index.ts";
import {
  v2ActiveWorkspaceId,
  v2EnsureThread,
  v2RunStart,
  v2ThreadUuidForSession,
  v2WorkflowValidate,
  v2WorkspaceForPath,
} from "./v2Bridge";

// Snapshots follow the draft between chat, canvas and source. Only the current snapshot owns
// the bounded stack. A different draft (even one with a reused ID) starts with empty history.
const histories = new WeakMap<LivingPlanDraft, CanvasHistoryState<LivingPlanDraft>>();
const definitions = new WeakMap<LivingPlanDraft, WorkflowDef>();

export function createWorkflowEditor(
  c: Client,
  draft: () => LivingPlanDraft | null,
  validate = v2WorkflowValidate,
) {
  const starting = signal(false);
  const source = linkedSignal(() => draft()?.yaml_source ?? "");
  const dirty = computed(() => !!draft() && source() !== draft()?.yaml_source);
  const retry = signal(0);
  const workspace = computed(() => {
    c.flowRevision();
    return v2WorkspaceForPath(c.cwd())?.id ?? v2ActiveWorkspaceId();
  });
  // Identity changes immediately, including on A → B → A, before the debounce fires.
  const request = computed(() => ({
    draft: draft(),
    yaml: source(),
    workspace: workspace(),
    cwd: c.cwd(),
    session: c.sid(),
    retry: retry(),
  }));
  const settled = signal<{
    request: ReturnType<typeof request>;
    result: WorkflowValidateResult | null;
  } | null>(null);

  effect(() => {
    const input = request();
    if (!input.draft || !input.yaml.trim()) return;
    let cancelled = false;
    const timer = setTimeout(async () => {
      try {
        const result = await validate(input.yaml, input.workspace);
        if (cancelled || request() !== input) return;
        if (!Array.isArray(result?.validation?.issues) || typeof result.validation.valid !== "boolean" ||
          ((result.validation.valid || result.parsed != null) && !Array.isArray(result.parsed?.nodes)) ||
          result.validation.issues.some((issue) => issue?.severity !== "error" && issue?.severity !== "warning")) {
          throw new Error("Invalid workflow.validate response");
        }
        if (result.parsed && input.draft?.yaml_source === input.yaml) {
          definitions.set(input.draft, result.parsed);
        }
        settled.set({ request: input, result });
      } catch {
        if (!cancelled && request() === input) settled.set({ request: input, result: null });
      }
    }, 160);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  });

  const current = computed(() => settled()?.request === request() ? settled() : null);
  const validation = computed(() => current()?.result ?? null);
  const issues = computed(() => {
    const list = validation()?.validation.issues ?? [];
    if (locale() !== "zh-CN") return list;
    return list.map((issue) => ({ ...issue, detail: workflowDiagnosticZh(issue.detail) }));
  });
  const errorCount = computed(() => Math.max(
    validation()?.validation.valid === false ? 1 : 0,
    issues().filter((issue) => issue.severity === "error").length,
  ));
  const failed = computed(() => !!current() && !validation());
  const status = computed(() => {
    if (!draft()) return "";
    if (!source().trim()) return tr("请输入工作流 YAML。", "Enter workflow YAML.");
    if (failed()) return tr("无法校验工作流。", "Could not validate the workflow.");
    if (!current()) return tr("正在校验工作流…", "Validating workflow…");
    if (errorCount() && !issues().length) return tr("工作流无效。", "Invalid workflow.");
    return "";
  });
  const canRun = computed(() => !dirty() && !!validation()?.parsed &&
    validation()?.validation.valid === true && !errorCount());
  const history = computed(() => {
    const cur = draft();
    return (cur && histories.get(cur)) || createCanvasHistory<LivingPlanDraft>();
  });

  function replace(cur: LivingPlanDraft, next: LivingPlanDraft, stack: CanvasHistoryState<LivingPlanDraft>) {
    histories.delete(cur);
    histories.set(next, stack);
    c.activeLivingPlan.set(next);
  }

  function commit(workflow: WorkflowDef, yaml?: string) {
    const cur = draft();
    if (!cur || starting()) return;
    const next = workflowDraft(cur, workflow, yaml);
    definitions.set(next, workflow);
    replace(cur, next, pushCanvasHistory(history(), cur));
  }

  function updateSteps(steps: LivingPlanStep[]) {
    const cur = draft();
    if (!cur || dirty() || starting()) return;
    // Rapid edits can precede the next validation. Reuse only the exact draft's definition.
    const workflow = definitions.get(cur);
    if (!workflow) {
      c.error.set(tr("请在工作流解析完成后重试。", "Wait for the workflow to parse, then try again."));
      return;
    }
    commit(workflowWithSteps(workflow, steps));
  }

  function restore(direction: "undo" | "redo") {
    const cur = draft();
    if (!cur || dirty() || starting()) return;
    const move = direction === "undo" ? undoCanvasHistory : redoCanvasHistory;
    const result = move(history(), cur);
    if (result.value) replace(cur, result.value, result.history);
    return result.value;
  }

  function applySource() {
    const parsed = validation()?.parsed;
    if (dirty() && parsed) commit(parsed, source());
  }

  function insertGate(issue: WorkflowIssue) {
    const fix = issue.suggested_fix;
    const parsed = validation()?.parsed;
    if (starting() || dirty() || !parsed || !issues().includes(issue) || fix?.kind !== "insert_gate_before") return;
    const name = parsed.nodes.find((node) => node.id === fix.node_id)?.label || fix.node_id;
    const edit = insertGateBefore(parsed, fix.node_id,
      tr(`审批 ${name}`, `Approve ${name}`),
      tr(`确认允许执行高危步骤「${name}」？`, `Approve high-risk step "${name}"?`),
    );
    if (!edit) {
      c.error.set(tr("无法定位唯一的目标步骤。", "Could not identify a unique target step."));
      return;
    }
    commit(edit.workflow);
    return edit.gateId;
  }

  async function run() {
    const input = request();
    const cur = input.draft;
    const parsed = validation()?.parsed;
    if (!cur || !parsed || starting() || !canRun()) return;
    starting.set(true);
    try {
      let threadId = v2ThreadUuidForSession(input.session);
      let createdSession: number | undefined;
      if (!threadId) {
        const created = await v2EnsureThread(input.cwd, cur.title);
        if (input !== request() || !canRun() || c.activeLivingPlan() !== cur) return;
        threadId = created.threadId;
        createdSession = created.sessionNum;
      }
      const started = await v2RunStart({
        thread_id: threadId,
        prompt: cur.description || cur.title,
        shape: "dag",
        agents: [],
        isolation_mode: parsed.isolation,
        workflow_yaml: input.yaml,
      });
      if (c.activeLivingPlan() === cur && input.session === c.sid()) {
        // Switching to a newly created thread clears the current draft. Do that only after success.
        if (createdSession !== undefined) c.switchTo(createdSession);
        c.activeLivingPlan.set(null);
        c.openWorkflowRun(started.run.id);
      }
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      starting.set(false);
    }
  }

  return {
    source, dirty, validation, issues, errorCount, failed, status, canRun, starting, run,
    retry: () => retry.update((n) => n + 1), history, restore, commit, updateSteps, applySource, insertGate,
  };
}

export type WorkflowEditor = ReturnType<typeof createWorkflowEditor>;

// Keep command text, identifiers and policy reasons verbatim. Unknown daemon diagnostics
// (including YAML parser errors) remain available in full for troubleshooting.
function workflowDiagnosticZh(detail: string): string {
  const messages: Record<string, string> = {
    "workflow name must not be empty": "请填写工作流名称。",
    "workflow must declare at least one node": "工作流至少需要一个步骤。",
    "node id must not be empty": "请填写步骤 ID。",
    "agent node requires a non-empty prompt": "请填写执行者的任务说明。",
    "command node requires a non-empty command": "请填写要执行的命令。",
    "discuss/compare node requires a non-empty prompt": "请填写讨论或对比的任务说明。",
    "workflow dependency graph (including conditional routes) contains a cycle": "步骤依赖或条件路由形成了循环。",
    "Unable to read workflow guardrails": "无法读取工作流护栏。",
  };
  if (Object.hasOwn(messages, detail)) return messages[detail];
  const templates: [RegExp, string][] = [
    [/^duplicate node id '(.+)'$/, "步骤 ID「$1」重复。"],
    [/^node '(.+)' (on_fail|route) cannot target itself$/, "步骤「$1」的 $2 不能指向自身。"],
    [/^node '(.+)' (on_fail|route) targets unknown node '(.+)'$/, "步骤「$1」的 $2 指向不存在的步骤「$3」。"],
    [/^node '(.+)' cannot depend on itself$/, "步骤「$1」不能依赖自身。"],
    [/^node '(.+)' depends on unknown node '(.+)'$/, "步骤「$1」依赖的「$2」不存在。"],
    [/^node '(.+)' on_fail target '(.+)' must be an upstream ancestor$/, "步骤「$1」只能回退到上游步骤，「$2」不在上游。"],
    [/^on_fail retries can retrigger mutually: (.+)$/, "这些步骤会互相触发重试，形成循环。$1"],
    [/^node '(.+)' references unknown upstream artifact node '(.+)'$/, "步骤「$1」引用的产物来源「$2」不存在。"],
    [/^node '(.+)' references artifact from '(.+)' which is not an upstream ancestor$/, "步骤「$1」引用了非上游步骤「$2」的产物。"],
    [/^read_only command node '(.+)' runs a mutating\/destructive command `([\s\S]*)`$/, "只读步骤「$1」执行了可能改写或删除数据的命令 `$2`。"],
    [/^high-risk command node '(.+)' \(`([\s\S]*)`\) is reachable without a Gate \(bypass path: (.+)\)$/, "高风险步骤「$1」可绕过审批执行 `$2`。路径为 $3。"],
    [/^policy\/risk check flagged node '(.+)' \(([\s\S]*)\) reachable without a Gate \(bypass path: (.+)\)$/, "步骤「$1」触发护栏（$2）。路径 $3 可绕过审批。"],
    [/^command node '(.+)' \(`([\s\S]*)`\) is blocked by guardrail policy: ([\s\S]+)$/, "护栏已阻止步骤「$1」执行 `$2`。$3"],
  ];
  for (const [pattern, text] of templates) {
    if (pattern.test(detail)) return detail.replace(pattern, text);
  }
  return detail;
}
