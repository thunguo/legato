import {
  Button as ActionButton,
  Field,
  FieldLabel,
  Input,
  Select,
  Switch,
} from "nsh-longbridge";
import { View, Text, signal, computed, effect } from "nsh";
import type {
  ArgCondition,
  ArgConditionOp,
  PolicyEffect,
  PolicyRule,
  PolicyScope,
  PolicyTarget,
} from "./generated/protocol.ts";
import { actionLayout, radii } from "./design";
import { InsetGroup, PageHeading, SectionEyebrow } from "./surfaces";
import { Icon, IconButton, muted, row, text, theme as t } from "./common";
import { tr } from "./i18n/index.ts";
import type { Client } from "./client";
import { ConcurrencySettings } from "./concurrency";
import { MergeVerificationSetting } from "./mergeVerification";
import {
  v2ActiveWorkspaceId,
  v2PolicyDelete,
  v2PolicyList,
  v2PolicySetWorkflowStrict,
  v2PolicyUpsert,
  v2WorkspaceForPath,
} from "./v2Bridge";

type FilterKind = "all" | "mcp_tool" | "patch_path" | "command_exec";
type TargetKind = "patch_path" | "command_exec" | "mcp_tool";

function effectLabel(eff: PolicyEffect): string {
  switch (eff) {
    case "deny":
      return tr("拒绝", "Deny");
    case "ask":
      return tr("询问", "Ask");
    case "allow":
      return tr("放行", "Allow");
  }
}

function effectColor(eff: PolicyEffect): string {
  switch (eff) {
    case "deny":
      return t().danger;
    case "ask":
      return t().warning;
    case "allow":
      return t().success;
  }
}

function opLabel(op: ArgConditionOp): string {
  switch (op) {
    case "equals":
      return tr("等于", "equals");
    case "starts_with":
      return tr("前缀匹配", "starts with");
    case "contains":
      return tr("包含", "contains");
    case "not_contains":
      return tr("不包含", "does not contain");
    case "regex":
      return tr("正则", "regex");
    case "host_in":
      return tr("URL 主机属于", "host in");
  }
}

function targetSummary(target: PolicyTarget): string {
  if (target.kind === "patch_path") {
    return `${tr("补丁路径", "Patch")} · ${target.path_glob}`;
  }
  if (target.kind === "command_exec") {
    const cwd = target.cwd_glob ? ` (cwd: ${target.cwd_glob})` : "";
    return `${tr("命令", "Command")} · ${target.command_pattern}${cwd}`;
  }
  const conds = target.arg_conditions.length
    ? " · " +
      target.arg_conditions
        .map((c) => `${c.json_path} ${opLabel(c.op)} ${c.value}`)
        .join(" & ")
    : "";
  return `MCP · ${target.server_id}/${target.tool_pattern}${conds}`;
}

function scopeLabel(scope: PolicyScope): string {
  switch (scope.kind) {
    case "global":
      return tr("全局", "Global");
    case "workspace":
      return tr("当前工作区", "Workspace");
    case "session":
      return tr("单会话", "Session");
    case "run":
      return tr("单次运行", "Run");
  }
}

/**
 * Dedicated Settings -> Guardrails panel (physically & conceptually separated from soft Rules & Memory).
 * Manages deterministic `L0 PolicyEvaluator` rules (`Deny > Ask > Allow`) across PatchPath, CommandExec,
 * and MCP argument conditions, plus workspace strict workflow safety elevation.
 */
