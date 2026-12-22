import { actionLayout, radii } from "./design";
import {
  Button as ActionButton,
  Checkbox,
  Field,
  FieldLabel,
  Popover,
  Select,
  Switch,
} from "nsh-longbridge";
import { View, Text, signal, computed, effect, cleanup } from "nsh";
import { type Client, nameOf } from "./client";
import type {
  HarnessPermissionSchema,
  NativePermissionOption,
  NativePermissionPreset,
  NativePermissionSelection,
  PermissionRiskTier,
  PolicyRule,
  PolicyTarget,
} from "./generated/protocol.ts";
import { locale, tr } from "./i18n/index.ts";
import {
  onV2Push,
  v2CachedAutoRouting,
  v2PolicyListSessionGrants,
  v2PolicyRevoke,
  v2ThreadUuidForSession,
} from "./v2Bridge";
import { AgentMark } from "./agentMark";
import { fadeOut, Icon, Button, text, muted, theme as t, row } from "./common";

type Props = { c: Client; compact?: boolean };

function sameSelection(a: NativePermissionSelection, b: NativePermissionSelection): boolean {
  if (a.kind !== b.kind) return false;
  if (a.kind === "follow_cli_default") return true;
  if (a.kind === "mode" && b.kind === "mode") return a.mode_id === b.mode_id;
  if (a.kind === "dimensions" && b.kind === "dimensions") {
    const ka = Object.keys(a.values);
    const kb = Object.keys(b.values);
    if (ka.length !== kb.length) return false;
    return ka.every((k) => a.values[k] === b.values[k]);
  }
  if (a.kind === "tool_set" && b.kind === "tool_set") {
    if (a.no_builtin_tools !== b.no_builtin_tools) return false;
    if (a.allowed_tools.length !== b.allowed_tools.length) return false;
    const sa = [...a.allowed_tools].sort();
    const sb = [...b.allowed_tools].sort();
    return sa.every((v, i) => v === sb[i]);
  }
  return false;
}

const EN_OPTION_DESC: Record<string, string> = {
  plan: "Read-only analysis & planning; no file edits or shell commands",
  manual: "Confirm file edits and shell commands via Legato Inbox",
  default: "Confirm file edits and shell commands via Legato Inbox",
  acceptEdits: "Auto-approve file edits; confirm shell commands via Inbox",
  "accept-edits": "Auto-approve file edits; confirm shell commands via Inbox",
  dontAsk: "Auto-deny unpermitted tools without pausing for prompts",
  bypassPermissions: "Skip all permission checks; full system access",
  bypass: "Skip all permission checks; full system access",
  yolo: "Skip all permission checks; full system access",
  auto: "Auto-approve safe tool operations within the workspace",
  "read-only": "Read-only workspace inspection",
  "workspace-write": "Read & write files within the workspace",
  "danger-full-access": "Unrestricted file and shell access",
  untrusted: "Require approval before running commands",
  "on-request": "Prompt when commands require elevated approval",
  never: "Never pause for interactive approval",
};

const EN_PRESET_TITLE: Record<string, string> = {
  read_only_strict: "read-only × untrusted",
  workspace_on_request: "workspace-write × on-request",
  workspace_untrusted: "workspace-write × untrusted",
  workspace_auto: "workspace-write × never",
  danger_full: "danger-full-access × never",
  chat_only: "Chat Only",
  read_only_tools: "Read-Only Tools",
  full_tools: "Full Tools",
};

const EN_PRESET_DESC: Record<string, string> = {
  read_only_strict: "Read-only inspection; approve before running any command",
  workspace_on_request: "Edit workspace files; prompt on elevated commands",
  workspace_untrusted: "Edit workspace files; approve every untrusted command",
  workspace_auto: "Auto-edit workspace and run commands without prompts",
  danger_full: "Unrestricted disk & shell access (trusted repos only)",
  chat_only: "Disable all built-in tools; conversation only",
  read_only_tools: "Enable read, grep, find, and ls only",
  full_tools: "Enable all 7 built-in tools (including bash, edit, write)",
};

function optionDisplayTitle(opt: NativePermissionOption): string {
  if (locale() === "en-US") return opt.native_label || opt.id;
  return opt.label;
}

function optionDisplayDescription(opt: NativePermissionOption): string {
  if (locale() === "en-US") {
    return EN_OPTION_DESC[opt.id] ?? (opt.description && !/[\u4e00-\u9fff]/.test(opt.description) ? opt.description : "");
  }
  return opt.description ?? "";
}

function presetDisplayTitle(preset: NativePermissionPreset): string {
  if (locale() === "en-US") return EN_PRESET_TITLE[preset.id] ?? preset.description ?? preset.id;
  return preset.label;
}

function presetDisplayDescription(preset: NativePermissionPreset): string {
  if (locale() === "en-US") {
    return EN_PRESET_DESC[preset.id] ?? (!/[\u4e00-\u9fff]/.test(preset.description) ? preset.description : "");
  }
  return preset.description;
}

