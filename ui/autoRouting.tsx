import {
  Button as ActionButton,
  Field,
  FieldLabel,
  Input,
  Select,
  Switch,
} from "nsh-longbridge";
import { View, Text, signal, computed, effect, cleanup } from "nsh";
import { actionLayout, radii } from "./design";
import { center, Icon, IconButton, muted, row, tabular, text, theme as t } from "./common";
import { InsetGroup, MetricPill, PageHeading, SectionEyebrow } from "./surfaces";
import { AgentMark } from "./agentMark";
import { type Agent, type Client } from "./client";
import { tr } from "./i18n/index.ts";
import type {
  AgentBinding,
  AutoRouteRule,
  AutoRoutingConfig,
  ExecutionSlot,
  FailoverPolicyMode,
  ProviderConfigView,
  RoutingGroupInfo,
  SlotCooldownInfo,
} from "./generated/protocol.ts";
import {
  onV2Push,
  v2AutoRoutingGet,
  v2AutoRoutingResetCooldown,
  v2AutoRoutingSet,
  v2ProviderList,
  v2RoutingList,
} from "./v2Bridge";

type Props = { c: Client };

type SlotOption = {
  key: string;
  slot: ExecutionSlot;
  title: string;
  group: string;
};

function daemonAgentId(uiId: string): string {
  return uiId === "antigravity" ? "agy" : uiId;
}

function uiAgentId(daemonId: string): string {
  return daemonId === "agy" ? "antigravity" : daemonId;
}

function slotCooldownKey(agentId: string, binding: AgentBinding): string {
  const aid = daemonAgentId(agentId);
  if (binding.mode === "native_official") {
    return `${aid}::native_official`;
  }
  return `${aid}::gateway::${binding.target_id}`;
}

function sourceDisplayName(
  binding: AgentBinding,
  providers: ProviderConfigView[],
  groups: RoutingGroupInfo[],
): string {
  if (binding.mode === "native_official") {
    return tr("官方登录", "Official");
  }
  if (binding.target_id.startsWith("route:")) {
    const gid = binding.target_id.slice(6);
    const grp = groups.find((g) => g.id === gid);
    return grp ? grp.name : binding.target_id;
  }
  const prov = providers.find((p) => p.id === binding.target_id);
  return prov ? prov.name : binding.target_id;
}

function agentDisplayName(daemonId: string, agents: Agent[]): string {
  const uiId = uiAgentId(daemonId);
  const found = agents.find((a) => a.id === uiId || daemonAgentId(a.id) === daemonId);
  if (found) return found.title;
  const fallback: Record<string, string> = {
    claude: "Claude Code",
    codex: "Codex CLI",
    agy: "Antigravity",
    kimi: "Kimi CLI",
    opencode: "OpenCode",
    dsh: "DeepSeek CLI",
    pi: "Pi Agent",
  };
  return fallback[daemonId] ?? daemonId;
}

function formatSlotTitle(
  slot: ExecutionSlot,
  agents: Agent[],
  providers: ProviderConfigView[],
  groups: RoutingGroupInfo[],
): string {
  const a = agentDisplayName(slot.agent_id, agents);
  const s = sourceDisplayName(slot.binding, providers, groups);
  return `${a} · ${s}`;
}

function policyDescription(mode: FailoverPolicyMode): string {
  switch (mode) {
    case "smart_tiered":
      return tr(
        "只读任务或在尚未改动文件前触发限额时自动无缝接力；写代码改到一半时暂停并弹出「带当前 Diff 一键接力」条，避免混写。",
        "Auto-fails over on read-only runs or before any file changes; pauses mid-write with a 1-click diff handoff bar.",
      );
    case "always_auto":
      return tr(
        "任意阶段触发 429 / 额度耗尽时一律自动按顺位接力，并自动保留快照检查点以便随时回滚。",
        "Always automatically fails over on quota or 429 limits while keeping checkpoints for instant rollback.",
      );
    case "manual_only":
      return tr(
        "永不自动切换执行者；触发限额时在对话流中提供一键接力按钮，由你确认后交接。",
        "Never switches automatically; shows a 1-click handoff button in the thread whenever a limit is hit.",
      );
  }
}

function formatCountdown(secs: number): string {
  const s = Math.max(0, Math.ceil(secs));
  if (s >= 3600) {
    const h = Math.floor(s / 3600);
    const m = Math.floor((s % 3600) / 60);
    return `${h}h ${m}m`;
  }
  if (s >= 60) {
    const m = Math.floor(s / 60);
    const rem = s % 60;
    return `${m}m ${String(rem).padStart(2, "0")}s`;
  }
  return `${s}s`;
}

