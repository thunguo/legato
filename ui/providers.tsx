import {
  Badge,
  Button as ActionButton,
  Field,
  FieldLabel,
  Input,
  InputGroup,
  InputGroupAddon,
  InputGroupPasswordToggle,
  Select,
  Switch,
} from "nsh-longbridge";
import { View, Text, batch, signal, computed, cleanup } from "nsh";
import { actionLayout, design, radii } from "./design";
import { center, Icon, IconButton, muted, row, tabular, text, theme as t } from "./common";
import { MetricPill, PageHeading } from "./surfaces";
import { NavigationMenu, menuTrigger } from "./navigationMenu";
import { AgentMark } from "./agentMark";
import { Quiet } from "./agentChecks";
import { type Agent, type Client } from "./client";
import { tr } from "./i18n/index.ts";
import type {
  AgentBinding,
  BillingKind,
  BudgetScope,
  BudgetSummary,
  GatewayStatus,
  GatewayWireProtocol,
  LocalEngineInfo,
  ProviderConfigView,
  ProviderHealthInfo,
  ProviderPresetInfo,
  ProviderTestResult,
  ResourceGuardSnapshot,
  RoutingGroupInfo,
  RoutingStrategy,
} from "./generated/protocol.ts";
import {
  onV2Push,
  onV2ResourceUpdate,
  v2AgentBindingSet,
  v2AgentCliRollback,
  v2AgentCliSync,
  v2BudgetDelete,
  v2BudgetOverride,
  v2BudgetSummary,
  v2BudgetUpsert,
  v2CachedGatewayStatus,
  v2CachedResourceGuard,
  v2DetectLocalEngines,
  v2GatewayStatus,
  v2ProviderDelete,
  v2ProviderList,
  v2ProviderPresets,
  v2ProviderResetHealth,
  v2ProviderTest,
  v2ProviderUpsert,
  v2ResourceStatus,
  v2RoutingDelete,
  v2RoutingList,
  v2RoutingUpsert,
} from "./v2Bridge";

type Props = { c: Client };
type SubView =
  | { kind: "list" }
  | { kind: "provider"; editing: ProviderConfigView | null; preset: ProviderPresetInfo | null }
  | { kind: "routing" };

type PresetGroupKind = "cloud" | "coding_plan" | "local";

const cloudPrimaryIds = [
  "openrouter",
  "deepseek",
  "anthropic-relay",
  "openai-relay",
];

const codingPlanIds = [
  "kimi-coding",
  "glm-coding",
  "ark-coding",
  "minimax-coding",
];

const localPresetIds = ["ollama", "lmstudio"];

function presetGroupOf(id: string): PresetGroupKind {
  if (codingPlanIds.includes(id)) return "coding_plan";
  if (localPresetIds.includes(id)) return "local";
  return "cloud";
}

function isLocalPreset(id?: string | null): boolean {
  return !!id && localPresetIds.includes(id);
}

const presetMeta: Record<string, { zh: string; en: string; descZh: string; descEn: string; abbr: string; icon?: string }> = {
  openrouter: {
    zh: "OpenRouter",
    en: "OpenRouter",
    descZh: "单 Key 聚合全厂模型",
    descEn: "All major models, one key",
    abbr: "OR",
  },
  "kimi-coding": {
    zh: "Kimi Code 套餐",
    en: "Kimi Code Plan",
    descZh: "Coding Plan 跨工具通用",
    descEn: "Coding Plan for all harnesses",
    abbr: "KM",
    icon: "kimi",
  },
  "glm-coding": {
    zh: "智谱 GLM 套餐",
    en: "GLM Coding Plan",
    descZh: "Anthropic 协议直通 Coding Plan",
    descEn: "Anthropic-native Coding Plan",
    abbr: "GLM",
  },
  "ark-coding": {
    zh: "火山方舟套餐",
    en: "Ark Coding Plan",
    descZh: "多模型官方编程套餐",
    descEn: "Multi-model Coding Plan",
    abbr: "ARK",
  },
  "minimax-coding": {
    zh: "MiniMax 套餐",
    en: "MiniMax M Plan",
    descZh: "Anthropic 协议 + 缓存加速",
    descEn: "Anthropic protocol + caching",
    abbr: "MM",
  },
  ollama: {
    zh: "Ollama 本地模型",
    en: "Ollama (Local)",
    descZh: "127.0.0.1:11434 · 无需 Key",
    descEn: "127.0.0.1:11434 · No Key Required",
    abbr: "OL",
  },
  lmstudio: {
    zh: "LM Studio 本地",
    en: "LM Studio (Local)",
    descZh: "127.0.0.1:1234 · 无需 Key",
    descEn: "127.0.0.1:1234 · No Key Required",
    abbr: "LM",
  },
  deepseek: {
    zh: "DeepSeek",
    en: "DeepSeek",
    descZh: "DeepSeek Reasoner / Chat",
    descEn: "Reasoner & Chat API",
    abbr: "DS",
    icon: "deepseek",
  },
  "anthropic-relay": {
    zh: "Anthropic / 中转",
    en: "Anthropic / Relay",
    descZh: "Claude 官方或兼容中转",
    descEn: "Official or Anthropic relay",
    abbr: "CL",
    icon: "claude",
  },
  "openai-relay": {
    zh: "OpenAI / Responses",
    en: "OpenAI / Responses",
    descZh: "Codex 原生直通或中转",
    descEn: "Native Codex Responses API",
    abbr: "OA",
    icon: "codex",
  },
  gemini: {
    zh: "Google Gemini",
    en: "Google Gemini",
    descZh: "Gemini Developer API",
    descEn: "Gemini Developer API",
    abbr: "GM",
    icon: "antigravity",
  },
  "openai-compat": {
    zh: "通用中转站",
    en: "Custom OpenAI Relay",
    descZh: "One-API / New-API / 自建",
    descEn: "One-API, New-API, custom",
    abbr: "API",
  },
  moonshot: {
    zh: "Moonshot Kimi",
    en: "Moonshot Kimi",
    descZh: "月之暗面开放平台 API",
    descEn: "Moonshot Open Platform API",
    abbr: "KM",
    icon: "kimi",
  },
  zhipu: {
    zh: "智谱 GLM",
    en: "Zhipu GLM",
    descZh: "智谱按量开放平台",
    descEn: "Zhipu Pay-as-you-go API",
    abbr: "GLM",
  },
  siliconflow: {
    zh: "硅基流动 SiliconFlow",
    en: "SiliconFlow",
    descZh: "开源模型托管推理",
    descEn: "Hosted open models",
    abbr: "SF",
  },
  volcengine: {
    zh: "火山方舟 Ark",
    en: "Volcengine Ark",
    descZh: "字节跳动推理接入点",
    descEn: "Volcengine Ark endpoints",
    abbr: "ARK",
  },
};

const protocolShort: Record<GatewayWireProtocol, string> = {
  anthropic: "Anthropic",
  openai_chat: "OpenAI Chat",
  openai_responses: "Responses",
  gemini: "Gemini",
};

const protocolItems: { value: GatewayWireProtocol; title: string }[] = [
  { value: "openai_chat", title: "OpenAI Chat" },
  { value: "anthropic", title: "Anthropic" },
  { value: "openai_responses", title: "Responses" },
  { value: "gemini", title: "Gemini" },
];

const strategyLabels: Record<RoutingStrategy, { zh: string; en: string }> = {
  priority_order: { zh: "主备顺延", en: "Priority Failover" },
  round_robin: { zh: "轮询均衡", en: "Round Robin" },
  least_latency: { zh: "最低延迟", en: "Least Latency" },
};

function presetTitle(pre: ProviderPresetInfo): string {
  const m = presetMeta[pre.id];
  return m ? tr(m.zh, m.en) : pre.name;
}

function presetSubtitle(pre: ProviderPresetInfo): string {
  const m = presetMeta[pre.id];
  return m ? tr(m.descZh, m.descEn) : protocolLabel(pre.protocol);
}

function protocolLabel(p: GatewayWireProtocol): string {
  return protocolShort[p] ?? String(p);
}

function strategyLabel(s: RoutingStrategy): string {
  const entry = strategyLabels[s];
  return entry ? tr(entry.zh, entry.en) : String(s);
}