function summarizeSelection(
  sel: NativePermissionSelection,
  schema: HarnessPermissionSchema | undefined,
): string {
  const isEn = locale() === "en-US";
  if (sel.kind === "follow_cli_default") {
    return tr("CLI 默认", "CLI Default");
  }
  if (sel.kind === "mode") {
    const opt = schema?.dimensions?.[0]?.options.find((o) => o.id === sel.mode_id);
    if (opt) return isEn ? opt.native_label || opt.id : opt.label;
    return sel.mode_id;
  }
  if (sel.kind === "dimensions") {
    const preset = schema?.presets.find((p) => sameSelection(p.selection, sel));
    if (preset) return isEn ? (EN_PRESET_TITLE[preset.id] ?? preset.description) : preset.label;
    const sb = sel.values["sandbox"] ?? "workspace-write";
    const ap = sel.values["approval_policy"] ?? "on-request";
    return `${sb} · ${ap}`;
  }
  const preset = schema?.presets.find((p) => sameSelection(p.selection, sel));
  if (preset) return isEn ? (EN_PRESET_TITLE[preset.id] ?? preset.label) : preset.label;
  if (sel.no_builtin_tools || !sel.allowed_tools.length) {
    return tr("仅对话", "Chat Only");
  }
  return tr(`${sel.allowed_tools.length} 个工具`, `${sel.allowed_tools.length} tools`);
}

function tierColor(tier: PermissionRiskTier, smartAssist: boolean, isOpen: boolean): string {
  if (tier === "full_access") return t().warning;
  if (tier === "auto_edit" || (tier === "interactive" && smartAssist) || isOpen) return t().primary;
  return t().muted;
}

function localizeLimitationNote(raw: string): string {
  if (locale() === "en-US" && raw.includes("Pi 内置工具")) {
    return "Pi built-in tools execute without per-tool approval prompts; control scope by enabling or disabling tools above.";
  }
  return raw;
}

/**
 * Schema-driven single-panel native permission popover for all 7 built-in Harnesses + custom ACP (`acp-*`).
 *
 * Strictly zero hardcoded per-harness branches: every option, preset, dimension, tool toggle,
 * risk confirmation gate, and capability note is rendered directly from `AgentInfo.permission_schema`
 * and `AgentInfo.capabilities`.
 */