export function PolicyGuardrailsPanel(p: { c: Client }) {
  const { c } = p;
  const rules = signal<PolicyRule[]>([]);
  const strictWorkflow = signal(false);
  const loading = signal(true);
  const busy = signal(false);
  const errorMsg = signal("");
  const filter = signal<FilterKind>("all");
  const showAddForm = signal(false);

  // Add-rule form signals
  const formName = signal("");
  const formEffect = signal<PolicyEffect>("deny");
  const formScopeKind = signal<"global" | "workspace">("workspace");
  const formTargetKind = signal<TargetKind>("patch_path");
  const formPathGlob = signal("infra/prod/**");
  const formCommandPattern = signal("git push --force*");
  const formCwdGlob = signal("");
  const formServerId = signal("*");
  const formToolPattern = signal("*");
  const formArgPath = signal("");
  const formArgOp = signal<ArgConditionOp>("contains");
  const formArgValue = signal("");
  const formReason = signal("");

  const activeWs = computed(() => v2WorkspaceForPath(c.cwd()));
  const activeWsId = computed(() => activeWs()?.id ?? v2ActiveWorkspaceId());

  let refreshVersion = 0;
  async function refresh() {
    const version = ++refreshVersion;
    const wsId = activeWsId();
    const current = () => version === refreshVersion && wsId === activeWsId();
    loading.set(true);
    errorMsg.set("");
    try {
      const res = await v2PolicyList({
        workspace_id: wsId ?? undefined,
        origin: "user_configured",
      });
      if (!current()) return;
      rules.set(res.rules);
      strictWorkflow.set(res.strict_workflow_safety);
    } catch (e) {
      if (!current()) return;
      rules.set([]);
      strictWorkflow.set(false);
      errorMsg.set((e as Error).message);
    } finally {
      if (current()) loading.set(false);
    }
  }

  effect(() => {
    void activeWsId();
    queueMicrotask(() => {
      rules.set([]);
      strictWorkflow.set(false);
      void refresh();
    });
  });

  const filteredRules = computed(() => {
    const f = filter();
    return rules().filter((r) => f === "all" || r.target.kind === f);
  });

  async function toggleStrictWorkflow(next: boolean) {
    const wsId = activeWsId();
    if (!wsId || busy()) return;
    busy.set(true);
    errorMsg.set("");
    try {
      const res = await v2PolicySetWorkflowStrict({
        workspace_id: wsId,
        strict_workflow_safety: next,
      });
      if (wsId === activeWsId()) strictWorkflow.set(res.strict_workflow_safety);
    } catch (e) {
      errorMsg.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function toggleRuleEnabled(rule: PolicyRule, enabled: boolean) {
    if (busy()) return;
    busy.set(true);
    errorMsg.set("");
    try {
      await v2PolicyUpsert({
        id: rule.id,
        name: rule.name,
        effect: rule.effect,
        scope: rule.scope,
        origin: rule.origin,
        target: rule.target,
        enabled,
        reason: rule.reason ?? undefined,
      });
      await refresh();
    } catch (e) {
      errorMsg.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function deleteRule(ruleId: string) {
    if (busy()) return;
    busy.set(true);
    errorMsg.set("");
    try {
      await v2PolicyDelete({ rule_id: ruleId });
      await refresh();
    } catch (e) {
      errorMsg.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function submitNewRule() {
    const name = formName().trim();
    if (!name) {
      errorMsg.set(tr("请填写规则名称", "Please enter a rule name"));
      return;
    }
    const wsId = activeWsId();
    let scope: PolicyScope = { kind: "global" };
    if (formScopeKind() === "workspace") {
      if (!wsId) {
        errorMsg.set(tr("请先选择工作区，或将生效范围改为全局。", "Select a workspace or choose Global scope."));
        return;
      }
      scope = { kind: "workspace", workspace_id: wsId };
    }

    let target: PolicyTarget;
    if (formTargetKind() === "patch_path") {
      const glob = formPathGlob().trim();
      if (!glob) {
        errorMsg.set(tr("请填写路径通配符（如 infra/prod/**）", "Please enter a path glob"));
        return;
      }
      target = { kind: "patch_path", path_glob: glob };
    } else if (formTargetKind() === "command_exec") {
      const pat = formCommandPattern().trim();
      if (!pat) {
        errorMsg.set(tr("请填写命令匹配模式", "Please enter a command pattern"));
        return;
      }
      const cwdGlob = formCwdGlob().trim();
      target = {
        kind: "command_exec",
        command_pattern: pat,
        cwd_glob: cwdGlob || undefined,
      };
    } else {
      const conds: ArgCondition[] = [];
      if (!formServerId().trim() || !formToolPattern().trim()) {
        errorMsg.set(tr("请填写服务 ID 和工具名。匹配全部请明确输入 *。", "Enter a server ID and tool name. Use * to match all."));
        return;
      }
      if (!!formArgPath().trim() !== !!formArgValue().trim()) {
        errorMsg.set(tr("参数路径与匹配值需同时填写，或同时留空。", "Enter both the argument path and value, or leave both blank."));
        return;
      }
      if (formArgPath().trim()) {
        conds.push({
          json_path: formArgPath().trim(),
          op: formArgOp(),
          value: formArgValue().trim(),
        });
      }
      target = {
        kind: "mcp_tool",
        server_id: formServerId().trim(),
        tool_pattern: formToolPattern().trim(),
        arg_conditions: conds,
      };
    }

    busy.set(true);
    errorMsg.set("");
    try {
      await v2PolicyUpsert({
        name,
        effect: formEffect(),
        scope,
        origin: "user_configured",
        target,
        enabled: true,
        reason: formReason().trim() || undefined,
      });
      formName.set("");
      formReason.set("");
      formArgPath.set("");
      formArgValue.set("");
      showAddForm.set(false);
      await refresh();
    } catch (e) {
      errorMsg.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  const effectItems = [
    { value: "deny", title: tr("拒绝（始终阻断）", "Deny (Always Block)") },
    { value: "ask", title: tr("询问（进入收件箱审批）", "Ask for approval") },
    { value: "allow", title: tr("放行（自动允许）", "Allow (Auto-Permit)") },
  ];

  const scopeItems = computed(() => [
    { value: "workspace", title: tr("仅当前工作区", "Current Workspace"), disabled: !activeWsId() },
    { value: "global", title: tr("全局（所有工作区）", "Global (All Workspaces)") },
  ]);

  const targetKindItems = [
    { value: "patch_path", title: tr("补丁与文件写入路径", "Patch / File Write Path") },
    { value: "command_exec", title: tr("终端命令执行", "Command Execution") },
    { value: "mcp_tool", title: tr("MCP 工具与参数条件", "MCP Tool and Argument Conditions") },
  ];

  const argOpItems = [
    { value: "equals", title: tr("等于 (Equals)", "Equals") },
    { value: "starts_with", title: tr("前缀匹配 (StartsWith)", "Starts With") },
    { value: "contains", title: tr("包含 (Contains)", "Contains") },
    { value: "not_contains", title: tr("不包含 (NotContains)", "Not Contains") },
    { value: "regex", title: tr("正则匹配 (Regex)", "Regex") },
    { value: "host_in", title: tr("URL 主机属于 (HostIn)", "Host In") },
  ];

  const filterTabs: { id: FilterKind; zh: string; en: string }[] = [
    { id: "all", zh: "全部", en: "All" },
    { id: "patch_path", zh: "补丁路径", en: "Patch Paths" },
    { id: "command_exec", zh: "命令执行", en: "Commands" },
    { id: "mcp_tool", zh: "MCP 参数", en: "MCP Args" },
  ];

  return (
    <View testID="policy-guardrails-panel" style={{ gap: 20 }}>
      <View style={{ ...row, justifyContent: "space-between", alignItems: "flex-start", gap: 16 }}>
        <View style={{ flex: 1 }}>
          <PageHeading
            title={tr("安全护栏", "Guardrails")}
            subtitle={tr(
              "控制补丁合入、命令执行和 MCP 工具调用。多条规则同时匹配时，拒绝优先，其次是询问，最后是放行。",
              "Control patches, commands, and MCP tools. Deny takes priority over Ask, then Allow.",
            )}
          />
        </View>
        <ActionButton
          variant={showAddForm() ? "outline" : "default"}
          size="sm"
          testID="guardrails-add-toggle"
          onPress={() => showAddForm.set(!showAddForm())}
        >
          {showAddForm() ? tr("收起表单", "Close Form") : tr("+ 添加护栏规则", "+ Add Guardrail")}
        </ActionButton>
      </View>

      <If when={errorMsg()}>
        <View
          testID="guardrails-error"
          style={{
            ...row,
            gap: 8,
            paddingHorizontal: 12,
            paddingVertical: 9,
            borderRadius: radii.field,
            borderWidth: 1,
            borderColor: t().danger + "44",
            backgroundColor: t().danger + "12",
          }}
        >
          <Icon name="circle_alert" size={14} color={t().danger} />
          <Text style={{ ...text(12.5, 500, t().danger), flex: 1 }}>{errorMsg()}</Text>
        </View>
      </If>

      {/* Inline Add Rule Form (Golden Gate flat hairline layout, size="md") */}
      <If when={showAddForm()}>
        <View testID="guardrails-add-form" style={{ gap: 10 }}>
          <SectionEyebrow title={tr("新建硬护栏规则", "New Guardrail Rule")} />
          <InsetGroup>
            <View style={{ padding: 14, gap: 12 }}>
              <View style={{ ...row, gap: 12 }}>
                <View style={{ flex: 1 }}>
                  <Field>
                    <FieldLabel>
                      <Text>{tr("规则名称", "Rule Name")}</Text>
                    </FieldLabel>
                    <Input
                      size="md"
                      testID="guardrails-input-name"
                      placeholder={tr("例如：禁止修改生产迁移目录", "e.g. Protect production migrations")}
                      value={formName()}
                      onChange={({ value }) => formName.set(value)}
                    />
                  </Field>
                </View>
                <View style={{ width: 200 }}>
                  <Field>
                    <FieldLabel>
                      <Text>{tr("判定效果", "Effect")}</Text>
                    </FieldLabel>
                    <Select
                      size="md"
                      style={{ width: "100%" }}
                      triggerTestID="guardrails-select-effect"
                      value={formEffect()}
                      items={effectItems}
                      onChange={(e) => {
                        if (e.value) formEffect.set(e.value as PolicyEffect);
                      }}
                    />
                  </Field>
                </View>
              </View>

              <View style={{ ...row, gap: 12 }}>
                <View style={{ flex: 1 }}>
                  <Field>
                    <FieldLabel>
                      <Text>{tr("防护对象", "Target")}</Text>
                    </FieldLabel>
                    <Select
                      size="md"
                      style={{ width: "100%" }}
                      triggerTestID="guardrails-select-target"
                      value={formTargetKind()}
                      items={targetKindItems}
                      onChange={(e) => {
                        if (e.value) formTargetKind.set(e.value as TargetKind);
                      }}
                    />
                  </Field>
                </View>
                <View style={{ width: 200 }}>
                  <Field>
                    <FieldLabel>
                      <Text>{tr("生效范围", "Scope")}</Text>
                    </FieldLabel>
                    <Select
                      size="md"
                      style={{ width: "100%" }}
                      triggerTestID="guardrails-select-scope"
                      value={formScopeKind()}
                      items={scopeItems()}
                      onChange={(e) => {
                        if (e.value) formScopeKind.set(e.value as "global" | "workspace");
                      }}
                    />
                  </Field>
                </View>
              </View>

              <If when={formTargetKind() === "patch_path"}>
                <Field>
                  <FieldLabel>
                    <Text>{tr("工作区相对路径通配符 (Glob)", "Workspace-Relative Path Glob")}</Text>
                  </FieldLabel>
                  <Input
                    size="md"
                    testID="guardrails-input-path-glob"
                    placeholder="infra/prod/** , migrations/**"
                    value={formPathGlob()}
                    onChange={({ value }) => formPathGlob.set(value)}
                  />
                </Field>
              </If>

              <If when={formTargetKind() === "command_exec"}>
                <View style={{ ...row, gap: 12 }}>
                  <View style={{ flex: 1 }}>
                    <Field>
                      <FieldLabel>
                        <Text>{tr("命令匹配模式", "Command Pattern")}</Text>
                      </FieldLabel>
                      <Input
                        size="md"
                        testID="guardrails-input-cmd"
                        placeholder="git push --force* , npm publish*"
                        value={formCommandPattern()}
                        onChange={({ value }) => formCommandPattern.set(value)}
                      />
                    </Field>
                  </View>
                  <View style={{ width: 200 }}>
                    <Field>
                      <FieldLabel>
                        <Text>{tr("目录限制（可选）", "CWD Glob (Optional)")}</Text>
                      </FieldLabel>
                      <Input
                        size="md"
                        placeholder="*"
                        value={formCwdGlob()}
                        onChange={({ value }) => formCwdGlob.set(value)}
                      />
                    </Field>
                  </View>
                </View>
              </If>

              <If when={formTargetKind() === "mcp_tool"}>
                <View style={{ gap: 10 }}>
                  <View style={{ ...row, gap: 12 }}>
                    <View style={{ flex: 1 }}>
                      <Field>
                        <FieldLabel>
                          <Text>{tr("MCP Server（名称或 *）", "MCP Server (Slug / ID or *)")}</Text>
                        </FieldLabel>
                        <Input
                          size="md"
                          testID="guardrails-input-mcp-server"
                          placeholder="*"
                          value={formServerId()}
                          onChange={({ value }) => formServerId.set(value)}
                        />
                      </Field>
                    </View>
                    <View style={{ flex: 1 }}>
                      <Field>
                        <FieldLabel>
                          <Text>{tr("工具名模式（如 delete_*）", "Tool Pattern (e.g. delete_*)")}</Text>
                        </FieldLabel>
                        <Input
                          size="md"
                          testID="guardrails-input-mcp-tool"
                          placeholder="*"
                          value={formToolPattern()}
                          onChange={({ value }) => formToolPattern.set(value)}
                        />
                      </Field>
                    </View>
                  </View>
                  <View style={{ ...row, gap: 10 }}>
                    <View style={{ flex: 1 }}>
                      <Field>
                        <FieldLabel>
                          <Text>{tr("参数路径（可选，如 url / sql）", "Arg JSON Path (Optional)")}</Text>
                        </FieldLabel>
                        <Input
                          size="md"
                          testID="guardrails-input-arg-path"
                          placeholder="url"
                          value={formArgPath()}
                          onChange={({ value }) => formArgPath.set(value)}
                        />
                      </Field>
                    </View>
                    <View style={{ width: 170 }}>
                      <Field>
                        <FieldLabel>
                          <Text>{tr("条件运算符", "Operator")}</Text>
                        </FieldLabel>
                        <Select
                          size="md"
                          style={{ width: "100%" }}
                          triggerTestID="guardrails-select-arg-op"
                          value={formArgOp()}
                          items={argOpItems}
                          onChange={(e) => {
                            if (e.value) formArgOp.set(e.value as ArgConditionOp);
                          }}
                        />
                      </Field>
                    </View>
                    <View style={{ flex: 1 }}>
                      <Field>
                        <FieldLabel>
                          <Text>{tr("匹配值", "Match Value")}</Text>
                        </FieldLabel>
                        <Input
                          size="md"
                          testID="guardrails-input-arg-value"
                          placeholder="evil.com"
                          value={formArgValue()}
                          onChange={({ value }) => formArgValue.set(value)}
                        />
                      </Field>
                    </View>
                  </View>
                </View>
              </If>

              <Field>
                <FieldLabel>
                  <Text>{tr("拦截说明（可选）", "Reason (Optional)")}</Text>
                </FieldLabel>
                <Input
                  size="md"
                  testID="guardrails-input-reason"
                  placeholder={tr("向执行者与审阅者说明阻断原因", "Shown when this guardrail triggers")}
                  value={formReason()}
                  onChange={({ value }) => formReason.set(value)}
                />
              </Field>

              <View style={{ ...row, justifyContent: "flex-end", gap: 8, paddingTop: 4 }}>
                <ActionButton
                  variant="ghost"
                  size="sm"
                  onPress={() => showAddForm.set(false)}
                >
                  {tr("取消", "Cancel")}
                </ActionButton>
                <ActionButton
                  variant="default"
                  size="sm"
                  testID="guardrails-submit"
                  loading={busy()}
                  onPress={() => void submitNewRule()}
                >
                  {tr("保存规则", "Save Rule")}
                </ActionButton>
              </View>
            </View>
          </InsetGroup>
        </View>
      </If>

      <ConcurrencySettings />

      {/* Workspace Workflow Safety Gate Toggle */}
      <If when={activeWsId()}>
        <View style={{ gap: 8 }}>
          <SectionEyebrow title={tr("工作区安全检查", "Workspace Safety Checks")} />
          <InsetGroup>
            <View
              style={{
                ...row,
                gap: 16,
                paddingHorizontal: 14,
                paddingVertical: 13,
                alignItems: "center",
              }}
            >
              <View style={{ flex: 1, gap: 3 }}>
                <Text style={text(13.5, 520)}>
                  {tr("阻止未经审批的高风险工作流启动", "Block high-risk workflows without approval")}
                </Text>
                <Text style={{ ...muted(12), lineHeight: 17 }}>
                  {tr(
                    "若有路径能绕过人工审批执行高风险命令，工作流将无法启动。关闭后仅显示警告。",
                    "Block paths that skip approval for high-risk commands. Turn off to warn only.",
                  )}
                </Text>
              </View>
              <Switch
                testID="guardrails-strict-workflow-switch"
                checked={strictWorkflow()}
                disabled={busy()}
                accessibilityLabel={tr("工作流严苛安全门禁", "Strict workflow safety gate")}
                onChange={(e) => void toggleStrictWorkflow(e.checked)}
              />
            </View>
            <Each of={activeWsId() ? [activeWsId()!] : []} key={id => id}>
              {id => <MergeVerificationSetting workspaceId={id()} />}
            </Each>
          </InsetGroup>
        </View>
      </If>

      {/* Active Policy Rules List */}
      <View style={{ gap: 10 }}>
        <View style={{ ...row, justifyContent: "space-between", alignItems: "center", gap: 12 }}>
          <SectionEyebrow
            title={tr(`护栏规则 (${filteredRules().length})`, `Guardrail Rules (${filteredRules().length})`)}
          />
          <View style={{ ...row, gap: 4 }}>
            <Each of={filterTabs} key={(f) => f.id}>
              {(tab) => (
                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID={"guardrails-filter-" + tab().id}
                  onPress={() => filter.set(tab().id)}
                  style={[
                    actionLayout.row,
                    {
                      height: 24,
                      paddingHorizontal: 8,
                      borderRadius: radii.tag,
                      backgroundColor: filter() === tab().id ? t().primary + "16" : "transparent",
                    },
                  ]}
                >
                  <Text
                    style={
                      filter() === tab().id
                        ? text(11.5, 580, t().primary)
                        : muted(11.5, 500)
                    }
                  >
                    {tr(tab().zh, tab().en)}
                  </Text>
                </ActionButton>
              )}
            </Each>
          </View>
        </View>

        <InsetGroup>
          <If
            when={filteredRules().length > 0}
            else={
              <View style={{ paddingHorizontal: 14, paddingVertical: 20, gap: 4 }}>
                <Text style={text(13, 500)}>
                  {loading()
                    ? tr("正在加载护栏规则…", "Loading guardrail rules…")
                    : tr("尚未配置自定义护栏规则", "No custom guardrail rules configured")}
                </Text>
                <Text style={muted(12)}>
                  {tr(
                    "即使没有自定义规则，补丁仍受路径限制，已隔离的 MCP 工具仍无法调用。",
                    "Patch path restrictions and MCP tool quarantine apply even without custom rules.",
                  )}
                </Text>
              </View>
            }
          >
            <Each of={filteredRules()} key={(r) => r.id}>
              {(rule, idx) => (
                <View
                  testID={"guardrail-row-" + rule().id}
                  style={{
                    ...row,
                    gap: 12,
                    paddingHorizontal: 14,
                    paddingVertical: 12,
                    borderTopWidth: idx() > 0 ? 1 : 0,
                    borderColor: t().line,
                    alignItems: "center",
                  }}
                >
                  <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
                    <View style={{ ...row, gap: 7, alignItems: "center", flexWrap: "wrap" }}>
                      <Text style={text(13, 560)}>{rule().name}</Text>
                      <Text
                        style={{
                          ...text(10.5, 600, effectColor(rule().effect)),
                          paddingHorizontal: 6,
                          paddingVertical: 1,
                          borderRadius: radii.tag,
                          backgroundColor: effectColor(rule().effect) + "16",
                        }}
                      >
                        {effectLabel(rule().effect)}
                      </Text>
                      <Text
                        style={{
                          ...muted(10.5, 520),
                          paddingHorizontal: 6,
                          paddingVertical: 1,
                          borderRadius: radii.tag,
                          backgroundColor: t().fill,
                        }}
                      >
                        {scopeLabel(rule().scope)}
                      </Text>
                    </View>
                    <Text style={{ ...muted(11.5), fontFamily: "Menlo" }}>
                      {targetSummary(rule().target)}
                    </Text>
                    <If when={rule().reason}>
                      <Text style={muted(11.5)}>{rule().reason}</Text>
                    </If>
                  </View>
                  <Switch
                    testID={"guardrail-toggle-" + rule().id}
                    checked={rule().enabled}
                    disabled={busy()}
                    accessibilityLabel={rule().name}
                    onChange={(e) => void toggleRuleEnabled(rule(), e.checked)}
                  />
                  <IconButton
                    id={"guardrail-delete-" + rule().id}
                    icon="x"
                    size={13}
                    label={tr("删除规则", "Delete Rule")}
                    action={() => void deleteRule(rule().id)}
                  />
                </View>
              )}
            </Each>
          </If>
        </InsetGroup>
      </View>

      {/* Built-in Hardlines Summary */}
      <View style={{ gap: 6 }}>
        <SectionEyebrow title={tr("内置不可绕过底线", "Built-in protections")} />
        <InsetGroup>
          <View style={{ paddingHorizontal: 14, paddingVertical: 12, gap: 5 }}>
            <Text style={{ ...muted(12), lineHeight: 18 }}>
              {tr(
                "• 拒绝规则优先于任何审批或放行规则，包括会话临时授权。\n• 补丁不能写入工作区外的路径、受保护的 CLI 配置目录、.ssh 或 vault.key。\n• 已隔离的 MCP 工具无法调用。命中内置高危规则的命令必须人工审批。",
                "• Deny takes priority over Ask and Allow, including temporary session grants.\n• Patches cannot write outside the workspace or to protected CLI folders, .ssh or vault.key.\n• Quarantined MCP tools are blocked. Commands flagged as destructive require approval.",
              )}
            </Text>
          </View>
        </InsetGroup>
      </View>
    </View>
  );
}