export function AutoRoutingPanel(p: Props) {
  const { c } = p;
  const config = signal<AutoRoutingConfig>({
    default_slot: null,
    rules: [],
    failover_chain: [],
    failover_policy: "smart_tiered",
  });
  const cooldowns = signal<SlotCooldownInfo[]>([]);
  const cooldownFetchedAt = signal(Date.now());
  const nowMs = signal(Date.now());
  const providers = signal<ProviderConfigView[]>([]);
  const groups = signal<RoutingGroupInfo[]>([]);
  const saving = signal(false);
  const notice = signal("");

  // Add-failover-slot picker state
  const pendingChainKey = signal<string | null>(null);

  // Add/Edit-rule inline form state
  const showAddRule = signal(false);
  const editingRuleId = signal<string | null>(null);
  const ruleName = signal("");
  const ruleKeywords = signal("");
  const ruleAccess = signal<string>("all");
  const ruleTargetKey = signal<string | null>(null);

  const allAgents = computed(() =>
    c.data().hub.filter((a) => a.id !== "legato-demo"),
  );

  const slotCatalog = computed<SlotOption[]>(() => {
    const out: SlotOption[] = [];
    const agents = allAgents();
    const provs = providers().filter((x) => x.enabled);
    const grps = groups();

    // Sort installed/ready agents ahead of uninstalled ones
    const sortedAgents = [...agents].sort((a, b) => {
      const rank = (x: Agent) => (x.usable ? 0 : x.state === "login" ? 1 : 2);
      return rank(a) - rank(b);
    });

    for (const agent of sortedAgents) {
      const aid = daemonAgentId(agent.id);
      const nativeBinding: AgentBinding = { mode: "native_official" };
      const nativeKey = slotCooldownKey(aid, nativeBinding);
      out.push({
        key: nativeKey,
        slot: {
          id: nativeKey,
          label: `${agent.title} · ${tr("官方登录", "Official")}`,
          agent_id: aid,
          binding: nativeBinding,
          model: null,
          enabled: true,
        },
        title: `${agent.title} · ${tr("官方登录", "Official")}`,
        group: tr("官方订阅", "Official Subscriptions"),
      });
    }

    const gatewayAgents = sortedAgents.filter((a) => a.state !== "missing");
    const targetAgents = gatewayAgents.length > 0 ? gatewayAgents : sortedAgents.slice(0, 3);
    for (const agent of targetAgents) {
      const aid = daemonAgentId(agent.id);
      for (const prov of provs) {
        const b: AgentBinding = {
          mode: "legato_gateway",
          target_id: prov.id,
          default_model: prov.default_model ?? prov.models[0] ?? null,
        };
        const key = slotCooldownKey(aid, b);
        out.push({
          key,
          slot: {
            id: key,
            label: `${agent.title} · ${prov.name}`,
            agent_id: aid,
            binding: b,
            model: prov.default_model ?? prov.models[0] ?? null,
            enabled: true,
          },
          title: `${agent.title} · ${prov.name}`,
          group: tr("经 Legato 网关（API / Coding Plan）", "Via Legato Gateway"),
        });
      }
      for (const grp of grps) {
        const b: AgentBinding = {
          mode: "legato_gateway",
          target_id: `route:${grp.id}`,
          default_model: null,
        };
        const key = slotCooldownKey(aid, b);
        out.push({
          key,
          slot: {
            id: key,
            label: `${agent.title} · ${grp.name}`,
            agent_id: aid,
            binding: b,
            model: null,
            enabled: true,
          },
          title: `${agent.title} · ${grp.name}`,
          group: tr("经 Legato 网关容灾池", "Via Gateway Failover Pools"),
        });
      }
    }

    return out;
  });

  const slotSelectItems = computed(() =>
    slotCatalog().map((o) => ({
      value: o.key,
      title: o.title,
      group: o.group,
    })),
  );

  const defaultSlotItems = computed(() => [
    {
      value: "__auto_first__",
      title: tr("跟随本机首个就绪执行者（默认）", "First ready agent on this Mac (Default)"),
    },
    ...slotSelectItems(),
  ]);

  const currentDefaultKey = computed(() => {
    const def = config().default_slot;
    if (!def) return "__auto_first__";
    return slotCooldownKey(def.agent_id, def.binding);
  });

  const remainingChainItems = computed(() => {
    const existingKeys = new Set(
      config().failover_chain.map((s) => slotCooldownKey(s.agent_id, s.binding)),
    );
    return slotCatalog()
      .filter((o) => !existingKeys.has(o.key))
      .map((o) => ({ value: o.key, title: o.title, group: o.group }));
  });

  const cooldownByKey = computed(() => {
    const map = new Map<string, SlotCooldownInfo>();
    for (const cd of cooldowns()) map.set(cd.slot_key, cd);
    return map;
  });

  function liveRemainingSecs(cd?: SlotCooldownInfo): number {
    if (!cd) return 0;
    const elapsed = Math.max(0, (nowMs() - cooldownFetchedAt()) / 1000);
    return Math.max(0, Math.ceil(cd.cooldown_remaining_secs - elapsed));
  }

  effect(() => {
    const hasActive = cooldowns().some((x) => x.cooldown_remaining_secs > 0);
    if (!hasActive) return;
    const id = setInterval(() => {
      nowMs.set(Date.now());
    }, 1000);
    return () => clearInterval(id);
  });

  const policyItems: { value: FailoverPolicyMode; title: string }[] = [
    { value: "smart_tiered", title: tr("智能读写分级（推荐）", "Smart Read/Write Tiered (Recommended)") },
    { value: "always_auto", title: tr("始终自动接力", "Always Auto-Failover") },
    { value: "manual_only", title: tr("仅手动一键接力", "Manual 1-Click Offer Only") },
  ];

  const accessItems: { value: string; title: string }[] = [
    { value: "all", title: tr("全部模式", "All Modes") },
    { value: "read_only", title: tr("仅只读", "Read-Only") },
    { value: "write", title: tr("仅写代码", "Write Tasks") },
  ];

  async function reload() {
    try {
      const [ar, provRes, grpList] = await Promise.all([
        v2AutoRoutingGet(),
        v2ProviderList(),
        v2RoutingList(),
      ]);
      config.set(ar.config);
      cooldowns.set(ar.cooldowns);
      const ts = Date.now();
      cooldownFetchedAt.set(ts);
      nowMs.set(ts);
      providers.set(provRes.providers);
      groups.set(grpList);
    } catch (e) {
      notice.set((e as Error).message);
    }
  }

  queueMicrotask(() => void reload());
  cleanup(
    onV2Push((kind) => {
      if (kind === "structural") {
        queueMicrotask(() => void reload());
      }
    }),
  );

  async function persist(next: AutoRoutingConfig, msg?: string) {
    saving.set(true);
    try {
      const res = await v2AutoRoutingSet(next);
      config.set(res.config);
      cooldowns.set(res.cooldowns);
      const ts = Date.now();
      cooldownFetchedAt.set(ts);
      nowMs.set(ts);
      if (msg) notice.set(msg);
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      saving.set(false);
    }
  }

  function setDefaultSlotByKey(key: string) {
    if (key === "__auto_first__") {
      void persist({ ...config(), default_slot: null }, tr("已恢复默认首选策略", "Default slot reset"));
      return;
    }
    const found = slotCatalog().find((o) => o.key === key);
    if (!found) return;
    void persist(
      { ...config(), default_slot: found.slot },
      tr(`默认首选已设为 ${found.title}`, `Default slot set to ${found.title}`),
    );
  }

  function setPolicy(mode: FailoverPolicyMode) {
    void persist(
      { ...config(), failover_policy: mode },
      tr("已更新接力策略", "Failover policy updated"),
    );
  }

  function appendToChain() {
    const pickedKey = pendingChainKey() || remainingChainItems()[0]?.value;
    if (!pickedKey) return;
    const found = slotCatalog().find((o) => o.key === pickedKey);
    if (!found) return;
    const nextChain = [...config().failover_chain, found.slot];
    pendingChainKey.set(null);
    void persist(
      { ...config(), failover_chain: nextChain },
      tr(`已加入接力链：${found.title}`, `Added ${found.title} to failover chain`),
    );
  }

  function moveChainItem(index: number, delta: number) {
    const cur = [...config().failover_chain];
    const target = index + delta;
    if (target < 0 || target >= cur.length) return;
    const [item] = cur.splice(index, 1);
    cur.splice(target, 0, item);
    void persist({ ...config(), failover_chain: cur });
  }

  function removeChainItem(index: number) {
    const next = config().failover_chain.filter((_, i) => i !== index);
    void persist({ ...config(), failover_chain: next }, tr("已从接力链移除", "Removed from failover chain"));
  }

  function quickBuildDefaultChain() {
    const candidates = slotCatalog()
      .filter((o) => {
        const ag = allAgents().find((a) => daemonAgentId(a.id) === o.slot.agent_id);
        return ag && ag.state !== "missing";
      })
      .slice(0, 3)
      .map((o) => o.slot);
    if (candidates.length === 0) return;
    void persist(
      { ...config(), failover_chain: candidates },
      tr(`已自动编排 ${candidates.length} 个本机可用槽位`, `Populated ${candidates.length} local slots`),
    );
  }

  async function resetAllCooldowns(slotKey?: string) {
    try {
      const res = await v2AutoRoutingResetCooldown(slotKey);
      config.set(res.config);
      cooldowns.set(res.cooldowns);
      const ts = Date.now();
      cooldownFetchedAt.set(ts);
      nowMs.set(ts);
      notice.set(tr("已清除冷却状态", "Cooldowns cleared"));
    } catch (e) {
      notice.set((e as Error).message);
    }
  }

  function startEditRule(rule: AutoRouteRule) {
    editingRuleId.set(rule.id);
    ruleName.set(rule.name);
    ruleKeywords.set(rule.keywords.join(", "));
    ruleAccess.set(rule.access_filter ?? "all");
    const targetId = (b: AgentBinding) =>
      b.mode === "legato_gateway" ? b.target_id : "";
    const matched = slotCatalog().find(
      (o) =>
        o.slot.agent_id === rule.target.agent_id &&
        o.slot.binding.mode === rule.target.binding.mode &&
        targetId(o.slot.binding) === targetId(rule.target.binding),
    );
    ruleTargetKey.set(matched?.key ?? null);
    showAddRule.set(true);
  }

  function saveNewRule() {
    const name = ruleName().trim();
    const kws = ruleKeywords()
      .split(/[,，、\s]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    const key = ruleTargetKey() || slotCatalog()[0]?.key;
    const targetOpt = slotCatalog().find((o) => o.key === key);
    if (!name || !targetOpt) {
      notice.set(tr("请填写规则名称并选择目标槽位", "Enter a rule name and target slot"));
      return;
    }
    const editId = editingRuleId();
    const updatedRule: AutoRouteRule = {
      id: editId ?? `rule_${Date.now()}`,
      name,
      keywords: kws,
      access_filter: ruleAccess() === "all" ? null : ruleAccess(),
      target: targetOpt.slot,
      enabled: editId ? (config().rules.find((r) => r.id === editId)?.enabled ?? true) : true,
    };
    const nextRules = editId
      ? config().rules.map((r) => (r.id === editId ? updatedRule : r))
      : [...config().rules, updatedRule];
    editingRuleId.set(null);
    ruleName.set("");
    ruleKeywords.set("");
    ruleAccess.set("all");
    ruleTargetKey.set(null);
    showAddRule.set(false);
    void persist(
      { ...config(), rules: nextRules },
      editId
        ? tr(`已更新分流规则「${name}」`, `Updated routing rule "${name}"`)
        : tr(`已添加分流规则「${name}」`, `Added routing rule "${name}"`),
    );
  }

  function applyQuickRule(name: string, keywords: string[], agentId: string, accessFilter: string | null) {
    const found =
      slotCatalog().find((o) => o.slot.agent_id === agentId) ?? slotCatalog()[0];
    if (!found) return;
    const newRule: AutoRouteRule = {
      id: `rule_${Date.now()}_${agentId}`,
      name,
      keywords,
      access_filter: accessFilter,
      target: found.slot,
      enabled: true,
    };
    void persist(
      { ...config(), rules: [...config().rules, newRule] },
      tr(`已添加分流规则「${name}」`, `Added routing rule "${name}"`),
    );
  }

  function toggleRule(ruleId: string, on: boolean) {
    const next = config().rules.map((r) => (r.id === ruleId ? { ...r, enabled: on } : r));
    void persist({ ...config(), rules: next });
  }

  function removeRule(ruleId: string) {
    const next = config().rules.filter((r) => r.id !== ruleId);
    void persist({ ...config(), rules: next }, tr("已删除分流规则", "Routing rule removed"));
  }

  return (
    <View testID="auto-routing-panel" style={{ gap: 24 }}>
      {/* Header */}
      <View style={{ gap: 6 }}>
        <View style={{ ...row, gap: 8 }}>
          <View style={{ flex: 1, minWidth: 140 }}>
            <PageHeading title={tr("自动路由", "Auto-Routing")} />
          </View>
          <IconButton
            id="auto-routing-refresh"
            icon="rotate_ccw"
            size={15}
            label={tr("刷新路由与冷却状态", "Refresh Routing & Cooldowns")}
            action={() => void reload()}
          />
        </View>
        <Text style={muted(12)}>
          {tr(
            "选择「自动」时按规则与首选槽位派发；任意官方订阅或网关触发限额时，按接力链自动或一键带着上下文接管。",
            "Dispatches Auto runs by rules and preferred slot, then fails over seamlessly across subscriptions and gateways on quota limits.",
          )}
        </Text>
      </View>

      <If when={notice()}>
        <View style={{ ...row, justifyContent: "space-between", gap: 8, marginTop: -12 }}>
          <Text style={text(12, 480, t().primary)}>{notice()}</Text>
          <ActionButton variant="ghost" size="xs" onPress={() => notice.set("")}>
            {tr("关闭", "Dismiss")}
          </ActionButton>
        </View>
      </If>

      {/* Section 1: Default Preferred Slot & Task Dispatch Rules */}
      <View style={{ gap: 16 }}>
        <SectionEyebrow title={tr("默认首选槽位","Default Preferred Slot")}/>
        <InsetGroup>
          <View style={{ ...row, gap: 14, paddingHorizontal: 14, paddingVertical: 13, alignItems: "center", flexWrap: "wrap" }}>
            <View style={{ flex: 1, minWidth: 200, gap: 3 }}>
              <Text style={text(13.5, 540, t().ink)}>
                {tr("「自动」模式默认派发目标", "Default Target for Auto Mode")}
              </Text>
              <Text style={muted(12)}>
                {tr("未命中下方分流规则时，优先交给该执行者 + 算力来源处理。", "Used whenever no dispatch rule matches the current prompt.")}
              </Text>
            </View>
            <View style={{ width: 296, maxWidth: "100%" }}>
              <Select
                size="md"
                style={{ width: "100%" }}
                triggerTestID="auto-route-default-slot"
                accessibilityLabel={tr("默认首选槽位", "Default Preferred Slot")}
                value={currentDefaultKey()}
                items={defaultSlotItems()}
                onChange={(e) => {
                  if (e.value) setDefaultSlotByKey(e.value);
                }}
              />
            </View>
          </View>
        </InsetGroup>

        <View style={{ gap: 10 }}>
          <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
            <Text style={muted(12, 560)}>
              {tr(
                `任务分流规则 (${config().rules.length})`,
                `Dispatch Rules (${config().rules.length})`,
              )}
            </Text>
            <ActionButton
              variant="ghost"
              size="xs"
              testID="auto-route-add-rule-toggle"
              onPress={() => {
                if (showAddRule()) {
                  editingRuleId.set(null);
                  ruleName.set("");
                  ruleKeywords.set("");
                  ruleAccess.set("all");
                  showAddRule.set(false);
                } else {
                  editingRuleId.set(null);
                  showAddRule.set(true);
                }
              }}
            >
              {showAddRule() ? tr("取消", "Cancel") : tr("+ 添加规则", "+ Add Rule")}
            </ActionButton>
          </View>

          <If when={config().rules.length === 0 && !showAddRule()}>
            <View style={{ gap: 8 }}>
              <Text style={muted(12)}>
                {tr(
                  "可按任务关键词或读写权限自动指派不同官方订阅 / 网关（点击下方一键添加常用模板）：",
                  "Route tasks by keywords or read/write access (click a template to add):",
                )}
              </Text>
              <View style={{ ...row, flexWrap: "wrap", gap: 8 }}>
                <ActionButton
                  variant="outline"
                  size="sm"
                  testID="quick-rule-review"
                  onPress={() =>
                    applyQuickRule(
                      tr("架构评审", "Architecture Review"),
                      ["review", "架构", "设计", "评审"],
                      "claude",
                      "read_only",
                    )
                  }
                >
                  {tr("+ 架构评审 → Claude", "+ Review → Claude")}
                </ActionButton>
                <ActionButton
                  variant="outline"
                  size="sm"
                  testID="quick-rule-code"
                  onPress={() =>
                    applyQuickRule(
                      tr("编码与重构", "Coding & Refactor"),
                      ["重构", "refactor", "实现", "修复", "fix", "测试"],
                      "codex",
                      "write",
                    )
                  }
                >
                  {tr("+ 编码重构 → Codex", "+ Code → Codex")}
                </ActionButton>
                <ActionButton
                  variant="outline"
                  size="sm"
                  testID="quick-rule-docs"
                  onPress={() =>
                    applyQuickRule(
                      tr("文档与检索", "Docs & Research"),
                      ["文档", "总结", "调研", "docs"],
                      "agy",
                      null,
                    )
                  }
                >
                  {tr("+ 调研文档 → Antigravity", "+ Docs → Antigravity")}
                </ActionButton>
              </View>
            </View>
          </If>

          <If when={config().rules.length > 0}>
            <View style={{ borderTopWidth: 1, borderColor: t().line }}>
              <Each of={config().rules} key={(r) => r.id}>
                {(rule) => (
                  <View
                    testID={"auto-rule-row-" + rule().id}
                    style={{
                      ...row,
                      gap: 10,
                      minHeight: 54,
                      paddingVertical: 8,
                      borderBottomWidth: 1,
                      borderColor: t().line,
                    }}
                  >
                    <AgentMark id={uiAgentId(rule().target.agent_id)} size={22} />
                    <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                      <View style={{ ...row, gap: 8 }}>
                        <Text style={text(13, 550)}>{rule().name}</Text>
                        <Text style={muted(11)}>
                          → {formatSlotTitle(rule().target, allAgents(), providers(), groups())}
                        </Text>
                      </View>
                      <Text style={{ ...muted(11), numberOfLines: 1 }}>
                        {rule().keywords.length > 0
                          ? rule().keywords.join(" · ")
                          : tr("匹配所有提示词", "Matches all prompts")}
                        {rule().access_filter === "read_only"
                          ? tr(" · 仅只读", " · Read-Only")
                          : rule().access_filter === "write"
                            ? tr(" · 仅写代码", " · Write")
                            : ""}
                      </Text>
                    </View>
                    <Switch
                      testID={"rule-switch-" + rule().id}
                      checked={rule().enabled}
                      accessibilityLabel={rule().name}
                      onChange={(e) => toggleRule(rule().id, e.checked)}
                    />
                    <IconButton
                      id={"rule-edit-" + rule().id}
                      icon="square_pen"
                      size={14}
                      label={tr("编辑规则", "Edit rule")}
                      action={() => startEditRule(rule())}
                    />
                    <IconButton
                      id={"rule-delete-" + rule().id}
                      icon="x"
                      size={14}
                      label={tr("删除规则", "Delete rule")}
                      action={() => {
                        const rid = rule().id;
                        setTimeout(() => removeRule(rid), 0);
                      }}
                    />
                  </View>
                )}
              </Each>
            </View>
          </If>

          <If when={showAddRule()}>
            <View
              testID="auto-rule-editor"
              style={{
                gap: 12,
                padding: 14,
                borderRadius: radii.field,
                borderWidth: 1,
                borderColor: t().line,
                backgroundColor: t().fill,
              }}
            >
              <View style={{ ...row, gap: 10, alignItems: "flex-end" }}>
                <View style={{ flex: 1, minWidth: 0 }}>
                  <Field>
                    <FieldLabel><Text>{tr("规则名称", "Rule Name")}</Text></FieldLabel>
                    <Input
                      size="md"
                      cleanable={false}
                      testID="rule-name-input"
                      accessibilityLabel={tr("规则名称", "Rule Name")}
                      value={ruleName()}
                      placeholder={tr("例如：架构评审", "e.g. Architecture Review")}
                      onChange={(e) => ruleName.set(e.value)}
                    />
                  </Field>
                </View>
                <View style={{ width: 150 }}>
                  <Field>
                    <FieldLabel><Text>{tr("适用权限", "Access Scope")}</Text></FieldLabel>
                    <Select
                      size="md"
                      style={{ width: "100%" }}
                      triggerTestID="rule-access-select"
                      accessibilityLabel={tr("适用权限", "Access Scope")}
                      value={ruleAccess()}
                      items={accessItems}
                      onChange={(e) => {
                        if (e.value) ruleAccess.set(e.value);
                      }}
                    />
                  </Field>
                </View>
              </View>

              <Field>
                <FieldLabel><Text>{tr("触发关键词（空格或逗号分隔）", "Keywords (comma or space separated)")}</Text></FieldLabel>
                <Input
                  size="md"
                  cleanable={false}
                  testID="rule-keywords-input"
                  accessibilityLabel={tr("触发关键词", "Keywords")}
                  value={ruleKeywords()}
                  placeholder={tr("例如：review, 架构, 评审", "e.g. review, architecture, audit")}
                  onChange={(e) => ruleKeywords.set(e.value)}
                />
              </Field>

              <View style={{ ...row, gap: 10, alignItems: "flex-end" }}>
                <View style={{ flex: 1, minWidth: 0 }}>
                  <Field>
                    <FieldLabel><Text>{tr("目标槽位", "Target Slot")}</Text></FieldLabel>
                    <Select
                      size="md"
                      style={{ width: "100%" }}
                      triggerTestID="rule-target-select"
                      accessibilityLabel={tr("目标槽位", "Target Slot")}
                      value={ruleTargetKey() || slotCatalog()[0]?.key || null}
                      items={slotSelectItems()}
                      onChange={(e) => {
                        if (e.value) ruleTargetKey.set(e.value);
                      }}
                    />
                  </Field>
                </View>
                <ActionButton
                  variant="default"
                  size="md"
                  testID="rule-save-btn"
                  disabled={!ruleName().trim() || saving()}
                  onPress={saveNewRule}
                >
                  {tr("保存规则", "Save Rule")}
                </ActionButton>
              </View>
            </View>
          </If>
        </View>
      </View>

      {/* Section 2: Unified Cross-Subscription & Gateway Failover Chain */}
      <View style={{ gap: 14, paddingTop: 16, borderTopWidth: 1, borderColor: t().line }}>
        <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
          <SectionEyebrow title={tr("跨订阅与跨网关接力链（Failover Chain）", "Cross-Subscription & Gateway Failover Chain")} />
          <If when={cooldowns().length > 0}>
            <ActionButton
              variant="ghost"
              size="xs"
              testID="reset-all-cooldowns-btn"
              onPress={() => void resetAllCooldowns()}
            >
              {tr(`重置冷却 (${cooldowns().length})`, `Reset Cooldowns (${cooldowns().length})`)}
            </ActionButton>
          </If>
        </View>

        {/* 3 Tactile Radio Policy Cards (replaces stretched 740px dropdown) */}
        <View testID="failover-policy-select" style={{ ...row, gap: 10 }}>
          <Each of={policyItems} key={(it) => it.value}>
            {(pol) => {
              const active = () => config().failover_policy === pol().value;
              const iconName = () =>
                pol().value === "smart_tiered"
                  ? "shield_check"
                  : pol().value === "always_auto"
                    ? "sparkles"
                    : "inbox";
              const shortDesc = () =>
                pol().value === "smart_tiered"
                  ? tr("只读/未改文件自动接力，改码中途先弹出确认条。", "Auto on read-only; confirms mid-write with diff.")
                  : pol().value === "always_auto"
                    ? tr("任意阶段限额均自动接力，并自动保留回滚快照。", "Always auto-failover with instant rollback snapshot.")
                    : tr("永不自动切换，触发限额时在对话内一键确认接管。", "Never auto-switch; 1-click handoff prompt in chat.");
              return (
                <ActionButton
                  variant="ghost"
                  size="sm"
                  testID={"failover-policy-" + pol().value}
                  accessibilityLabel={pol().title}
                  selected={active()}
                  onPress={() => setPolicy(pol().value)}
                  style={[
                    actionLayout.stack,
                    {
                      flex: 1,
                      minWidth: 0,
                      overflow: "hidden",
                      borderRadius: radii.sheet,
                      borderWidth: active() ? 1.5 : 1,
                      borderColor: active() ? t().primary : t().line,
                      backgroundColor: active() ? t().faint : t().raised,
                    },
                  ]}
                  hoverStyle={{ borderColor: active() ? t().primary : t().border }}
                >
                  <View style={{ width: "100%", padding: 12, gap: 6, alignItems: "stretch" }}>
                    <View style={{ ...row, gap: 6, alignItems: "center" }}>
                      <Icon name={iconName()} size={14} color={active() ? t().primary : t().muted} />
                      <Text style={{ ...text(12.5, 600, t().ink), flex: 1, numberOfLines: 1 }}>
                        {pol().title.replace("（推荐）", "").replace(" (Recommended)", "")}
                      </Text>
                      <If when={active()}>
                        <Icon name="check" size={13} color={t().primary} />
                      </If>
                    </View>
                    <Text style={{ ...muted(11.5), lineHeight: 16, numberOfLines: 3 }}>
                      {shortDesc()}
                    </Text>
                  </View>
                </ActionButton>
              );
            }}
          </Each>
        </View>

        {/* Visual Connected Failover Pipeline Strip */}
        <If when={config().failover_chain.length > 0}>
          <View
            testID="failover-visual-pipeline"
            style={{
              ...row,
              gap: 6,
              flexWrap: "wrap",
              paddingHorizontal: 12,
              paddingVertical: 10,
              borderRadius: radii.sheet,
              borderWidth: 1,
              borderColor: t().line,
              backgroundColor: t().fill,
              alignItems: "center",
            }}
          >
            <Each of={config().failover_chain} key={(s) => s.id}>
              {(slot, idx) => {
                const key = () => slotCooldownKey(slot().agent_id, slot().binding);
                const cd = () => cooldownByKey().get(key());
                const remSecs = () => liveRemainingSecs(cd());
                const isCooling = () => !!cd() && remSecs() > 0;
                return (
                  <View style={{ ...row, gap: 6, alignItems: "center" }}>
                    <If when={idx() > 0}>
                      <Icon name="arrow_right" size={12} color={t().muted} />
                    </If>
                    <View
                      style={{
                        ...row,
                        gap: 6,
                        paddingHorizontal: 9,
                        paddingVertical: 5,
                        borderRadius: radii.round,
                        borderWidth: 1,
                        borderColor: isCooling() ? t().warning + "66" : t().border,
                        backgroundColor: t().raised,
                        alignItems: "center",
                      }}
                    >
                      <Text style={{ ...muted(10.5, 600), ...tabular }}>{idx() + 1}</Text>
                      <AgentMark id={uiAgentId(slot().agent_id)} size={13} />
                      <Text style={{ ...text(11.5, 540, t().ink), numberOfLines: 1 }}>
                        {formatSlotTitle(slot(), allAgents(), providers(), groups())}
                      </Text>
                      <If when={isCooling()}>
                        <MetricPill label={formatCountdown(remSecs())} tone="warning" mono />
                      </If>
                    </View>
                  </View>
                );
              }}
            </Each>
          </View>
        </If>

        <If when={config().failover_chain.length === 0}>
          <View
            style={{
              ...row,
              gap: 12,
              padding: 12,
              borderRadius: radii.field,
              borderWidth: 1,
              borderColor: t().line,
              backgroundColor: t().fill,
            }}
          >
            <View style={{ flex: 1, gap: 2 }}>
              <Text style={text(13, 520)}>
                {tr("尚未编排接力链", "No Failover Chain Configured")}
              </Text>
              <Text style={muted(12)}>
                {tr(
                  "例如：① Claude Code（官方登录）→ ② Codex CLI（官方登录）→ ③ Claude Code（Kimi Code 套餐）",
                  "e.g. 1. Claude Code (Official) → 2. Codex CLI (Official) → 3. Claude Code (Kimi Code)",
                )}
              </Text>
            </View>
            <ActionButton
              variant="outline"
              size="sm"
              testID="quick-populate-chain-btn"
              onPress={quickBuildDefaultChain}
            >
              {tr("一键编排本机槽位", "Auto-Fill Local Slots")}
            </ActionButton>
          </View>
        </If>

        <If when={config().failover_chain.length > 0}>
          <View style={{ borderTopWidth: 1, borderColor: t().line }}>
            <Each of={config().failover_chain} key={(s) => s.id}>
              {(slot, idx) => {
                const key = () => slotCooldownKey(slot().agent_id, slot().binding);
                const cd = () => cooldownByKey().get(key());
                const remSecs = () => liveRemainingSecs(cd());
                const isCooling = () => !!cd() && remSecs() > 0;
                return (
                  <View
                    testID={"failover-slot-row-" + idx()}
                    style={{
                      ...row,
                      gap: 10,
                      height: 54,
                      borderBottomWidth: 1,
                      borderColor: t().line,
                    }}
                  >
                    <View
                      style={{
                        ...center,
                        width: 22,
                        height: 22,
                        borderRadius: radii.round,
                        backgroundColor: t().fill,
                      }}
                    >
                      <Text style={muted(11, 600)}>{idx() + 1}</Text>
                    </View>
                    <AgentMark id={uiAgentId(slot().agent_id)} size={22} />
                    <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                      <Text style={{ ...text(13, 540), numberOfLines: 1 }}>
                        {formatSlotTitle(slot(), allAgents(), providers(), groups())}
                      </Text>
                      <Text style={{ ...muted(11), numberOfLines: 1 }}>
                        {isCooling()
                          ? tr(
                              `冷却中 · 剩余 ${formatCountdown(remSecs())}`,
                              `Cooling down · ${formatCountdown(remSecs())} left`,
                            )
                          : slot().binding.mode === "native_official"
                            ? tr("官方原生订阅通道", "Native Official Subscription")
                            : tr("Legato 隔离网关通道", "Scoped Legato Gateway")}
                      </Text>
                    </View>
                    <View style={{ ...row, gap: 5 }}>
                      <View
                        style={{
                          width: 6,
                          height: 6,
                          borderRadius: radii.round,
                          backgroundColor: isCooling() ? t().warning : t().success,
                        }}
                      />
                      <Text style={text(11, isCooling() ? 540 : 460, isCooling() ? t().warning : t().muted)}>
                        {isCooling() ? formatCountdown(remSecs()) : tr("就绪", "Ready")}
                      </Text>
                    </View>
                    <View style={{ ...row, gap: 2 }}>
                      <IconButton
                        id={"chain-up-" + idx()}
                        icon="arrow_up"
                        size={13}
                        label={tr("上移", "Move up")}
                        disabled={idx() === 0}
                        action={() => moveChainItem(idx(), -1)}
                      />
                      <IconButton
                        id={"chain-down-" + idx()}
                        icon="arrow_down"
                        size={13}
                        label={tr("下移", "Move down")}
                        disabled={idx() === config().failover_chain.length - 1}
                        action={() => moveChainItem(idx(), 1)}
                      />
                      <IconButton
                        id={"chain-remove-" + idx()}
                        icon="x"
                        size={13}
                        label={tr("移除", "Remove")}
                        action={() => {
                          const i = idx();
                          setTimeout(() => removeChainItem(i), 0);
                        }}
                      />
                    </View>
                  </View>
                );
              }}
            </Each>
          </View>
        </If>

        {/* Unified size="md" Add-to-Chain Bar */}
        <If when={remainingChainItems().length > 0}>
          <View style={{ ...row, gap: 8, alignItems: "center" }}>
            <View style={{ flex: 1, minWidth: 0 }}>
              <Select
                size="md"
                style={{ width: "100%" }}
                searchable
                triggerTestID="failover-add-slot-select"
                accessibilityLabel={tr("选择要加入接力链的槽位", "Select slot to add to failover chain")}
                searchPlaceholder={tr("搜索执行者或供应商…", "Search agent or provider…")}
                placeholder={tr("选择「执行者 · 算力来源」加入接力链…", "Choose Agent · Source to append…")}
                value={pendingChainKey() || remainingChainItems()[0]?.value || null}
                items={remainingChainItems()}
                onChange={(e) => pendingChainKey.set(e.value)}
              />
            </View>
            <ActionButton
              variant="outline"
              size="md"
              testID="failover-add-slot-btn"
              disabled={saving()}
              onPress={appendToChain}
            >
              {tr("加入接力链", "Add Slot")}
            </ActionButton>
          </View>
        </If>
      </View>
    </View>
  );
}