export function Permission(props: Props) {
  const { c } = props;
  const open = signal(false);
  const pendingConfirm = signal<NativePermissionSelection | null>(null);
  const advancedOpen = signal(false);
  const activeMemberIdx = signal(0);
  const savedNotice = signal("");
  const grantState = signal<{ thread: string; rules: PolicyRule[]; error: string } | null>(null);
  const currentThread = () => v2ThreadUuidForSession(c.sid());
  const currentGrants = computed(() => {
    const state = grantState();
    return state?.thread === currentThread() ? state : null;
  });
  const sessionGrants = computed(() => currentGrants()?.rules ?? []);
  const revokingId = signal("");
  let grantsRequest = 0;

  async function refreshSessionGrants() {
    const request = ++grantsRequest;
    const thread = currentThread();
    if (!thread) {
      grantState.set(null);
      return;
    }
    const current = () => grantsRequest === request && currentThread() === thread;
    try {
      const rules = await v2PolicyListSessionGrants({ thread_id: thread });
      if (current()) grantState.set({ thread, rules, error: "" });
    } catch {
      if (current()) grantState.set({ thread, rules: sessionGrants(), error: tr(
        "未能刷新临时授权，请重新打开权限面板。", "Couldn’t refresh grants. Reopen permissions to retry.",
      ) });
    }
  }

  effect(() => {
    void c.sid();
    queueMicrotask(() => void refreshSessionGrants());
  });

  cleanup(
    onV2Push((kind) => {
      if (kind === "structural") void refreshSessionGrants();
    }),
  );

  function grantTargetText(tgt: PolicyTarget): string {
    if (tgt.kind === "command_exec") return [tgt.harness_id, tgt.cwd_glob].filter(Boolean).join(" · ");
    if (tgt.kind === "mcp_tool") return `MCP · ${tgt.server_id}`;
    return tgt.path_glob;
  }

  function grantTitle(grant: PolicyRule): string {
    const target = grant.target;
    if (target.kind === "command_exec" && target.harness_id) return target.command_pattern.replace(/\*$/, "");
    if (target.kind === "mcp_tool") return target.tool_pattern;
    return grant.name;
  }

  async function revokeGrant(ruleId: string) {
    const thread = currentThread();
    if (!thread || revokingId() || !sessionGrants().some((r) => r.id === ruleId)) return;
    revokingId.set(ruleId);
    try {
      await v2PolicyRevoke({ rule_id: ruleId });
      if (currentThread() === thread) await refreshSessionGrants();
    } catch {
      if (currentThread() === thread) grantState.set({ thread, rules: sessionGrants(), error: tr(
        "未能撤回临时授权，请重试。", "Couldn’t revoke this grant. Try again.",
      ) });
    } finally {
      revokingId.set("");
    }
  }

  function close() {
    fadeOut();
    open.set(false);
    pendingConfirm.set(null);
    advancedOpen.set(false);
    savedNotice.set("");
  }

  const editingHarness = () => {
    if (c.multi()) {
      const m = c.team()[activeMemberIdx()] ?? c.team()[c.index()] ?? c.team()[0];
      return m?.harness ?? c.target();
    }
    return c.target();
  };

  const schema = () => c.schemaFor(editingHarness());
  const caps = () => c.capabilitiesFor(editingHarness());
  const ctxKind = () => c.permissionContextKind();
  const currentSelection = () => c.nativePermissionFor(editingHarness(), ctxKind());
  const currentTier = (): PermissionRiskTier =>
    editingHarness() === "auto"
      ? c.choice().plan
        ? "read_only"
        : "interactive"
      : c.riskTierOf(editingHarness(), currentSelection());
  const currentSmartAssist = () => c.smartRiskAssistFor(editingHarness(), ctxKind());

  function applySelection(sel: NativePermissionSelection, requiresConfirm: boolean, keepOpen = false) {
    if (c.choice().plan && c.riskTierOf(editingHarness(), sel) !== "read_only") return;
    if (requiresConfirm && !pendingConfirm()) {
      if (c.policy()) {
        close();
        c.error.set(
          tr(
            "请先移除本次运行设置，再开启完全访问。",
            "Clear the active run policy before enabling Full Access.",
          ),
        );
        return;
      }
      pendingConfirm.set(sel);
      return;
    }
    pendingConfirm.set(null);
    savedNotice.set("");
    c.setNativePermission(sel, c.multi() ? editingHarness() : undefined);
    if (!keepOpen) close();
  }

  function updateCodexDimension(dimKey: string, nextVal: string) {
    const cur = currentSelection();
    const sc = schema();
    const baseValues: Record<string, string> =
      cur.kind === "dimensions"
        ? { ...cur.values }
        : {
            sandbox:
              sc?.dimensions.find((d) => d.key === "sandbox")?.default_option_id ??
              "workspace-write",
            approval_policy:
              sc?.dimensions.find((d) => d.key === "approval_policy")?.default_option_id ??
              "on-request",
          };
    baseValues[dimKey] = nextVal;
    const nextSel: NativePermissionSelection = { kind: "dimensions", values: baseValues };
    const nextTier = c.riskTierOf(editingHarness(), nextSel);
    applySelection(nextSel, nextTier === "full_access", true);
  }

  function togglePiTool(toolName: string, checked: boolean) {
    const cur = currentSelection();
    const allTools = schema()?.available_tools ?? [];
    const currentList =
      cur.kind === "tool_set"
        ? cur.no_builtin_tools
          ? []
          : cur.allowed_tools.slice()
        : allTools.slice();
    const set = new Set(currentList);
    if (checked) set.add(toolName);
    else set.delete(toolName);
    const ordered = allTools.filter((name) => set.has(name));
    const nextSel: NativePermissionSelection = {
      kind: "tool_set",
      allowed_tools: ordered,
      no_builtin_tools: ordered.length === 0,
    };
    const nextTier = c.riskTierOf(editingHarness(), nextSel);
    applySelection(nextSel, nextTier === "full_access", true);
  }

  async function saveAsDefault() {
    const ok = await c.rememberNativePermission(
      ctxKind(),
      c.multi() ? editingHarness() : undefined,
    );
    if (ok) {
      savedNotice.set(
        ctxKind() === "worktree"
          ? tr("已记为隔离 Worktree 默认", "Saved as Worktree default")
          : tr("已记为主工作区默认", "Saved as Workspace default"),
      );
    }
  }

  const triggerText = () => {
    if (c.choice().plan) return tr("仅计划 / 只读", "Plan · Read-Only");
    if (!c.multi() && c.target() === "auto") {
      return tr("按槽位权限", "Per-Slot");
    }
    const label = summarizeSelection(
      c.nativePermissionFor(c.target(), ctxKind()),
      c.schemaFor(c.target()),
    );
    if (c.multi()) {
      const shortName = nameOf(c.target()).replace(" Code", "");
      return `${shortName} · ${label}`;
    }
    return label;
  };

  const triggerTier = () =>
    c.target() === "auto"
      ? c.choice().plan
        ? ("read_only" as const)
        : ("interactive" as const)
      : c.riskTierOf(c.target(), c.nativePermissionFor(c.target(), ctxKind()));

  const triggerSmart = () =>
    c.target() !== "auto" && c.smartRiskAssistFor(c.target(), ctxKind());

  const autoSlotsPreview = () => {
    const cfg = v2CachedAutoRouting();
    const list: { label: string; harness: string; summary: string }[] = [];
    if (cfg?.default_slot?.enabled) {
      const h = cfg.default_slot.agent_id === "agy" ? "antigravity" : cfg.default_slot.agent_id;
      const sel = cfg.default_slot.native_permission ?? c.nativePermissionFor(h, ctxKind());
      list.push({
        label: cfg.default_slot.label || nameOf(h),
        harness: h,
        summary: summarizeSelection(sel, c.schemaFor(h)),
      });
    }
    for (const s of (cfg?.failover_chain ?? []).filter((x) => x.enabled).slice(0, 3)) {
      const h = s.agent_id === "agy" ? "antigravity" : s.agent_id;
      const sel = s.native_permission ?? c.nativePermissionFor(h, ctxKind());
      const lbl = s.label || nameOf(h);
      if (!list.some((x) => x.label === lbl)) {
        list.push({ label: lbl, harness: h, summary: summarizeSelection(sel, c.schemaFor(h)) });
      }
    }
    return list;
  };

  const singleSelectOptions = () => schema()?.dimensions?.[0]?.options ?? [];
  const codexSandboxDim = () => schema()?.dimensions?.find((d) => d.key === "sandbox");
  const codexApprovalDim = () => schema()?.dimensions?.find((d) => d.key === "approval_policy");
  const currentToolSet = (): string[] => {
    const sel = currentSelection();
    if (sel.kind === "tool_set") return sel.no_builtin_tools ? [] : sel.allowed_tools;
    return schema()?.available_tools ?? [];
  };

  return (
    <Popover
      open={open()}
      placement={c.sid() ? "top" : "bottom"}
      align="end"
      style={{ width: 356, padding: 10 }}
      onOpenChange={(e) => {
        if (e.open) {
          activeMemberIdx.set(c.multi() ? c.index() : 0);
          pendingConfirm.set(null);
          savedNotice.set("");
          open.set(true);
          void refreshSessionGrants();
        } else {
          close();
        }
      }}
      trigger={
        <ActionButton
          variant="ghost"
          size="sm"
          testID="access"
          accessibilityLabel={tr("本轮权限", "Turn permission")}
          style={[
            actionLayout.row,
            {
              ...row,
              gap: 5,
              paddingHorizontal: props.compact ? 8 : 7,
              height: props.compact ? 26 : 28,
              borderRadius: props.compact ? radii.inner : radii.button,
              backgroundColor:
                triggerTier() === "full_access"
                  ? t().warning + "16"
                  : triggerTier() === "auto_edit" || (triggerTier() === "interactive" && triggerSmart())
                    ? t().primary + "12"
                    : open()
                      ? t().hover
                      : "transparent",
            },
          ]}
          hoverStyle={{
            backgroundColor:
              triggerTier() === "full_access"
                ? t().warning + "22"
                : triggerTier() === "auto_edit"
                  ? t().primary + "1D"
                  : t().hover,
          }}
        >
          <If when={c.chatWidth() > 530 || props.compact}>
            <Icon
              name="shield_check"
              size={13.5}
              color={tierColor(triggerTier(), triggerSmart(), open())}
            />
          </If>
          <Text
            style={
              triggerTier() === "full_access"
                ? text(12.5, 500, t().warning)
                : triggerTier() === "auto_edit" || (triggerTier() === "interactive" && triggerSmart()) || open()
                  ? text(12.5, 500, t().primary)
                  : muted(12.5, 450)
            }
          >
            {triggerText()}
          </Text>
          <If when={sessionGrants().length > 0}>
            <View
              testID="session-grants-count-badge"
              style={{
                paddingHorizontal: 5,
                paddingVertical: 1,
                borderRadius: radii.tag,
                backgroundColor: t().primary + "1A",
              }}
            >
              <Text style={text(10.5, 600, t().primary)}>+{sessionGrants().length}</Text>
            </View>
          </If>
          <If when={props.compact}>
            <Icon
              name="chevron_down"
              size={11}
              color={tierColor(triggerTier(), triggerSmart(), open())}
            />
          </If>
        </ActionButton>
      }
    >
      <View testID="permission-popover" style={{ width: "100%", gap: 8 }}>
        {/* High-risk confirmation view (in-place, never steals window focus) */}
        <If when={!!pendingConfirm()}>
          <View style={{ width: "100%", padding: 4, gap: 12 }}>
            <View style={{ ...row, gap: 8, alignItems: "center" }}>
              <Icon name="circle_alert" size={16} color={t().warning} />
              <Text style={text(13, 600, t().ink)}>
                {tr("确认开启高权限模式", "Confirm High-Privilege Mode")}
              </Text>
            </View>
            <Text style={{ ...muted(12.5), lineHeight: 19 }}>
              {tr(
                "下一条消息将按原生高权限执行，可直接修改文件、运行命令或访问工作区外资源。仅对可信仓库启用。",
                "The next turn will run with full native permissions and can directly edit files or execute commands. Enable only for trusted repositories.",
              )}
            </Text>
            <View style={{ ...row, justifyContent: "flex-end", gap: 8 }}>
              <Button
                label={tr("取消", "Cancel")}
                action={() => pendingConfirm.set(null)}
              />
              <Button
                label={tr("确认允许本轮", "Allow This Turn")}
                action={() => {
                  const sel = pendingConfirm();
                  if (sel) applySelection(sel, false, false);
                }}
                primary
              />
            </View>
          </View>
        </If>

        {/* Main Schema-Driven Single Panel */}
        <If when={!pendingConfirm()}>
          {/* Context Header: Harness Name + Scope Pill (Workspace vs Worktree) */}
          <View
            style={{
              ...row,
              width: "100%",
              justifyContent: "space-between",
              alignItems: "center",
              gap: 8,
              paddingHorizontal: 4,
              paddingTop: 2,
              paddingBottom: 8,
              borderBottomWidth: 1,
              borderBottomColor: t().line,
            }}
          >
            <View style={{ ...row, gap: 6, alignItems: "center", flex: 1, minWidth: 0 }}>
              <If when={editingHarness() !== "auto"}>
                <AgentMark id={editingHarness()} size={14} />
              </If>
              <Text style={text(12.5, 600, t().ink)}>
                {editingHarness() === "auto"
                  ? tr("自动路由 · 按槽位权限", "Auto-Routing · Per-Slot")
                  : `${nameOf(editingHarness())} ${tr("原生权限", "Permissions")}`}
              </Text>
              <If when={!!schema()?.discovered_live}>
                <View
                  style={{
                    paddingHorizontal: 5,
                    paddingVertical: 1,
                    borderRadius: 4,
                    backgroundColor: t().primary + "16",
                    flexShrink: 0,
                  }}
                >
                  <Text style={text(10.5, 500, t().primary)}>
                    {tr("ACP 实时", "ACP Live")}
                  </Text>
                </View>
              </If>
            </View>
            <View
              style={{
                paddingHorizontal: 7,
                paddingVertical: 2,
                borderRadius: 5,
                backgroundColor: t().fill,
                flexShrink: 0,
              }}
            >
              <Text style={muted(11, 500)}>
                {c.choice().plan
                  ? tr("计划只读", "Plan Read-Only")
                  : ctxKind() === "worktree"
                    ? tr("隔离 Worktree", "Worktree")
                    : tr("主工作区", "Workspace")}
              </Text>
            </View>
          </View>

          {/* Multi-agent member switcher inside the same panel */}
          <If when={c.multi() && c.team().length > 1}>
            <View style={{ ...row, flexWrap: "wrap", gap: 4, paddingHorizontal: 4 }}>
              <Each of={c.team()} key="index">
                {(member, idx) => {
                  const selectedMember = () => activeMemberIdx() === idx();
                  return (
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      testID={"perm-member-" + idx()}
                      style={{
                        ...row,
                        gap: 5,
                        height: 24,
                        paddingHorizontal: 8,
                        borderRadius: radii.inner,
                        backgroundColor: selectedMember() ? t().primary + "18" : t().fill,
                      }}
                      onPress={() => {
                        activeMemberIdx.set(idx());
                        savedNotice.set("");
                      }}
                    >
                      <AgentMark id={member().harness} size={12} />
                      <Text
                        style={
                          selectedMember()
                            ? text(11.5, 600, t().primary)
                            : text(11.5, 500, t().ink)
                        }
                      >
                        {nameOf(member().harness).replace(" Code", "")}
                      </Text>
                    </ActionButton>
                  );
                }}
              </Each>
            </View>
          </If>

          {/* Case 0: Auto-Routing slot breakdown */}
          <If when={!c.multi() && editingHarness() === "auto"}>
            <View style={{ gap: 6, paddingHorizontal: 6, paddingVertical: 4 }}>
              <Text style={{ ...muted(12), lineHeight: 18 }}>
                {tr(
                  "自动路由会按实际命中的执行槽位与对应 Harness 原生权限执行；接力时自动防静默提权。",
                  "Auto-routing uses each matched slot's native Harness permissions and automatically guards against silent escalation on failover.",
                )}
              </Text>
              <Each of={autoSlotsPreview()} key={(item) => item.label}>
                {(slot) => (
                  <View
                    style={{
                      ...row,
                      justifyContent: "space-between",
                      alignItems: "center",
                      paddingVertical: 5,
                      paddingHorizontal: 8,
                      borderRadius: radii.inner,
                      backgroundColor: t().fill,
                    }}
                  >
                    <View style={{ ...row, gap: 6, alignItems: "center" }}>
                      <AgentMark id={slot().harness} size={13} />
                      <Text style={text(12, 500, t().ink)}>{slot().label}</Text>
                    </View>
                    <Text style={muted(11.5)}>{slot().summary}</Text>
                  </View>
                )}
              </Each>
              <ActionButton
                variant="ghost"
                size="sm"
                testID="open-auto-routing-from-perm"
                style={{ width: "100%", justifyContent: "flex-start", paddingHorizontal: 6, height: 28 }}
                onPress={() => {
                  close();
                  c.openSettings("auto_routing");
                }}
              >
                <Icon name="sliders_horizontal" size={13} color={t().primary} />
                <Text style={text(12, 500, t().primary)}>
                  {tr("管理自动路由槽位与接力链…", "Configure Auto-Routing Slots…")}
                </Text>
              </ActionButton>
            </View>
          </If>

          {/* Case 1 / 2 / 3: Concrete Harness Native Permission Schema */}
          <If when={c.multi() || editingHarness() !== "auto"}>
            <View style={{ width: "100%", gap: 3 }}>
              {/* Follow CLI Default (universal option when supported) */}
              <If when={!!schema()?.supports_follow_cli_default}>
                {(() => {
                  const isSelected = () => currentSelection().kind === "follow_cli_default";
                  return (
                    <ActionButton
                      variant="ghost"
                      size="sm"
                      testID="perm-follow-cli-default"
                      disabled={!!c.choice().plan}
                      style={{
                        width: "100%",
                        justifyContent: "space-between",
                        paddingHorizontal: 8,
                        paddingVertical: 7,
                        height: "auto",
                        borderRadius: radii.inner,
                        backgroundColor: isSelected() ? t().primary + "14" : "transparent",
                      }}
                      hoverStyle={{ backgroundColor: t().hover }}
                      onPress={() =>
                        applySelection(
                          { kind: "follow_cli_default" },
                          c.riskTierOf(editingHarness(), { kind: "follow_cli_default" }) ===
                            "full_access",
                        )
                      }
                    >
                      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                        <View style={{ ...row, justifyContent: "space-between", alignItems: "center", gap: 8 }}>
                          <Text
                            style={
                              isSelected()
                                ? text(12.5, 600, t().primary)
                                : text(12.5, 500, t().ink)
                            }
                          >
                            {tr("跟随 CLI 默认", "Follow CLI Default")}
                          </Text>
                          <If when={isSelected()}>
                            <Icon name="check" size={13} color={t().primary} />
                          </If>
                        </View>
                        <Text style={muted(11)}>
                          {locale() === "en-US"
                            ? "Respect local CLI config without overriding flags"
                            : schema()?.cli_default_summary ?? ""}
                        </Text>
                      </View>
                    </ActionButton>
                  );
                })()}
              </If>

              {/* SingleSelect Mode List (Claude / ACP / DSH / Custom ACP) */}
              <If when={schema()?.kind === "single_select"}>
                <Each of={singleSelectOptions()} key={(item) => item.id}>
                  {(opt) => {
                    const selObj = (): NativePermissionSelection => ({
                      kind: "mode",
                      mode_id: opt().id,
                    });
                    const isSelected = () => sameSelection(currentSelection(), selObj());
                    const isDisabled = () =>
                      !!(c.choice().plan && opt().risk_tier !== "read_only");
                    const desc = () => optionDisplayDescription(opt());
                    return (
                      <ActionButton
                        variant="ghost"
                        size="sm"
                        testID={"perm-mode-" + opt().id}
                        disabled={isDisabled()}
                        style={{
                          width: "100%",
                          justifyContent: "space-between",
                          paddingHorizontal: 8,
                          paddingVertical: 7,
                          height: "auto",
                          borderRadius: radii.inner,
                          backgroundColor: isSelected()
                            ? opt().requires_confirm
                              ? t().warning + "16"
                              : t().primary + "14"
                            : "transparent",
                        }}
                        hoverStyle={{ backgroundColor: t().hover }}
                        onPress={() => applySelection(selObj(), opt().requires_confirm)}
                      >
                        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                          <View
                            style={{
                              ...row,
                              justifyContent: "space-between",
                              alignItems: "center",
                              gap: 8,
                            }}
                          >
                            <View style={{ ...row, gap: 6, alignItems: "center", flex: 1, minWidth: 0 }}>
                              <Text
                                style={
                                  opt().requires_confirm
                                    ? text(12.5, isSelected() ? 600 : 500, t().warning)
                                    : isSelected()
                                      ? text(12.5, 600, t().primary)
                                      : text(12.5, 500, t().ink)
                                }
                              >
                                {optionDisplayTitle(opt())}
                              </Text>
                              <If when={locale() !== "en-US" && !!opt().native_label}>
                                <Text style={muted(11)}>{opt().native_label}</Text>
                              </If>
                            </View>
                            <If when={isSelected()}>
                              <Icon
                                name="check"
                                size={13}
                                color={opt().requires_confirm ? t().warning : t().primary}
                              />
                            </If>
                          </View>
                          <If when={!!desc()}>
                            <Text style={muted(11)}>{desc()}</Text>
                          </If>
                        </View>
                      </ActionButton>
                    );
                  }}
                </Each>
              </If>

              {/* MultiDimension Presets + Collapsible 2D Tuner (Codex) */}
              <If when={schema()?.kind === "multi_dimension"}>
                <Each of={schema()?.presets ?? []} key={(item) => item.id}>
                  {(preset) => {
                    const isSelected = () =>
                      sameSelection(currentSelection(), preset().selection);
                    const isDisabled = () =>
                      !!(c.choice().plan && preset().risk_tier !== "read_only");
                    const desc = () => presetDisplayDescription(preset());
                    return (
                      <ActionButton
                        variant="ghost"
                        size="sm"
                        testID={"perm-preset-" + preset().id}
                        disabled={isDisabled()}
                        style={{
                          width: "100%",
                          justifyContent: "space-between",
                          paddingHorizontal: 8,
                          paddingVertical: 7,
                          height: "auto",
                          borderRadius: radii.inner,
                          backgroundColor: isSelected()
                            ? preset().requires_confirm
                              ? t().warning + "16"
                              : t().primary + "14"
                            : "transparent",
                        }}
                        hoverStyle={{ backgroundColor: t().hover }}
                        onPress={() =>
                          applySelection(preset().selection, preset().requires_confirm)
                        }
                      >
                        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                          <View
                            style={{
                              ...row,
                              justifyContent: "space-between",
                              alignItems: "center",
                              gap: 8,
                            }}
                          >
                            <Text
                              style={
                                preset().requires_confirm
                                  ? text(12.5, isSelected() ? 600 : 500, t().warning)
                                  : isSelected()
                                    ? text(12.5, 600, t().primary)
                                    : text(12.5, 500, t().ink)
                              }
                            >
                              {presetDisplayTitle(preset())}
                            </Text>
                            <If when={isSelected()}>
                              <Icon
                                name="check"
                                size={13}
                                color={preset().requires_confirm ? t().warning : t().primary}
                              />
                            </If>
                          </View>
                          <If when={!!desc()}>
                            <Text style={muted(11)}>{desc()}</Text>
                          </If>
                        </View>
                      </ActionButton>
                    );
                  }}
                </Each>

                {/* Collapsible sandbox × approval_policy 2D micro-tuner */}
                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID="perm-codex-advanced-toggle"
                  style={{
                    ...row,
                    width: "100%",
                    justifyContent: "space-between",
                    paddingHorizontal: 8,
                    height: 28,
                    marginTop: 2,
                    borderRadius: radii.inner,
                  }}
                  onPress={() => advancedOpen.set(!advancedOpen())}
                >
                  <Text style={muted(11.5, 500)}>
                    {tr("双维微调 (sandbox × approval_policy)", "Fine-Tune (sandbox × approval_policy)")}
                  </Text>
                  <Icon
                    name={advancedOpen() ? "chevron_up" : "chevron_down"}
                    size={12}
                    color={t().muted}
                  />
                </ActionButton>
                <If when={advancedOpen()}>
                  <View
                    style={{
                      width: "100%",
                      padding: 10,
                      gap: 10,
                      borderRadius: radii.inner,
                      backgroundColor: t().fill,
                    }}
                  >
                    <If when={!!codexSandboxDim()}>
                      <Field>
                        <FieldLabel>
                          <Text>{tr("沙盒范围 · sandbox", "Sandbox")}</Text>
                        </FieldLabel>
                        <Select
                          size="md"
                          style={{ width: "100%" }}
                          triggerTestID="codex-sandbox-select"
                          accessibilityLabel="sandbox"
                          value={
                            currentSelection().kind === "dimensions"
                              ? (currentSelection() as { kind: "dimensions"; values: Record<string, string> }).values["sandbox"] ?? "workspace-write"
                              : codexSandboxDim()?.default_option_id ?? "workspace-write"
                          }
                          items={(codexSandboxDim()?.options ?? []).map((o) => ({
                            value: o.id,
                            title:
                              locale() === "en-US"
                                ? o.native_label || o.id
                                : `${o.label} · ${o.native_label}`,
                          }))}
                          onChange={(e) => {
                            if (e.value) updateCodexDimension("sandbox", e.value);
                          }}
                        />
                      </Field>
                    </If>
                    <If when={!!codexApprovalDim()}>
                      <Field>
                        <FieldLabel>
                          <Text>{tr("审批策略 · approval_policy", "Approval Policy")}</Text>
                        </FieldLabel>
                        <Select
                          size="md"
                          style={{ width: "100%" }}
                          triggerTestID="codex-approval-select"
                          accessibilityLabel="approval_policy"
                          value={
                            currentSelection().kind === "dimensions"
                              ? (currentSelection() as { kind: "dimensions"; values: Record<string, string> }).values["approval_policy"] ?? "on-request"
                              : codexApprovalDim()?.default_option_id ?? "on-request"
                          }
                          items={(codexApprovalDim()?.options ?? []).map((o) => ({
                            value: o.id,
                            title:
                              locale() === "en-US"
                                ? o.native_label || o.id
                                : `${o.label} · ${o.native_label}`,
                          }))}
                          onChange={(e) => {
                            if (e.value) updateCodexDimension("approval_policy", e.value);
                          }}
                        />
                      </Field>
                    </If>
                  </View>
                </If>
              </If>

              {/* ToolSet Presets + Collapsible Per-Tool Checkboxes (Pi) */}
              <If when={schema()?.kind === "tool_set"}>
                <Each of={schema()?.presets ?? []} key={(item) => item.id}>
                  {(preset) => {
                    const isSelected = () =>
                      sameSelection(currentSelection(), preset().selection);
                    const isDisabled = () =>
                      !!(c.choice().plan && preset().risk_tier !== "read_only");
                    const desc = () => presetDisplayDescription(preset());
                    return (
                      <ActionButton
                        variant="ghost"
                        size="sm"
                        testID={"perm-preset-" + preset().id}
                        disabled={isDisabled()}
                        style={{
                          width: "100%",
                          justifyContent: "space-between",
                          paddingHorizontal: 8,
                          paddingVertical: 7,
                          height: "auto",
                          borderRadius: radii.inner,
                          backgroundColor: isSelected()
                            ? preset().requires_confirm
                              ? t().warning + "16"
                              : t().primary + "14"
                            : "transparent",
                        }}
                        hoverStyle={{ backgroundColor: t().hover }}
                        onPress={() =>
                          applySelection(preset().selection, preset().requires_confirm)
                        }
                      >
                        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                          <View
                            style={{
                              ...row,
                              justifyContent: "space-between",
                              alignItems: "center",
                            }}
                          >
                            <Text
                              style={
                                preset().requires_confirm
                                  ? text(12.5, isSelected() ? 600 : 500, t().warning)
                                  : isSelected()
                                    ? text(12.5, 600, t().primary)
                                    : text(12.5, 500, t().ink)
                              }
                            >
                              {presetDisplayTitle(preset())}
                            </Text>
                            <If when={isSelected()}>
                              <Icon
                                name="check"
                                size={13}
                                color={preset().requires_confirm ? t().warning : t().primary}
                              />
                            </If>
                          </View>
                          <If when={!!desc()}>
                            <Text style={muted(11)}>{desc()}</Text>
                          </If>
                        </View>
                      </ActionButton>
                    );
                  }}
                </Each>

                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID="perm-toolset-advanced-toggle"
                  style={{
                    ...row,
                    width: "100%",
                    justifyContent: "space-between",
                    paddingHorizontal: 8,
                    height: 28,
                    marginTop: 2,
                    borderRadius: radii.inner,
                  }}
                  onPress={() => advancedOpen.set(!advancedOpen())}
                >
                  <Text style={muted(11.5, 500)}>
                    {tr(
                      `逐个勾选内置工具 (${currentToolSet().length}/${schema()?.available_tools.length ?? 0})`,
                      `Customize Built-In Tools (${currentToolSet().length}/${schema()?.available_tools.length ?? 0})`,
                    )}
                  </Text>
                  <Icon
                    name={advancedOpen() ? "chevron_up" : "chevron_down"}
                    size={12}
                    color={t().muted}
                  />
                </ActionButton>
                <If when={advancedOpen()}>
                  <View
                    style={{
                      ...row,
                      width: "100%",
                      flexWrap: "wrap",
                      gap: 10,
                      padding: 10,
                      borderRadius: radii.inner,
                      backgroundColor: t().fill,
                    }}
                  >
                    <Each of={schema()?.available_tools ?? []} key="index">
                      {(tool) => (
                        <Checkbox
                          testID={"perm-tool-" + tool()}
                          checked={currentToolSet().includes(tool())}
                          disabled={!!c.choice().plan}
                          onChange={(e) => togglePiTool(tool(), e.checked)}
                        >
                          {tool()}
                        </Checkbox>
                      )}
                    </Each>
                  </View>
                </If>
              </If>
            </View>

            {/* Honest Capability Limitation Note (purely driven by `AgentInfo.capabilities.permission_limitation_note`) */}
            <If when={!!caps()?.permission_limitation_note}>
              <View
                testID="perm-limitation-note"
                style={{
                  width: "100%",
                  paddingHorizontal: 10,
                  paddingVertical: 8,
                  borderRadius: radii.inner,
                  backgroundColor: t().fill,
                  gap: 2,
                }}
              >
                <Text style={{ ...muted(11), lineHeight: 16 }}>
                  {localizeLimitationNote(caps()?.permission_limitation_note ?? "")}
                </Text>
              </View>
            </If>

            {/* Orthogonal Smart Risk Assist toggle (DefaultRiskAnalyzer — decoupled from native modes) */}
            <If
              when={
                !!caps()?.tool_permissions &&
                currentTier() !== "read_only" &&
                !c.choice().plan
              }
            >
              <View
                style={{
                  ...row,
                  width: "100%",
                  justifyContent: "space-between",
                  alignItems: "center",
                  gap: 12,
                  paddingTop: 8,
                  paddingHorizontal: 4,
                  borderTopWidth: 1,
                  borderTopColor: t().line,
                }}
              >
                <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                  <Text style={text(12, 500, t().ink)}>
                    {tr("智能风控辅助", "Smart Risk Assist")}
                  </Text>
                  <Text style={muted(11)}>
                    {tr(
                      "自动放行安全只读与本地测试，高危命令强制拦截",
                      "Auto-allow safe reads & tests; always intercept destructive ops",
                    )}
                  </Text>
                </View>
                <Switch
                  testID="smart-risk-assist-switch"
                  size="sm"
                  checked={currentSmartAssist()}
                  accessibilityLabel={tr("智能风控辅助", "Smart Risk Assist")}
                  onChange={(e) =>
                    c.setSmartRiskAssist(
                      e.checked,
                      c.multi() ? editingHarness() : undefined,
                    )
                  }
                />
              </View>
            </If>

            {/* Phase 3: Active Session Temporary Grants (AllowSimilar) — inspect & 1-click revoke */}
            <If when={currentGrants()?.error}>
              <Text style={text(12, 500, t().danger)}>{currentGrants()?.error}</Text>
            </If>
            <If when={sessionGrants().length > 0}>
              <View
                testID="session-grants-section"
                style={{
                  width: "100%",
                  gap: 6,
                  paddingTop: 8,
                  paddingHorizontal: 4,
                  borderTopWidth: 1,
                  borderTopColor: t().line,
                }}
              >
                <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
                  <Text style={text(11.5, 600, t().ink)}>
                    {tr(
                      `本会话临时授权 (${sessionGrants().length})`,
                      `Session Grants (${sessionGrants().length})`,
                    )}
                  </Text>
                  <Text style={muted(10.5)}>
                    {tr("仅本会话生效", "Current thread only")}
                  </Text>
                </View>
                <View style={{ gap: 4 }}>
                  <Each of={sessionGrants()} key={(g) => g.id}>
                    {(grant) => (
                      <View
                        testID={"session-grant-row-" + grant().id}
                        style={{
                          ...row,
                          gap: 8,
                          paddingHorizontal: 8,
                          paddingVertical: 5,
                          borderRadius: radii.inner,
                          backgroundColor: t().fill,
                          alignItems: "center",
                        }}
                      >
                        <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                          <Text style={text(11.5, 520, t().ink)}>{grantTitle(grant())}</Text>
                          <Text style={{ ...muted(10.5), fontFamily: "Menlo" }}>
                            {grantTargetText(grant().target)}
                          </Text>
                        </View>
                        <ActionButton
                          variant="ghost"
                          size="xs"
                          testID={"session-grant-revoke-" + grant().id}
                          loading={revokingId() === grant().id}
                          onPress={() => void revokeGrant(grant().id)}
                          style={{ height: 22, paddingHorizontal: 6 }}
                        >
                          <Text style={text(11, 560, t().danger)}>{tr("撤回", "Revoke")}</Text>
                        </ActionButton>
                      </View>
                    )}
                  </Each>
                </View>
              </View>
            </If>

            {/* Scope-explicit Save as Default footer (Workspace vs Worktree separately persisted) */}
            <If
              when={
                !!c.cwd() &&
                !c.choice().plan &&
                currentTier() !== "full_access"
              }
            >
              <View
                style={{
                  width: "100%",
                  paddingTop: 6,
                  borderTopWidth: 1,
                  borderTopColor: t().line,
                }}
              >
                <ActionButton
                  variant="ghost"
                  size="sm"
                  testID="perm-save-default"
                  style={{
                    width: "100%",
                    justifyContent: "space-between",
                    paddingHorizontal: 8,
                    height: 30,
                    borderRadius: radii.inner,
                  }}
                  hoverStyle={{ backgroundColor: t().hover }}
                  onPress={() => void saveAsDefault()}
                >
                  <Text style={savedNotice() ? text(11.5, 500, t().primary) : muted(11.5, 500)}>
                    {savedNotice()
                      ? savedNotice()
                      : ctxKind() === "worktree"
                        ? tr("记为此项目隔离 Worktree 默认", "Save as Worktree Default")
                        : tr("记为此项目主工作区默认", "Save as Workspace Default")}
                  </Text>
                  <Icon
                    name={savedNotice() ? "check" : ctxKind() === "worktree" ? "git_branch" : "folder"}
                    size={13}
                    color={savedNotice() ? t().primary : t().muted}
                  />
                </ActionButton>
              </View>
            </If>
          </If>
        </If>
      </View>
    </Popover>
  );
}