function shortHost(url: string): string {
  return url.replace(/^https?:\/\//, "").split("/")[0] || url;
}

function pairRows<T>(list: T[]): T[][] {
  const rows: T[][] = [];
  for (let i = 0; i < list.length; i += 2) {
    rows.push(list.slice(i, i + 2));
  }
  return rows;
}

function healthMeta(h?: ProviderHealthInfo): {
  color: string;
  label: string;
  unhealthy: boolean;
} {
  if (!h || h.state === "healthy") {
    const ms = h?.ewma_ttfb_ms ? `${h.ewma_ttfb_ms}ms` : "";
    return {
      color: t().success,
      label: ms ? `${tr("就绪", "Healthy")} · ${ms}` : tr("就绪", "Healthy"),
      unhealthy: false,
    };
  }
  if (h.state === "cooling_down") {
    return {
      color: t().warning,
      label: tr(`冷却 ${h.cooldown_remaining_secs}s`, `Cooldown ${h.cooldown_remaining_secs}s`),
      unhealthy: true,
    };
  }
  if (h.state === "circuit_open") {
    return {
      color: t().danger,
      label: tr(`熔断 ${h.cooldown_remaining_secs}s`, `Circuit ${h.cooldown_remaining_secs}s`),
      unhealthy: true,
    };
  }
  return { color: t().danger, label: tr("密钥无效", "Auth Invalid"), unhealthy: true };
}

function ProviderMark(p: { presetId?: string | null; name: string; protocol?: GatewayWireProtocol; size?: number }) {
  const sz = () => p.size ?? 28;
  const meta = () => (p.presetId ? presetMeta[p.presetId] : undefined);
  const iconName = () => {
    const m = meta();
    if (m) return m.icon;
    if (p.protocol === "anthropic") return "claude";
    if (p.protocol === "gemini") return "antigravity";
    return undefined;
  };
  const glyph = () => {
    const abbr = meta()?.abbr;
    if (abbr) return abbr;
    const cleaned = p.name.trim().replace(/[^A-Za-z0-9\u4e00-\u9fa5]/g, "");
    return cleaned.slice(0, 2).toUpperCase() || "API";
  };

  return (
    <View
      style={{
        ...center,
        width: sz(),
        height: sz(),
        borderRadius: radii.field,
        backgroundColor: t().fill,
        borderWidth: 1,
        borderColor: t().line,
        flexShrink: 0,
      }}
    >
      <If
        when={iconName()}
        else={
          <Text style={text(glyph().length >= 3 ? 9 : 11, 650, t().copy)}>{glyph()}</Text>
        }
      >
        <Icon name={iconName()!} size={Math.round(sz() * 0.58)} />
      </If>
    </View>
  );
}

function ProviderDetailView(p: {
  initial: ProviderConfigView | null;
  preset: ProviderPresetInfo | null;
  presets: ProviderPresetInfo[];
  agents: Agent[];
  health?: ProviderHealthInfo;
  onBack: () => void;
  onSaved: (note: string) => void;
  onDeleted: () => void;
  onResetHealth: (id: string) => void;
}) {
  const editing = !!p.initial;
  const presetId = signal<string | undefined>(p.initial?.preset_id ?? p.preset?.id ?? undefined);
  const name = signal(p.initial?.name ?? (p.preset ? presetTitle(p.preset) : ""));
  const protocol = signal<GatewayWireProtocol>(
    p.initial?.protocol ?? p.preset?.protocol ?? "openai_chat",
  );
  const baseUrl = signal(p.initial?.base_url ?? p.preset?.base_url ?? "");
  const apiKey = signal("");
  const models = signal<string[]>(p.initial?.models ?? p.preset?.default_models ?? []);
  const defaultModel = signal(
    p.initial?.default_model ?? p.preset?.default_models[0] ?? "",
  );
  const showAddModel = signal(false);
  const manualModel = signal("");
  const confirmDelete = signal(false);
  const bindTargets = signal<string[]>([]);
  const testing = signal(false);
  const saving = signal(false);
  const testResult = signal<ProviderTestResult | null>(null);
  const error = signal("");
  const presetMenu = menuTrigger();

  const installedAgents = computed(() =>
    p.agents.filter((a) => a.state !== "missing" && a.id !== "legato-demo"),
  );

  const modelItems = computed(() => {
    const list = [...models()];
    const cur = defaultModel().trim();
    if (cur && !list.includes(cur)) list.unshift(cur);
    return list.map((m) => ({ value: m, title: m }));
  });

  function applyPreset(pre: ProviderPresetInfo) {
    batch(() => {
      presetId.set(pre.id);
      name.set(presetTitle(pre));
      protocol.set(pre.protocol);
      baseUrl.set(pre.base_url);
      models.set([...pre.default_models]);
      defaultModel.set(pre.default_models[0] ?? "");
      testResult.set(null);
      error.set("");
    });
  }

  function addManualModel() {
    const val = manualModel().trim();
    if (!val) return;
    const list = models();
    if (!list.includes(val)) models.set([...list, val]);
    defaultModel.set(val);
    manualModel.set("");
    showAddModel.set(false);
  }

  function toggleBindAgent(agentId: string) {
    const cur = bindTargets();
    bindTargets.set(cur.includes(agentId) ? cur.filter((x) => x !== agentId) : [...cur, agentId]);
  }

  async function runTest() {
    const url = baseUrl().trim();
    if (!url) {
      error.set(tr("请先填写接口地址", "Enter a Base URL first"));
      return;
    }
    testing.set(true);
    error.set("");
    testResult.set(null);
    try {
      const res = await v2ProviderTest({
        id: p.initial?.id,
        protocol: protocol(),
        base_url: url,
        api_key: apiKey().trim() || undefined,
      });
      testResult.set(res);
      if (res.ok && res.models.length > 0) {
        models.set(res.models);
        if (!defaultModel().trim() || !res.models.includes(defaultModel().trim())) {
          defaultModel.set(res.models[0]);
        }
      } else if (!res.ok && res.error) {
        error.set(res.error);
      }
    } catch (e) {
      error.set((e as Error).message);
    } finally {
      testing.set(false);
    }
  }

  async function save() {
    const finalUrl = baseUrl().trim();
    if (!finalUrl) {
      error.set(tr("请填写接口地址 (Base URL)", "Base URL is required"));
      return;
    }
    const finalName = name().trim() || shortHost(finalUrl);
    saving.set(true);
    error.set("");
    try {
      const list = [...models()];
      const dm = defaultModel().trim();
      if (dm && !list.includes(dm)) list.unshift(dm);
      const saved = await v2ProviderUpsert({
        id: p.initial?.id,
        name: finalName,
        preset_id: presetId(),
        protocol: protocol(),
        base_url: finalUrl,
        api_key: apiKey().trim() || undefined,
        enabled: p.initial ? p.initial.enabled : true,
        models: list,
        default_model: dm || list[0] || undefined,
      });
      for (const aid of bindTargets()) {
        await v2AgentBindingSet(aid, {
          mode: "legato_gateway",
          target_id: saved.id,
          default_model: saved.default_model ?? saved.models[0] ?? null,
        });
      }
      const boundCount = bindTargets().length;
      p.onSaved(
        boundCount > 0
          ? tr(`已保存 ${saved.name} 并应用到 ${boundCount} 个执行者`, `Saved ${saved.name} and applied to ${boundCount} agent(s)`)
          : tr(`已保存 ${saved.name}`, `Saved ${saved.name}`),
      );
    } catch (e) {
      error.set((e as Error).message);
    } finally {
      saving.set(false);
    }
  }

  async function remove() {
    if (!p.initial) return;
    saving.set(true);
    try {
      await v2ProviderDelete(p.initial.id);
      p.onDeleted();
    } catch (e) {
      error.set((e as Error).message);
      saving.set(false);
    }
  }

  const hm = () => healthMeta(p.health);

  return (
    <View testID="provider-editor" style={{ gap: 20 }}>
      {/* Clean back header matching AgentChecks */}
      <View style={{ ...row, marginHorizontal: -8, gap: 8 }}>
        <Quiet
          id="provider-editor-cancel"
          icon="chevron_left"
          label={tr("供应商与网关", "Providers & Gateway")}
          action={p.onBack}
        />
        <View style={{ flex: 1 }} />
        <If when={!editing && p.presets.length > 0}>
          <ActionButton
            variant="ghost"
            size="sm"
            ref={presetMenu.ref}
            testID="provider-switch-preset"
            accessibilityLabel={tr("更换预设模板", "Choose Preset")}
            onPress={presetMenu.toggle}
            expanded={presetMenu.open()}
            style={[actionLayout.row, { ...row, gap: 5, paddingHorizontal: 8, height: 30 }]}
          >
            <Text style={muted(12, 500)}>{tr("切换模板", "Switch Preset")}</Text>
            <Icon name="chevron_down" size={12} />
          </ActionButton>
          <If when={presetMenu.open()}>
            <NavigationMenu
              trigger={presetMenu}
              align="end"
              width={252}
              items={(() => {
                const groups: { kind: PresetGroupKind; list: ProviderPresetInfo[] }[] = [
                  { kind: "cloud", list: p.presets.filter((x) => presetGroupOf(x.id) === "cloud") },
                  { kind: "coding_plan", list: p.presets.filter((x) => presetGroupOf(x.id) === "coding_plan") },
                  { kind: "local", list: p.presets.filter((x) => presetGroupOf(x.id) === "local") },
                ];
                return groups.flatMap((g, gi) =>
                  g.list.map((pre, pi) => ({
                    id: "preset-item-" + pre.id,
                    label: presetTitle(pre),
                    hint: g.kind === "local" ? tr("无需 Key", "No Key") : g.kind === "coding_plan" ? "Coding Plan" : protocolLabel(pre.protocol),
                    divider: gi > 0 && pi === 0,
                    selected: presetId() === pre.id,
                    action: () => applyPreset(pre),
                  })),
                );
              })()}
            />
          </If>
        </If>
      </View>

      {/* Branded Title Block matching AgentChecks */}
      <View style={{ ...row, gap: 14 }}>
        <ProviderMark
          presetId={presetId()}
          name={name() || tr("服务商", "API")}
          protocol={protocol()}
          size={40}
        />
        <View style={{ flex: 1, gap: 3 }}>
          <Text style={{ ...text(21, 580), letterSpacing: -0.4 }}>
            {name().trim() || (editing ? p.initial!.name : tr("新建自定义服务商", "New Provider"))}
          </Text>
          <View style={{ ...row, gap: 8, flexWrap: "wrap" }}>
            <Text style={muted(12)}>
              {tr(
                "密钥仅加密保存于本机，Legato 网关自动适配所有执行者协议。",
                "Encrypted locally. Legato Gateway adapts protocols for all agents.",
              )}
            </Text>
            <If when={editing && hm().unhealthy}>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="provider-reset-btn"
                onPress={() => p.onResetHealth(p.initial!.id)}
              >
                {tr("重置冷却", "Reset Health")}
              </ActionButton>
            </If>
          </View>
        </View>
      </View>

      {/* Unified size="md" Connection Form — Every Input, InputGroup, Select, and Button shares identical height & chrome! */}
      <View style={{ gap: 16, paddingTop: 16, borderTopWidth: 1, borderColor: t().line }}>
        <View style={{ ...row, gap: 12, alignItems: "flex-end" }}>
          <View style={{ flex: 1, minWidth: 0 }}>
            <Field>
              <FieldLabel><Text>{tr("服务商名称", "Provider Name")}</Text></FieldLabel>
              <Input
                size="md"
                cleanable={false}
                testID="provider-name-input"
                accessibilityLabel={tr("服务商名称", "Provider Name")}
                value={name()}
                placeholder={tr("例如：OpenRouter / 公司中转站", "e.g. OpenRouter / Team Relay")}
                onChange={(e) => name.set(e.value)}
              />
            </Field>
          </View>
          <View style={{ width: 184 }}>
            <Field>
              <FieldLabel><Text>{tr("接口协议", "Protocol")}</Text></FieldLabel>
              <Select
                size="md"
                style={{ width: "100%" }}
                triggerTestID="provider-protocol-select"
                accessibilityLabel={tr("接口协议", "Protocol")}
                value={protocol()}
                items={protocolItems}
                onChange={(e) => {
                  if (e.value) protocol.set(e.value as GatewayWireProtocol);
                }}
              />
            </Field>
          </View>
        </View>

        <Field>
          <FieldLabel><Text>{tr("接口地址 (Base URL)", "Base URL")}</Text></FieldLabel>
          <Input
            size="md"
            cleanable={false}
            testID="provider-url-input"
            accessibilityLabel="Base URL"
            value={baseUrl()}
            placeholder="https://openrouter.ai/api/v1"
            autoCorrect={false}
            onChange={(e) => baseUrl.set(e.value)}
          />
        </Field>

        <Field>
          <FieldLabel><Text>API Key</Text></FieldLabel>
          <View style={{ ...row, gap: 8, alignItems: "center" }}>
            <View style={{ flex: 1, minWidth: 0 }}>
              <InputGroup size="md">
                <Input
                  cleanable={false}
                  testID="provider-key-input"
                  accessibilityLabel="API Key"
                  masked
                  value={apiKey()}
                  placeholder={
                    editing && p.initial?.api_key_masked
                      ? tr(
                          `已加密保存 (${p.initial.api_key_masked})，留空保持不变`,
                          `Saved (${p.initial.api_key_masked}), leave blank to keep`,
                        )
                      : /^https?:\/\/(127\.0\.0\.1|localhost|\[::1\])/i.test(baseUrl().trim())
                        ? tr("本机引擎无需 API Key（留空即可）", "No API key needed for local engines")
                        : "sk-..."
                  }
                  autoCorrect={false}
                  onChange={(e) => apiKey.set(e.value)}
                />
                <InputGroupAddon align="inlineEnd">
                  <InputGroupPasswordToggle accessibilityLabel={tr("显示或隐藏密钥", "Toggle API Key Visibility")} />
                </InputGroupAddon>
              </InputGroup>
            </View>
            <ActionButton
              variant="outline"
              size="md"
              testID="provider-test-btn"
              accessibilityLabel={tr("测试连接并拉取模型", "Test Connection & Fetch Models")}
              loading={testing()}
              disabled={saving()}
              onPress={() => void runTest()}
            >
              {tr("测试连接", "Test")}
            </ActionButton>
          </View>
        </Field>

        <If when={testResult()}>
          {(res) => (
            <View testID="provider-test-result" style={{ ...row, gap: 8, marginTop: -6 }}>
              <Icon
                name={res().ok ? "check" : "circle_alert"}
                size={14}
                color={res().ok ? t().success : t().danger}
              />
              <Text style={text(12, 500, res().ok ? t().success : t().danger)}>
                {res().ok
                  ? tr(
                      `已连通 (${res().latency_ms}ms) · 自动发现 ${res().models.length} 个模型`,
                      `Connected (${res().latency_ms}ms) · Discovered ${res().models.length} models`,
                    )
                  : res().error || tr("无法连接到该地址", "Connection failed")}
              </Text>
            </View>
          )}
        </If>
      </View>

      {/* Unified size="md" Model Selection */}
      <View style={{ gap: 10, paddingTop: 16, borderTopWidth: 1, borderColor: t().line }}>
        <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
          <Text style={text(13, 550)}>
            {tr("默认模型", "Default Model")}
            {modelItems().length > 0
              ? tr(` · 共 ${modelItems().length} 个可用`, ` · ${modelItems().length} available`)
              : ""}
          </Text>
          <ActionButton
            variant="ghost"
            size="xs"
            testID="toggle-add-model"
            onPress={() => showAddModel.set(!showAddModel())}
          >
            {showAddModel() ? tr("收起", "Done") : tr("+ 添加模型 ID", "+ Add Model ID")}
          </ActionButton>
        </View>

        <If
          when={modelItems().length > 0}
          else={
            <Input
              size="md"
              cleanable={false}
              testID="provider-default-model-input"
              accessibilityLabel={tr("默认模型", "Default Model")}
              value={defaultModel()}
              placeholder={tr("例如：claude-sonnet-4-6（点击上方「测试连接」可自动拉取）", "e.g. claude-sonnet-4-6 (or click Test to auto-fetch)")}
              autoCorrect={false}
              onChange={(e) => defaultModel.set(e.value)}
            />
          }
        >
          <Select
            size="md"
            style={{ width: "100%" }}
            searchable
            triggerTestID="provider-default-model-select"
            accessibilityLabel={tr("选择默认模型", "Select Default Model")}
            searchPlaceholder={tr("搜索模型…", "Search models…")}
            value={defaultModel() || modelItems()[0]?.value || null}
            items={modelItems()}
            onChange={(e) => {
              if (e.value) defaultModel.set(e.value);
            }}
          />
        </If>

        <If when={showAddModel()}>
          <View style={{ ...row, gap: 8, alignItems: "center" }}>
            <View style={{ flex: 1, minWidth: 0 }}>
              <Input
                size="md"
                cleanable={false}
                testID="provider-add-model-input"
                accessibilityLabel={tr("自定义模型 ID", "Custom Model ID")}
                value={manualModel()}
                placeholder={tr("输入自定义模型 ID 后回车添加", "Enter model ID and press Return")}
                autoCorrect={false}
                onChange={(e) => manualModel.set(e.value)}
                onSubmit={addManualModel}
              />
            </View>
            <ActionButton
              variant="outline"
              size="md"
              testID="provider-add-model-btn"
              disabled={!manualModel().trim()}
              onPress={addManualModel}
            >
              {tr("添加", "Add")}
            </ActionButton>
          </View>
        </If>
      </View>

      {/* One-step optional Agent Binding when creating */}
      <If when={!editing && installedAgents().length > 0}>
        <View style={{ gap: 10, paddingTop: 16, borderTopWidth: 1, borderColor: t().line }}>
          <Text style={text(13, 550)}>
            {tr("保存后同时应用到执行者（可选）", "Apply to Agents on Save (Optional)")}
          </Text>
          <View style={{ ...row, flexWrap: "wrap", gap: 8 }}>
            <Each of={installedAgents()} key={(a) => a.id}>
              {(agent) => {
                const picked = () => bindTargets().includes(agent().id);
                return (
                  <ActionButton
                    variant={picked() ? "secondary" : "outline"}
                    size="sm"
                    testID={"apply-agent-" + agent().id}
                    onPress={() => toggleBindAgent(agent().id)}
                    style={[actionLayout.row, { ...row, gap: 6, height: 32, paddingHorizontal: 12 }]}
                  >
                    <AgentMark id={agent().id} size={15} />
                    <Text style={text(12, picked() ? 560 : 480)}>{agent().title}</Text>
                    <If when={picked()}>
                      <Icon name="check" size={12} color={t().primary} />
                    </If>
                  </ActionButton>
                );
              }}
            </Each>
          </View>
        </View>
      </If>

      <If when={error() && !testResult()}>
        <Text style={text(12, 480, t().danger)}>{error()}</Text>
      </If>

      {/* Footer Actions */}
      <View
        style={{
          ...row,
          gap: 10,
          paddingTop: 16,
          borderTopWidth: 1,
          borderColor: t().line,
        }}
      >
        <If when={editing}>
          <Quiet
            id="provider-delete-btn"
            label={confirmDelete() ? tr("确认删除服务商", "Confirm Delete") : tr("删除服务商", "Delete")}
            action={() => (confirmDelete() ? void remove() : confirmDelete.set(true))}
          />
        </If>
        <View style={{ flex: 1 }} />
        <Quiet label={tr("取消", "Cancel")} action={p.onBack} />
        <Quiet
          id="provider-save-btn"
          primary
          disabled={saving() || testing()}
          label={editing ? tr("保存更改", "Save Changes") : tr("保存服务商", "Save Provider")}
          action={() => void save()}
        />
      </View>
    </View>
  );
}

function FailoverPoolView(p: {
  providers: ProviderConfigView[];
  onBack: () => void;
  onSaved: () => void;
}) {
  const name = signal("");
  const strategy = signal<RoutingStrategy>("priority_order");
  const selectedIds = signal<string[]>(p.providers.slice(0, 2).map((x) => x.id));
  const saving = signal(false);
  const error = signal("");

  const strategyItems = computed(() =>
    (["priority_order", "round_robin", "least_latency"] as RoutingStrategy[]).map((s) => ({
      value: s,
      title: strategyLabel(s),
    })),
  );

  function toggleProvider(pid: string) {
    const cur = selectedIds();
    selectedIds.set(cur.includes(pid) ? cur.filter((x) => x !== pid) : [...cur, pid]);
  }

  async function save() {
    if (!name().trim()) {
      error.set(tr("请填写容灾池名称", "Enter a pool name"));
      return;
    }
    if (selectedIds().length < 2) {
      error.set(tr("请至少选择 2 个服务商", "Select at least 2 providers"));
      return;
    }
    saving.set(true);
    error.set("");
    try {
      await v2RoutingUpsert({
        name: name().trim(),
        strategy: strategy(),
        members: selectedIds().map((pid) => ({ provider_id: pid, model: null })),
      });
      p.onSaved();
    } catch (e) {
      error.set((e as Error).message);
    } finally {
      saving.set(false);
    }
  }

  return (
    <View testID="routing-group-editor" style={{ gap: 20 }}>
      <View style={{ ...row, marginHorizontal: -8 }}>
        <Quiet
          icon="chevron_left"
          label={tr("供应商与网关", "Providers & Gateway")}
          action={p.onBack}
        />
      </View>
      <View style={{ gap: 4 }}>
        <Text style={{ ...text(21, 580), letterSpacing: -0.4 }}>
          {tr("新建容灾池", "New Failover Pool")}
        </Text>
        <Text style={muted(12)}>
          {tr(
            "主服务商遇到 429 限流或异常时，网关在首字节前自动切换至备选节点。",
            "Automatically fails over before the first byte on 429 or upstream errors.",
          )}
        </Text>
      </View>

      <View style={{ ...row, gap: 12, paddingTop: 16, borderTopWidth: 1, borderColor: t().line, alignItems: "flex-end" }}>
        <View style={{ flex: 1, minWidth: 0 }}>
          <Field>
            <FieldLabel><Text>{tr("容灾池名称", "Pool Name")}</Text></FieldLabel>
            <Input
              size="md"
              cleanable={false}
              testID="routing-name-input"
              accessibilityLabel={tr("容灾池名称", "Pool Name")}
              value={name()}
              placeholder={tr("例如：主力高可用池", "e.g. Primary HA Pool")}
              onChange={(e) => name.set(e.value)}
            />
          </Field>
        </View>
        <View style={{ width: 184 }}>
          <Field>
            <FieldLabel><Text>{tr("调度方式", "Strategy")}</Text></FieldLabel>
            <Select
              size="md"
              style={{ width: "100%" }}
              triggerTestID="routing-strategy-select"
              accessibilityLabel={tr("调度方式", "Strategy")}
              value={strategy()}
              items={strategyItems()}
              onChange={(e) => {
                if (e.value) strategy.set(e.value as RoutingStrategy);
              }}
            />
          </Field>
        </View>
      </View>

      <View style={{ gap: 10 }}>
        <Text style={text(13, 550)}>{tr("按点击顺序排列主备节点", "Select members in priority order")}</Text>
        <View style={{ ...row, flexWrap: "wrap", gap: 8 }}>
          <Each of={p.providers} key={(x) => x.id}>
            {(prov) => {
              const idx = () => selectedIds().indexOf(prov().id);
              return (
                <ActionButton
                  variant={idx() >= 0 ? "secondary" : "outline"}
                  size="sm"
                  onPress={() => toggleProvider(prov().id)}
                >
                  {idx() >= 0 ? `${idx() + 1}. ${prov().name}` : prov().name}
                </ActionButton>
              );
            }}
          </Each>
        </View>
      </View>

      <If when={error()}>
        <Text style={text(12, 480, t().danger)}>{error()}</Text>
      </If>

      <View style={{ ...row, gap: 10, paddingTop: 16, borderTopWidth: 1, borderColor: t().line }}>
        <View style={{ flex: 1 }} />
        <Quiet label={tr("取消", "Cancel")} action={p.onBack} />
        <Quiet
          id="routing-save-btn"
          primary
          disabled={saving()}
          label={tr("创建容灾池", "Create Pool")}
          action={() => void save()}
        />
      </View>
    </View>
  );
}

function AgentSourceRow(p: {
  agent: Agent;
  providers: ProviderConfigView[];
  groups: RoutingGroupInfo[];
  onAddProvider: () => void;
  onChanged: (note: string) => void;
}) {
  const menu = menuTrigger();
  const busy = signal(false);
  const canGlobalSync = () => p.agent.id === "claude" || p.agent.id === "codex";
  const isGateway = () => p.agent.activeBinding?.mode === "legato_gateway";

  const currentLabel = () => {
    const b = p.agent.activeBinding;
    if (!b || b.mode === "native_official") {
      return tr("官方登录", "Official");
    }
    if (b.target_id.startsWith("route:")) {
      const gid = b.target_id.slice(6);
      const grp = p.groups.find((g) => g.id === gid);
      return grp ? grp.name : b.target_id;
    }
    const prov = p.providers.find((x) => x.id === b.target_id);
    return prov ? prov.name : b.target_id;
  };

  async function pickBinding(binding: AgentBinding) {
    busy.set(true);
    try {
      await v2AgentBindingSet(p.agent.id, binding);
      p.onChanged(
        binding.mode === "native_official"
          ? tr(`${p.agent.title} 已切回官方登录`, `${p.agent.title} set to Official`)
          : tr(
              `${p.agent.title} 已接入自定义网关（仅对 Legato 生效）`,
              `${p.agent.title} routed via Legato Gateway (scoped)`,
            ),
      );
    } catch (e) {
      p.onChanged((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function syncGlobal() {
    busy.set(true);
    try {
      const res = await v2AgentCliSync(p.agent.id);
      p.onChanged(res.message);
    } catch (e) {
      p.onChanged((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function rollbackGlobal() {
    busy.set(true);
    try {
      const res = await v2AgentCliRollback(p.agent.id);
      p.onChanged(res.message);
    } catch (e) {
      p.onChanged((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  const menuItems = () => {
    const items: {
      id: string;
      label: string;
      hint?: string;
      selected?: boolean;
      divider?: boolean;
      action: () => void;
    }[] = [
      {
        id: `bind-${p.agent.id}-native`,
        label: tr("官方登录（默认）", "Official Auth (Default)"),
        selected: !isGateway(),
        action: () => void pickBinding({ mode: "native_official" }),
      },
      ...p.providers
        .filter((x) => x.enabled)
        .map((prov, idx) => ({
          id: `bind-${p.agent.id}-${prov.id}`,
          label: prov.name,
          hint: protocolLabel(prov.protocol),
          divider: idx === 0,
          selected:
            p.agent.activeBinding?.mode === "legato_gateway" &&
            p.agent.activeBinding.target_id === prov.id,
          action: () =>
            void pickBinding({
              mode: "legato_gateway",
              target_id: prov.id,
              default_model: prov.default_model ?? prov.models[0] ?? null,
            }),
        })),
      ...p.groups.map((grp, idx) => ({
        id: `bind-${p.agent.id}-route-${grp.id}`,
        label: grp.name,
        hint: strategyLabel(grp.strategy),
        divider: idx === 0,
        selected:
          p.agent.activeBinding?.mode === "legato_gateway" &&
          p.agent.activeBinding.target_id === `route:${grp.id}`,
        action: () =>
          void pickBinding({
            mode: "legato_gateway",
            target_id: `route:${grp.id}`,
            default_model: null,
          }),
      })),
    ];

    if (p.providers.length === 0) {
      items.push({
        id: `bind-${p.agent.id}-add`,
        label: tr("添加新的 API 服务商…", "Add API Provider…"),
        divider: true,
        action: p.onAddProvider,
      });
    }

    if (canGlobalSync() && isGateway()) {
      items.push(
        {
          id: `cli-sync-${p.agent.id}`,
          label: tr("同步到本机终端 CLI 配置…", "Sync to Global CLI Config…"),
          hint: tr("自动备份", "With backup"),
          divider: true,
          action: () => void syncGlobal(),
        },
        {
          id: `cli-rollback-${p.agent.id}`,
          label: tr("从备份恢复本机 CLI 配置", "Restore CLI Backup"),
          action: () => void rollbackGlobal(),
        },
      );
    }

    return items;
  };

  return (
    <View
      testID={"binding-row-" + p.agent.id}
      style={{
        ...row,
        gap: 12,
        height: 52,
        borderBottomWidth: 1,
        borderColor: t().line,
      }}
    >
      <AgentMark id={p.agent.id} size={24} />
      <Text style={{ ...text(14, 510), flex: 1, numberOfLines: 1 }}>{p.agent.title}</Text>
      <If when={isGateway()}>
        <Text style={muted(11)}>{tr("隔离注入", "Scoped")}</Text>
      </If>
      <ActionButton
        variant="ghost"
        size="sm"
        ref={menu.ref}
        disabled={busy()}
        testID={"binding-pick-" + p.agent.id}
        accessibilityLabel={tr(`选择 ${p.agent.title} 的接入来源`, `Choose source for ${p.agent.title}`)}
        onPress={menu.toggle}
        expanded={menu.open()}
        style={[
          actionLayout.row,
          {
            ...row,
            gap: 6,
            paddingHorizontal: 10,
            height: 30,
            backgroundColor: isGateway() ? t().faint : t().fill,
            borderRadius: design.radius.button,
          },
        ]}
      >
        <If when={isGateway()}>
          <View style={{ width: 6, height: 6, borderRadius: radii.round, backgroundColor: t().primary }} />
        </If>
        <Text style={text(12, isGateway() ? 560 : 480, isGateway() ? t().primary : t().copy)}>
          {currentLabel()}
        </Text>
        <Icon name="chevron_down" size={12} />
      </ActionButton>
      <If when={menu.open()}>
        <NavigationMenu trigger={menu} align="end" width={240} items={menuItems()} />
      </If>
    </View>
  );
}

export function ProvidersPanel(p: Props) {
  const { c } = p;
  const gateway = signal<GatewayStatus | null>(v2CachedGatewayStatus());
  const presets = signal<ProviderPresetInfo[]>([]);
  const providers = signal<ProviderConfigView[]>([]);
  const health = signal<ProviderHealthInfo[]>([]);
  const groups = signal<RoutingGroupInfo[]>([]);
  const localEngines = signal<LocalEngineInfo[]>([]);
  const detectingLocal = signal(false);
  const view = signal<SubView>({ kind: "list" });
  const showMoreCloudPresets = signal(false);
  const showPresetCatalog = signal(false);
  const showAllAgents = signal(false);
  const notice = signal("");
  const budgetSummary = signal<BudgetSummary | null>(null);
  const resourceGuard = signal<ResourceGuardSnapshot | null>(v2CachedResourceGuard());
  const showAddBudget = signal(false);
  const budgetLabel = signal("");
  const budgetScope = signal<BudgetScope>("global");
  const budgetBilling = signal<BillingKind>("metered_api");
  const budgetLimitUsd = signal("25");
  const budgetBusy = signal(false);

  const healthById = computed(() => {
    const map = new Map<string, ProviderHealthInfo>();
    for (const h of health()) map.set(h.provider_id, h);
    return map;
  });

  const cloudPrimaryPresets = computed(() =>
    cloudPrimaryIds
      .map((id) => presets().find((x) => x.id === id))
      .filter((x): x is ProviderPresetInfo => !!x),
  );
  const cloudExtraPresets = computed(() =>
    presets().filter((x) => presetGroupOf(x.id) === "cloud" && !cloudPrimaryIds.includes(x.id)),
  );
  const cloudRows = computed(() =>
    pairRows(showMoreCloudPresets() ? [...cloudPrimaryPresets(), ...cloudExtraPresets()] : cloudPrimaryPresets()),
  );
  const codingPlanRows = computed(() =>
    pairRows(
      codingPlanIds
        .map((id) => presets().find((x) => x.id === id))
        .filter((x): x is ProviderPresetInfo => !!x),
    ),
  );
  const localRows = computed(() =>
    pairRows(
      localPresetIds
        .map((id) => presets().find((x) => x.id === id))
        .filter((x): x is ProviderPresetInfo => !!x),
    ),
  );

  const allAgents = computed(() =>
    c.data().hub.filter((a) => a.id !== "legato-demo"),
  );
  const activeAgents = computed(() =>
    allAgents().filter(
      (a) => a.state !== "missing" || a.activeBinding?.mode === "legato_gateway",
    ),
  );
  const missingAgents = computed(() =>
    allAgents().filter(
      (a) => a.state === "missing" && a.activeBinding?.mode !== "legato_gateway",
    ),
  );
  const shownAgents = computed(() =>
    showAllAgents() || activeAgents().length === 0 ? allAgents() : activeAgents(),
  );

  async function reload() {
    try {
      const [gw, pre, provRes, grpList, budSum, resGuard] = await Promise.all([
        v2GatewayStatus(),
        v2ProviderPresets(),
        v2ProviderList(),
        v2RoutingList(),
        v2BudgetSummary().catch(() => null),
        v2ResourceStatus().catch(() => null),
      ]);
      gateway.set(gw);
      presets.set(pre);
      providers.set(provRes.providers);
      health.set(provRes.health);
      groups.set(grpList);
      if (budSum) budgetSummary.set(budSum);
      if (resGuard) resourceGuard.set(resGuard);
    } catch (e) {
      notice.set((e as Error).message);
    }
  }

  async function saveBudgetPolicy() {
    const label = budgetLabel().trim();
    const usd = Number.parseFloat(budgetLimitUsd().trim());
    if (!label || !Number.isFinite(usd) || usd <= 0 || budgetBusy()) return;
    budgetBusy.set(true);
    try {
      await v2BudgetUpsert({
        scope: budgetScope(),
        label,
        billing_kind: budgetBilling(),
        monthly_limit_cents: Math.round(usd * 100),
        soft_warn_pct: 80,
        hard_stop_pct: 100,
        enabled: true,
      });
      budgetLabel.set("");
      showAddBudget.set(false);
      await reload();
      notice.set(tr(`已保存预算护栏「${label}」`, `Saved budget cap "${label}"`));
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      budgetBusy.set(false);
    }
  }

  async function deleteBudgetPolicy(id: string) {
    if (budgetBusy()) return;
    budgetBusy.set(true);
    try {
      await v2BudgetDelete(id);
      await reload();
      notice.set(tr("已删除预算护栏", "Budget policy deleted"));
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      budgetBusy.set(false);
    }
  }

  async function overrideIncident(incidentId: string) {
    if (budgetBusy()) return;
    budgetBusy.set(true);
    try {
      const res = await v2BudgetOverride({ incident_id: incidentId, extra_cents: 500 });
      budgetSummary.set(res.summary);
      notice.set(tr("已临时提额 +$5.00 并允许继续运行", "Added +$5.00 temporary override"));
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      budgetBusy.set(false);
    }
  }

  queueMicrotask(() => void reload());
  cleanup(
    onV2Push((kind) => {
      if (kind === "structural") {
        const cached = v2CachedGatewayStatus();
        if (cached) {
          gateway.set(cached);
          health.set(cached.health);
        }
        void v2BudgetSummary().then((s) => budgetSummary.set(s)).catch(() => {});
      }
    }),
  );
  cleanup(
    onV2ResourceUpdate((snap) => {
      resourceGuard.set(snap);
    }),
  );

  function openNew(preset: ProviderPresetInfo | null = null) {
    notice.set("");
    view.set({ kind: "provider", editing: null, preset });
  }

  function openEdit(prov: ProviderConfigView) {
    notice.set("");
    view.set({ kind: "provider", editing: prov, preset: null });
  }

  async function toggleEnabled(prov: ProviderConfigView, on: boolean) {
    try {
      await v2ProviderUpsert({
        id: prov.id,
        name: prov.name,
        preset_id: prov.preset_id ?? undefined,
        protocol: prov.protocol,
        base_url: prov.base_url,
        enabled: on,
        models: prov.models,
        default_model: prov.default_model ?? undefined,
        extra_headers: prov.extra_headers,
      });
      await reload();
    } catch (e) {
      notice.set((e as Error).message);
    }
  }

  async function resetHealth(id: string) {
    try {
      const gw = await v2ProviderResetHealth(id);
      gateway.set(gw);
      health.set(gw.health);
      notice.set(tr("已重置冷却与健康状态", "Provider health reset"));
    } catch (e) {
      notice.set((e as Error).message);
    }
  }

  async function detectLocal() {
    detectingLocal.set(true);
    try {
      const found = await v2DetectLocalEngines();
      localEngines.set(found);
      const runningCount = found.filter((e) => e.running).length;
      if (runningCount === 0) {
        notice.set(
          tr(
            "未检测到正在运行的本机 Ollama (11434) 或 LM Studio (1234)",
            "No running local Ollama (11434) or LM Studio (1234) detected",
          ),
        );
      } else {
        notice.set(
          tr(
            `已发现 ${runningCount} 个本机推理引擎，可直接一键接入`,
            `Detected ${runningCount} running local inference engine(s)`,
          ),
        );
      }
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      detectingLocal.set(false);
    }
  }

  async function quickAttachLocalEngine(eng: LocalEngineInfo) {
    try {
      await v2ProviderUpsert({
        name: eng.name,
        preset_id: eng.preset_id,
        protocol: eng.protocol,
        base_url: eng.base_url,
        enabled: true,
        models: eng.models,
        default_model: eng.models[0],
        extra_headers: {},
      });
      await reload();
      await c.refresh(true);
      notice.set(
        tr(
          `已接入本机 ${eng.name}（${eng.models.length} 个模型）`,
          `Connected local ${eng.name} (${eng.models.length} models)`,
        ),
      );
    } catch (e) {
      notice.set((e as Error).message);
    }
  }

  async function removeGroup(id: string) {
    try {
      await v2RoutingDelete(id);
      await reload();
      await c.refresh(true);
      notice.set(tr("已移除容灾池", "Failover pool removed"));
    } catch (e) {
      notice.set((e as Error).message);
    }
  }

  return (
    <View testID="providers-panel">
      <If when={view().kind === "provider"}>
        <ProviderDetailView
          initial={view().kind === "provider" ? (view() as Extract<SubView, { kind: "provider" }>).editing : null}
          preset={view().kind === "provider" ? (view() as Extract<SubView, { kind: "provider" }>).preset : null}
          presets={presets()}
          agents={allAgents()}
          health={
            view().kind === "provider" && (view() as Extract<SubView, { kind: "provider" }>).editing
              ? healthById().get((view() as Extract<SubView, { kind: "provider" }>).editing!.id)
              : undefined
          }
          onBack={() => view.set({ kind: "list" })}
          onSaved={(msg) => {
            view.set({ kind: "list" });
            notice.set(msg);
            queueMicrotask(() => void reload());
            void c.refresh(true);
          }}
          onDeleted={() => {
            view.set({ kind: "list" });
            notice.set(tr("已删除服务商", "Provider deleted"));
            queueMicrotask(() => void reload());
            void c.refresh(true);
          }}
          onResetHealth={(id) => void resetHealth(id)}
        />
      </If>

      <If when={view().kind === "routing"}>
        <FailoverPoolView
          providers={providers()}
          onBack={() => view.set({ kind: "list" })}
          onSaved={() => {
            view.set({ kind: "list" });
            notice.set(tr("容灾池已创建", "Failover pool created"));
            queueMicrotask(() => void reload());
          }}
        />
      </If>

      <If when={view().kind === "list"}>
        <View style={{ gap: 24 }}>
          {/* Clean Header matching AgentList */}
          <View style={{ gap: 6 }}>
            <View style={{ ...row, gap: 8 }}>
              <View style={{ flex: 1, minWidth: 140 }}>
                <PageHeading title={tr("供应商与网关", "Providers & Gateway")} />
              </View>
              <IconButton
                id="providers-refresh"
                icon="rotate_ccw"
                size={15}
                label={tr("刷新状态", "Refresh")}
                action={() => void reload()}
              />
              <Quiet
                id="providers-add"
                primary
                icon="plus"
                label={tr("添加服务商", "Add Provider")}
                action={() => openNew(null)}
              />
            </View>
            {/* Live Gateway Topology Strip: Agents -> Scoped Local Gateway -> Active Upstreams */}
            <View
              testID="gateway-status-strip"
              style={{
                ...row,
                gap: 10,
                paddingHorizontal: 14,
                paddingVertical: 11,
                borderRadius: radii.sheet,
                borderWidth: 1,
                borderColor: t().line,
                backgroundColor: t().raised,
                alignItems: "center",
                flexWrap: "wrap",
              }}
            >
              <View style={{ ...row, gap: 6, alignItems: "center" }}>
                <View style={{ ...row, gap: 3 }}>
                  <Each of={activeAgents().slice(0, 3)} key={(a) => a.id}>
                    {(a) => <AgentMark id={a().id} size={14} />}
                  </Each>
                </View>
                <Text style={{ ...text(12, 540, t().ink), ...tabular }}>
                  {tr(`${allAgents().length} 执行者`, `${allAgents().length} Agents`)}
                </Text>
              </View>
              <Icon name="arrow_right" size={12} color={t().muted} />
              <View
                style={{
                  ...row,
                  gap: 6,
                  paddingHorizontal: 10,
                  paddingVertical: 5,
                  borderRadius: radii.round,
                  borderWidth: 1,
                  borderColor: gateway()?.running ? t().success + "44" : t().warning + "44",
                  backgroundColor: t().fill,
                  alignItems: "center",
                }}
              >
                <View
                  style={{
                    width: 6,
                    height: 6,
                    borderRadius: radii.round,
                    backgroundColor: gateway()?.running ? t().success : t().warning,
                  }}
                />
                <Text style={text(12, 600, t().ink)}>
                  {gateway()?.running
                    ? tr("Legato 本地网关", "Legato Local Gateway")
                    : tr("正在启动网关…", "Starting Gateway…")}
                </Text>
                <If when={gateway()?.running}>
                  <Text style={{ ...muted(11), fontFamily: "Menlo", ...tabular }}>
                    {gateway()!.listen_url.replace("http://", "")}
                  </Text>
                </If>
              </View>
              <Icon name="arrow_right" size={12} color={t().muted} />
              <MetricPill
                icon="shield_check"
                tone={providers().filter((x) => x.enabled).length > 0 ? "primary" : "neutral"}
                label={
                  providers().filter((x) => x.enabled).length > 0
                    ? tr(
                        `${providers().filter((x) => x.enabled).length} 个活跃上游 · AES-256`,
                        `${providers().filter((x) => x.enabled).length} active upstream(s) · AES-256`,
                      )
                    : tr("官方订阅直连 · 零污染隔离", "Official direct · Scoped isolation")
                }
              />
            </View>
          </View>

          <If when={notice()}>
            <View style={{ ...row, justifyContent: "space-between", gap: 8, marginTop: -12 }}>
              <Text style={text(12, 480, t().primary)}>{notice()}</Text>
              <ActionButton variant="ghost" size="xs" onPress={() => notice.set("")}>
                {tr("关闭", "Dismiss")}
              </ActionButton>
            </View>
          </If>

          {/* Section 1: API Providers — Connected List (when populated) + 3-Group Presets (Cloud API / Coding Plan / Local Models) */}
          <View style={{ gap: 14 }}>
            <If when={localEngines().some((e) => e.running)}>
              <View style={{ gap: 6 }}>
                <Each of={localEngines().filter((e) => e.running)} key={(e) => e.preset_id}>
                  {(eng) => (
                    <View
                      testID={"local-engine-" + eng().preset_id}
                      style={{
                        ...row,
                        gap: 10,
                        height: 50,
                        paddingHorizontal: 12,
                        borderRadius: radii.field,
                        borderWidth: 1,
                        borderColor: t().line,
                        backgroundColor: t().fill,
                      }}
                    >
                      <ProviderMark
                        presetId={eng().preset_id}
                        name={eng().name}
                        protocol={eng().protocol}
                        size={26}
                      />
                      <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                        <View style={{ ...row, gap: 6 }}>
                          <Text style={text(13, 550)}>{eng().name}</Text>
                          <View style={{ width: 6, height: 6, borderRadius: radii.round, backgroundColor: t().success }} />
                          <Text style={muted(11)}>{eng().latency_ms}ms</Text>
                        </View>
                        <Text style={{ ...muted(11), numberOfLines: 1 }}>
                          {eng().models.length > 0
                            ? tr(`${eng().models.length} 个本地模型可用 · 无需 Key`, `${eng().models.length} local models ready · No Key`)
                            : `${eng().base_url} · ${tr("无需 Key", "No Key")}`}
                        </Text>
                      </View>
                      <ActionButton
                        variant="outline"
                        size="xs"
                        testID={"attach-local-" + eng().preset_id}
                        onPress={() => void quickAttachLocalEngine(eng())}
                      >
                        {tr("一键接入", "Connect")}
                      </ActionButton>
                    </View>
                  )}
                </Each>
              </View>
            </If>

            <If when={providers().length > 0}>
              <View style={{ gap: 8 }}>
                <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
                  <Text style={muted(12, 560)}>
                    {tr(`已接入的服务商 (${providers().length})`, `Connected Providers (${providers().length})`)}
                  </Text>
                  <View style={{ ...row, gap: 4 }}>
                    <If when={!showPresetCatalog()}>
                      <ActionButton
                        variant="ghost"
                        size="xs"
                        testID="detect-local-engines-inline-btn"
                        loading={detectingLocal()}
                        onPress={() => void detectLocal()}
                      >
                        {tr("探测本地模型", "Detect Local")}
                      </ActionButton>
                    </If>
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      testID="toggle-preset-catalog"
                      onPress={() => showPresetCatalog.set(!showPresetCatalog())}
                    >
                      {showPresetCatalog()
                        ? tr("收起预设模板", "Hide Presets")
                        : tr("浏览预设模板", "Browse Presets")}
                    </ActionButton>
                  </View>
                </View>

                <View style={{ borderTopWidth: 1, borderColor: t().line }}>
                  <Each of={providers()} key={(x) => x.id}>
                    {(prov) => {
                      const hm = () => healthMeta(healthById().get(prov().id));
                      return (
                        <View
                          testID={"provider-row-" + prov().id}
                          style={{
                            ...row,
                            gap: 12,
                            height: 58,
                            borderBottomWidth: 1,
                            borderColor: t().line,
                          }}
                        >
                          <ActionButton
                            variant="ghost"
                            size="sm"
                            testID={"provider-open-" + prov().id}
                            accessibilityLabel={prov().name}
                            onPress={() => openEdit(prov())}
                            style={[
                              actionLayout.row,
                              { ...row, flex: 1, minWidth: 0, height: 54, paddingHorizontal: 0, gap: 12 },
                            ]}
                          >
                            <ProviderMark
                              presetId={prov().preset_id}
                              name={prov().name}
                              protocol={prov().protocol}
                              size={28}
                            />
                            <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                              <View style={{ ...row, gap: 8 }}>
                                <Text style={{ ...text(14, 540), numberOfLines: 1 }}>{prov().name}</Text>
                                <Text style={muted(11)}>
                                  {isLocalPreset(prov().preset_id)
                                    ? tr("本地 · 无需 Key", "Local · No Key")
                                    : protocolLabel(prov().protocol)}
                                </Text>
                              </View>
                              <Text style={{ ...muted(12), numberOfLines: 1 }}>
                                {shortHost(prov().base_url)}
                                {prov().api_key_masked ? ` · ${prov().api_key_masked}` : ""}
                                {prov().models.length > 0
                                  ? ` · ${tr(`${prov().models.length} 个模型`, `${prov().models.length} models`)}`
                                  : ""}
                              </Text>
                            </View>
                            <View style={{ ...row, gap: 6 }}>
                              <View
                                style={{
                                  width: 6,
                                  height: 6,
                                  borderRadius: radii.round,
                                  backgroundColor: prov().enabled ? hm().color : t().border,
                                }}
                              />
                              <Text style={text(12, 460, hm().unhealthy ? hm().color : t().muted)}>
                                {hm().label}
                              </Text>
                            </View>
                            <Icon name="chevron_right" size={13} />
                          </ActionButton>
                          <Switch
                            testID={"provider-toggle-" + prov().id}
                            checked={prov().enabled}
                            accessibilityLabel={tr(`启用 ${prov().name}`, `Enable ${prov().name}`)}
                            onChange={(e) => void toggleEnabled(prov(), e.checked)}
                          />
                        </View>
                      );
                    }}
                  </Each>
                </View>
              </View>
            </If>

            <If when={providers().length === 0 || showPresetCatalog()}>
              <View testID="provider-preset-groups" style={{ gap: 18 }}>
                {/* Group 1: Cloud API */}
                <View testID="preset-group-cloud" style={{ gap: 8 }}>
                  <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
                    <Text style={muted(12, 560)}>{tr("云端 API", "Cloud API")}</Text>
                    <Text style={muted(11)}>
                      {tr("按量 API 或第三方中转站，经网关跨协议复用", "Pay-as-you-go APIs & relays via Gateway")}
                    </Text>
                  </View>
                  <Each of={cloudRows()} key={(pair) => pair.map((x) => x.id).join("-")}>
                    {(pair) => (
                      <View style={{ ...row, gap: 8 }}>
                        <Each of={pair()} key={(pre) => pre.id}>
                          {(pre) => (
                            <ActionButton
                              variant="outline"
                              size="sm"
                              testID={"quick-preset-" + pre().id}
                              accessibilityLabel={presetTitle(pre())}
                              onPress={() => {
                                const picked = pre();
                                setTimeout(() => openNew(picked), 0);
                              }}
                              style={[
                                actionLayout.row,
                                {
                                  ...row,
                                  flex: 1,
                                  minWidth: 0,
                                  height: 58,
                                  paddingHorizontal: 12,
                                  gap: 10,
                                  borderRadius: radii.field,
                                },
                              ]}
                            >
                              <ProviderMark
                                presetId={pre().id}
                                name={presetTitle(pre())}
                                protocol={pre().protocol}
                                size={28}
                              />
                              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                                <Text style={{ ...text(13, 550), numberOfLines: 1 }}>
                                  {presetTitle(pre())}
                                </Text>
                                <Text style={{ ...muted(11), numberOfLines: 1 }}>
                                  {presetSubtitle(pre())}
                                </Text>
                              </View>
                              <Icon name="chevron_right" size={12} />
                            </ActionButton>
                          )}
                        </Each>
                        <If when={pair().length === 1}>
                          <View style={{ flex: 1 }} />
                        </If>
                      </View>
                    )}
                  </Each>
                  <If when={cloudExtraPresets().length > 0}>
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      testID="toggle-more-presets"
                      onPress={() => showMoreCloudPresets.set(!showMoreCloudPresets())}
                      style={[actionLayout.row, { ...row, gap: 5, alignSelf: "flex-start" }]}
                    >
                      <Icon name={showMoreCloudPresets() ? "chevron_down" : "chevron_right"} size={12} />
                      <Text style={muted(12, 500)}>
                        {showMoreCloudPresets()
                          ? tr("收起更多云端 API", "Show fewer Cloud APIs")
                          : tr(
                              `展开其余 ${cloudExtraPresets().length} 个云端 API（Gemini、Kimi、智谱、硅基流动、火山方舟、通用中转站）`,
                              `Show ${cloudExtraPresets().length} more Cloud APIs`,
                            )}
                      </Text>
                    </ActionButton>
                  </If>
                </View>

                {/* Group 2: Coding Plan */}
                <View testID="preset-group-coding-plan" style={{ gap: 8 }}>
                  <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
                    <Text style={muted(12, 560)}>{tr("Coding Plan 编程套餐", "Coding Plans")}</Text>
                    <Text style={muted(11)}>
                      {tr("一份包月编程套餐跨全部执行者通用", "Use one monthly Coding Plan across all Harnesses")}
                    </Text>
                  </View>
                  <Each of={codingPlanRows()} key={(pair) => pair.map((x) => x.id).join("-")}>
                    {(pair) => (
                      <View style={{ ...row, gap: 8 }}>
                        <Each of={pair()} key={(pre) => pre.id}>
                          {(pre) => (
                            <ActionButton
                              variant="outline"
                              size="sm"
                              testID={"quick-preset-" + pre().id}
                              accessibilityLabel={presetTitle(pre())}
                              onPress={() => {
                                const picked = pre();
                                setTimeout(() => openNew(picked), 0);
                              }}
                              style={[
                                actionLayout.row,
                                {
                                  ...row,
                                  flex: 1,
                                  minWidth: 0,
                                  height: 58,
                                  paddingHorizontal: 12,
                                  gap: 10,
                                  borderRadius: radii.field,
                                },
                              ]}
                            >
                              <ProviderMark
                                presetId={pre().id}
                                name={presetTitle(pre())}
                                protocol={pre().protocol}
                                size={28}
                              />
                              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                                <Text style={{ ...text(13, 550), numberOfLines: 1 }}>
                                  {presetTitle(pre())}
                                </Text>
                                <Text style={{ ...muted(11), numberOfLines: 1 }}>
                                  {presetSubtitle(pre())}
                                </Text>
                              </View>
                              <Icon name="chevron_right" size={12} />
                            </ActionButton>
                          )}
                        </Each>
                        <If when={pair().length === 1}>
                          <View style={{ flex: 1 }} />
                        </If>
                      </View>
                    )}
                  </Each>
                </View>

                {/* Group 3: Local Models (No API Key Required) */}
                <View testID="preset-group-local" style={{ gap: 8 }}>
                  <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
                    <View style={{ ...row, gap: 8 }}>
                      <Text style={muted(12, 560)}>{tr("本地模型", "Local Models")}</Text>
                      <Badge variant="secondary">{tr("无需 Key", "No Key Required")}</Badge>
                    </View>
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      testID="detect-local-engines-btn"
                      loading={detectingLocal()}
                      onPress={() => void detectLocal()}
                    >
                      {tr("探测本地模型", "Detect Local Engines")}
                    </ActionButton>
                  </View>

                  <Each of={localRows()} key={(pair) => pair.map((x) => x.id).join("-")}>
                    {(pair) => (
                      <View style={{ ...row, gap: 8 }}>
                        <Each of={pair()} key={(pre) => pre.id}>
                          {(pre) => (
                            <ActionButton
                              variant="outline"
                              size="sm"
                              testID={"quick-preset-" + pre().id}
                              accessibilityLabel={presetTitle(pre())}
                              onPress={() => {
                                const picked = pre();
                                setTimeout(() => openNew(picked), 0);
                              }}
                              style={[
                                actionLayout.row,
                                {
                                  ...row,
                                  flex: 1,
                                  minWidth: 0,
                                  height: 58,
                                  paddingHorizontal: 12,
                                  gap: 10,
                                  borderRadius: radii.field,
                                },
                              ]}
                            >
                              <ProviderMark
                                presetId={pre().id}
                                name={presetTitle(pre())}
                                protocol={pre().protocol}
                                size={28}
                              />
                              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                                <Text style={{ ...text(13, 550), numberOfLines: 1 }}>
                                  {presetTitle(pre())}
                                </Text>
                                <Text style={{ ...muted(11), numberOfLines: 1 }}>
                                  {presetSubtitle(pre())}
                                </Text>
                              </View>
                              <Icon name="chevron_right" size={12} />
                            </ActionButton>
                          )}
                        </Each>
                        <If when={pair().length === 1}>
                          <View style={{ flex: 1 }} />
                        </If>
                      </View>
                    )}
                  </Each>
                </View>
              </View>
            </If>
          </View>

          {/* Section 2: Agent Execution Sources */}
          <View style={{ gap: 8 }}>
            <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
              <Text style={muted(12, 560)}>
                {tr("各执行者的模型来源", "Agent Model Sources")}
              </Text>
              <Text style={muted(11)}>
                {tr("默认沿用官方登录，切换仅在 Legato 内生效", "Official by default · Scoped to Legato")}
              </Text>
            </View>

            <View style={{ borderTopWidth: 1, borderColor: t().line }}>
              <Each of={shownAgents()} key={(a) => a.id}>
                {(agent) => (
                  <AgentSourceRow
                    agent={agent()}
                    providers={providers()}
                    groups={groups()}
                    onAddProvider={() => openNew(null)}
                    onChanged={(msg) => {
                      notice.set(msg);
                      void c.refresh(true);
                    }}
                  />
                )}
              </Each>
            </View>

            <If when={missingAgents().length > 0 && activeAgents().length > 0}>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="toggle-missing-agents"
                onPress={() => showAllAgents.set(!showAllAgents())}
                style={[actionLayout.row, { ...row, gap: 5, alignSelf: "flex-start" }]}
              >
                <Icon name={showAllAgents() ? "chevron_down" : "chevron_right"} size={12} />
                <Text style={muted(12, 500)}>
                  {showAllAgents()
                    ? tr("隐藏未安装工具", "Hide uninstalled tools")
                    : tr(
                        `显示其余 ${missingAgents().length} 个未安装工具`,
                        `Show ${missingAgents().length} uninstalled tool(s)`,
                      )}
                </Text>
              </ActionButton>
            </If>
          </View>

          {/* Wave 3: Two-Tier Budget Guardrails & Runtime Resource Guard */}
          <View
            testID="budget-guardrails-section"
            style={{
              gap: 12,
              paddingTop: 16,
              borderTopWidth: 1,
              borderColor: t().line,
            }}
          >
            <View style={{ ...row, justifyContent: "space-between", alignItems: "center", gap: 8 }}>
              <View style={{ gap: 2, flex: 1 }}>
                <Text style={text(14, 580)}>
                  {tr("预算护栏与资源守卫", "Budget Guardrails & Resource Guard")}
                </Text>
                <Text style={muted(12)}>
                  {tr(
                    "按量 API 达 80% 预警、100% 熔断；官方订阅仅做用量观测，绝不误停。",
                    "Metered API warns at 80% and halts at 100%; subscriptions are telemetry-only and never halted.",
                  )}
                </Text>
              </View>
              <ActionButton
                variant="outline"
                size="xs"
                testID="budget-add-toggle"
                onPress={() => showAddBudget.set(!showAddBudget())}
              >
                {showAddBudget() ? tr("收起表单", "Close") : tr("+ 新增护栏", "+ Add Cap")}
              </ActionButton>
            </View>

            {/* Compact Telemetry Strip */}
            <View
              testID="budget-telemetry-strip"
              style={{
                ...row,
                gap: 16,
                paddingHorizontal: 14,
                paddingVertical: 11,
                borderRadius: radii.field,
                borderWidth: 1,
                borderColor: t().line,
                backgroundColor: t().fill,
                flexWrap: "wrap",
                alignItems: "center",
              }}
            >
              <View style={{ gap: 2 }}>
                <Text style={muted(11)}>{tr("本月按量 API 支出", "Metered API Spend")}</Text>
                <Text style={{ ...text(14, 600, t().ink), ...tabular }}>
                  ${((budgetSummary()?.total_metered_spent_cents ?? 0) / 100).toFixed(2)}
                </Text>
              </View>
              <View style={{ width: 1, height: 24, backgroundColor: t().line }} />
              <View style={{ gap: 2 }}>
                <Text style={muted(11)}>{tr("订阅观测用量（永不熔断）", "Subscription Tokens (Never Halted)")}</Text>
                <Text style={{ ...text(14, 600, t().ink), ...tabular }}>
                  {(budgetSummary()?.total_subscription_tokens ?? 0).toLocaleString()} tok
                </Text>
              </View>
              <If when={resourceGuard()}>
                {(rg) => (
                  <View style={{ ...row, gap: 16, alignItems: "center", marginLeft: "auto" }}>
                    <View style={{ gap: 2 }}>
                      <Text style={muted(11)}>{tr("全局并发", "Concurrency")}</Text>
                      <Text style={{ ...text(13, 560, t().ink), ...tabular }}>
                        {rg().global_running} / {rg().global_limit}
                      </Text>
                    </View>
                    <View style={{ gap: 2 }}>
                      <Text style={muted(11)}>{tr("守护进程树内存", "Process RSS")}</Text>
                      <Text
                        style={{
                          ...text(13, 560, rg().rss_paused_runs.length > 0 ? t().warning : t().ink),
                          ...tabular,
                        }}
                      >
                        {rg().process_tree_rss_mb} / {rg().rss_limit_mb} MiB
                      </Text>
                    </View>
                    <If when={rg().caffeinate_active}>
                      <Badge variant="secondary">
                        {tr("防休眠已开启", "Awake Lock")}
                      </Badge>
                    </If>
                  </View>
                )}
              </If>
            </View>

            {/* Active Account-Scoped Rate-Limit Holds */}
            <If when={(resourceGuard()?.active_holds.length ?? 0) > 0}>
              <View style={{ borderTopWidth: 1, borderColor: t().line }}>
                <Each of={resourceGuard()!.active_holds} key={(h) => h.slot_key}>
                  {(hold) => {
                    const remainSec = () =>
                      Math.max(0, Math.ceil((hold().reset_at_ms - Date.now()) / 1000));
                    return (
                      <View
                        testID={"rate-limit-hold-" + hold().slot_key}
                        style={{
                          ...row,
                          gap: 10,
                          paddingVertical: 10,
                          borderBottomWidth: 1,
                          borderColor: t().line,
                          alignItems: "center",
                        }}
                      >
                        <Icon name="clock" size={14} color={t().warning} />
                        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                          <Text style={text(13, 540, t().warning)}>
                            {tr(
                              `限速退避中 · ${hold().slot_key}`,
                              `Rate-Limit Hold · ${hold().slot_key}`,
                            )}
                            {hold().account_scoped ? tr("（账号级隔离）", " (Account-scoped)") : ""}
                          </Text>
                          <Text style={muted(11.5)}>
                            {hold().reason} ·{" "}
                            {tr(`预计 ${remainSec()}s 后自动恢复`, `Auto-resumes in ~${remainSec()}s`)}
                          </Text>
                        </View>
                      </View>
                    );
                  }}
                </Each>
              </View>
            </If>

            {/* Active Budget Incidents with 1-Click +$5 Override */}
            <If when={(budgetSummary()?.active_incidents.length ?? 0) > 0}>
              <View style={{ borderTopWidth: 1, borderColor: t().line }}>
                <Each of={budgetSummary()!.active_incidents} key={(inc) => inc.id}>
                  {(inc) => (
                    <View
                      testID={"budget-incident-row-" + inc().id}
                      style={{
                        ...row,
                        gap: 10,
                        paddingVertical: 10,
                        borderBottomWidth: 1,
                        borderColor: t().line,
                        alignItems: "center",
                      }}
                    >
                      <Icon
                        name="circle_alert"
                        size={14}
                        color={inc().severity === "hard_stop" ? t().danger : t().warning}
                      />
                      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                        <Text
                          style={text(
                            13,
                            560,
                            inc().severity === "hard_stop" ? t().danger : t().warning,
                          )}
                        >
                          {inc().severity === "hard_stop"
                            ? tr("触发按量预算硬停", "Metered Budget Hard Stop")
                            : tr("达到按量预算预警线", "Metered Budget Warning")}
                        </Text>
                        <Text style={{ ...muted(12), ...tabular }}>
                          {tr(
                            `已消费 $${(inc().spent_cents / 100).toFixed(2)} / 上限 $${((inc().limit_cents + inc().override_cents) / 100).toFixed(2)}`,
                            `Spent $${(inc().spent_cents / 100).toFixed(2)} / Cap $${((inc().limit_cents + inc().override_cents) / 100).toFixed(2)}`,
                          )}
                        </Text>
                      </View>
                      <ActionButton
                        variant="outline"
                        size="xs"
                        testID={"budget-override-btn-" + inc().id}
                        disabled={budgetBusy()}
                        onPress={() => void overrideIncident(inc().id)}
                      >
                        {tr("+$5.00 提额续跑", "+$5.00 Override")}
                      </ActionButton>
                    </View>
                  )}
                </Each>
              </View>
            </If>

            {/* Configured Policies List */}
            <If when={(budgetSummary()?.policies.length ?? 0) > 0}>
              <View style={{ borderTopWidth: 1, borderColor: t().line }}>
                <Each of={budgetSummary()!.policies} key={(pol) => pol.id}>
                  {(pol) => (
                    <View
                      testID={"budget-policy-row-" + pol().id}
                      style={{
                        ...row,
                        gap: 10,
                        paddingVertical: 10,
                        borderBottomWidth: 1,
                        borderColor: t().line,
                        alignItems: "center",
                      }}
                    >
                      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                        <View style={{ ...row, gap: 8, alignItems: "center" }}>
                          <Text style={text(13, 540)}>{pol().label}</Text>
                          <Badge
                            variant={pol().billing_kind === "metered_api" ? "outline" : "secondary"}
                          >
                            {pol().billing_kind === "metered_api"
                              ? tr("按量硬顶", "Metered Cap")
                              : tr("订阅观测", "Sub Telemetry")}
                          </Badge>
                        </View>
                        <Text style={{ ...muted(11.5), ...tabular }}>
                          {pol().scope === "global"
                            ? tr("全局范围", "Global")
                            : pol().scope === "workspace"
                              ? tr("当前工作区", "Workspace")
                              : tr("单服务商", "Provider")}
                          {" · "}
                          {tr(
                            `月限 $${(pol().monthly_limit_cents / 100).toFixed(2)} · ${pol().soft_warn_pct}% 预警 / ${pol().hard_stop_pct}% 熔断`,
                            `$${(pol().monthly_limit_cents / 100).toFixed(2)}/mo · ${pol().soft_warn_pct}% warn / ${pol().hard_stop_pct}% stop`,
                          )}
                        </Text>
                      </View>
                      <IconButton
                        id={"budget-delete-btn-" + pol().id}
                        icon="x"
                        size={14}
                        label={tr("删除护栏", "Delete Cap")}
                        action={() => void deleteBudgetPolicy(pol().id)}
                      />
                    </View>
                  )}
                </Each>
              </View>
            </If>

            {/* Collapsible Add Budget Policy Form (Golden Gate size="md" uniform) */}
            <If when={showAddBudget()}>
              <View
                testID="budget-add-form"
                style={{
                  gap: 12,
                  paddingTop: 12,
                  borderTopWidth: 1,
                  borderColor: t().line,
                }}
              >
                <View style={{ ...row, gap: 12, alignItems: "flex-start" }}>
                  <View style={{ flex: 1 }}>
                    <Field>
                      <FieldLabel>
                        <Text>{tr("护栏名称", "Policy Name")}</Text>
                      </FieldLabel>
                      <Input
                        size="md"
                        testID="budget-label-input"
                        accessibilityLabel={tr("护栏名称", "Policy name")}
                        placeholder={tr("例如：OpenRouter 月度按量上限", "e.g. OpenRouter Monthly Cap")}
                        value={budgetLabel()}
                        onChange={({ value }) => budgetLabel.set(value)}
                      />
                    </Field>
                  </View>
                  <View style={{ width: 132 }}>
                    <Field>
                      <FieldLabel>
                        <Text>{tr("月度上限 (USD)", "Monthly Cap (USD)")}</Text>
                      </FieldLabel>
                      <Input
                        size="md"
                        testID="budget-limit-input"
                        accessibilityLabel={tr("月度上限美元", "Monthly cap USD")}
                        value={budgetLimitUsd()}
                        onChange={({ value }) => budgetLimitUsd.set(value)}
                      />
                    </Field>
                  </View>
                </View>

                <View style={{ ...row, gap: 12, alignItems: "flex-start" }}>
                  <View style={{ flex: 1 }}>
                    <Field>
                      <FieldLabel>
                        <Text>{tr("计费类型", "Billing Tier")}</Text>
                      </FieldLabel>
                      <Select
                        size="md"
                        style={{ width: "100%" }}
                        triggerTestID="budget-billing-select"
                        accessibilityLabel={tr("计费类型", "Billing tier")}
                        value={budgetBilling()}
                        items={[
                          { value: "metered_api", title: tr("按量 API（可硬停）", "Metered API (Hard Stop)") },
                          { value: "subscription_included", title: tr("官方订阅（仅观测）", "Subscription (Telemetry Only)") },
                        ]}
                        onChange={(e) => {
                          if (e.value) budgetBilling.set(e.value as BillingKind);
                        }}
                      />
                    </Field>
                  </View>
                  <View style={{ flex: 1 }}>
                    <Field>
                      <FieldLabel>
                        <Text>{tr("生效范围", "Scope")}</Text>
                      </FieldLabel>
                      <Select
                        size="md"
                        style={{ width: "100%" }}
                        triggerTestID="budget-scope-select"
                        accessibilityLabel={tr("生效范围", "Scope")}
                        value={budgetScope()}
                        items={[
                          { value: "global", title: tr("全局所有工作区", "Global (All Workspaces)") },
                          { value: "workspace", title: tr("当前工作区", "Current Workspace") },
                          { value: "provider", title: tr("单个服务商", "Per Provider") },
                        ]}
                        onChange={(e) => {
                          if (e.value) budgetScope.set(e.value as BudgetScope);
                        }}
                      />
                    </Field>
                  </View>
                </View>

                <View style={{ ...row, justifyContent: "flex-end", gap: 8 }}>
                  <ActionButton
                    variant="ghost"
                    size="sm"
                    onPress={() => showAddBudget.set(false)}
                  >
                    {tr("取消", "Cancel")}
                  </ActionButton>
                  <ActionButton
                    variant="default"
                    size="sm"
                    testID="budget-save-btn"
                    loading={budgetBusy()}
                    disabled={budgetBusy() || !budgetLabel().trim()}
                    onPress={() => void saveBudgetPolicy()}
                  >
                    {tr("保存护栏", "Save Cap")}
                  </ActionButton>
                </View>
              </View>
            </If>
          </View>

          {/* Decision 3A: Decouple failover orchestration cleanly to Routing & Failover */}
          <View
            style={{
              ...row,
              gap: 12,
              paddingTop: 14,
              borderTopWidth: 1,
              borderColor: t().line,
              alignItems: "center",
            }}
          >
            <Icon name="git_branch" size={14} color={t().muted} />
            <Text style={{ ...muted(12), flex: 1, lineHeight: 18 }}>
              {tr(
                "多服务商容灾池与跨订阅限额接力已统一收口至「自动路由与接力」。",
                "Multi-provider failover pools and cross-subscription relay chains are managed in Routing & Failover.",
              )}
            </Text>
            <ActionButton
              variant="ghost"
              size="xs"
              testID="providers-open-routing"
              onPress={() => c.openSettings("自动路由")}
              style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 8 }]}
            >
              <Text style={text(12, 500, t().primary)}>
                {tr("前往编排", "Configure")}
              </Text>
              <Icon name="chevron_right" size={12} color={t().primary} />
            </ActionButton>
          </View>
        </View>
      </If>
    </View>
  );
}
