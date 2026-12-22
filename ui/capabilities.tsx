import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Button as ActionButton,
  Checkbox,
  Field,
  FieldContent,
  FieldDescription,
  FieldLabel,
  Input,
  Select,
  Switch,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  Textarea,
  ToggleGroup,
  ToggleGroupItem,
} from "nsh-longbridge";
import { View, Text, signal, computed, cleanup } from "nsh";
import { actionLayout, radii } from "./design";
import { center, Icon, IconButton, muted, row, text, theme as t } from "./common";
import { PageHeading } from "./surfaces";
import { AgentMark } from "./agentMark";
import { Quiet } from "./agentChecks";
import { type Client } from "./client";
import { tr } from "./i18n/index.ts";
import type {
  ArgConditionOp,
  CapabilityConflictAction,
  CapabilityScanResult,
  CapabilitySyncState,
  McpApprovalPolicy,
  McpAuditLogEntry,
  McpCapabilityScope,
  McpDiscoveryConfig,
  McpHealthStatus,
  McpInstancePolicy,
  McpOAuthStatus,
  McpParseJsonResult,
  McpReferenceWarning,
  McpServerView,
  McpSurfacePolicy,
  McpToolDiscoveryMode,
  McpTransportKind,
  PolicyEffect,
  SkillFileEntry,
  SkillPreviewResult,
  SkillReferenceWarning,
  SkillRevisionView,
  SkillSourceKind,
  SkillValidationIssue,
  SkillView,
  ToolRiskClass,
} from "./generated/protocol.ts";
import {
  onV2Push,
  v2ActiveWorkspaceId,
  v2CapabilityImport,
  v2WorkspaceForPath,
  v2CapabilityScan,
  v2McpApproveQuarantine,
  v2McpAuditList,
  v2McpConfirmStdio,
  v2McpDelete,
  v2McpDiscoveryConfigGet,
  v2McpDiscoveryConfigSet,
  v2McpImportJson,
  v2McpList,
  v2McpOAuthRevoke,
  v2McpOAuthStart,
  v2McpParseJson,
  v2McpSetScope,
  v2McpSetStrictMode,
  v2McpSetToolPolicy,
  v2McpSurfacePolicyGet,
  v2McpSurfacePolicySet,
  v2McpTest,
  v2McpUpsert,
  v2PolicyUpsert,
  v2SkillDelete,
  v2SkillHistory,
  v2SkillInstall,
  v2SkillList,
  v2SkillPreview,
  v2SkillRead,
  v2SkillRollback,
  v2SkillSave,
  v2SkillSetScope,
  v2SkillUpdate,
} from "./v2Bridge";

type Props = { c: Client };
type ActiveTab = "skills" | "mcp";
type SubView =
  | { kind: "list" }
  | { kind: "scan" }
  | { kind: "mcp-install"; initialMode?: "json" | "form"; editServer?: McpServerView }
  | { kind: "mcp-detail"; serverId: string }
  | { kind: "skill-install" }
  | { kind: "skill-detail"; skillId: string };

const HARNESS_ORDER: { id: string; uiId: string; label: string }[] = [
  { id: "claude", uiId: "claude", label: "Claude Code" },
  { id: "codex", uiId: "codex", label: "Codex CLI" },
  { id: "agy", uiId: "antigravity", label: "Antigravity" },
  { id: "kimi", uiId: "kimi", label: "Kimi CLI" },
  { id: "opencode", uiId: "opencode", label: "OpenCode" },
  { id: "dsh", uiId: "dsh", label: "DeepSeek CLI" },
  { id: "pi", uiId: "pi", label: "Pi Agent" },
];

const SAMPLE_MCP_JSON = `{
  "mcpServers": {
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem@0.6.2", "."]
    }
  }
}`;

function harnessTitle(id: string): string {
  const found = HARNESS_ORDER.find((h) => h.id === id || h.uiId === id);
  if (found) return found.label;
  if (id === "agents") return tr("共享 .agents", "Shared .agents");
  if (id === "project") return tr("当前项目", "Project");
  return id;
}

function slugifyPreview(raw: string): string {
  const cleaned = raw
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9\u4e00-\u9fa5_-]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return cleaned || "my-skill";
}

function healthDotColor(h: McpHealthStatus): string {
  switch (h) {
    case "ready":
      return t().success;
    case "needs_confirmation":
    case "degraded":
    case "connecting":
      return t().warning;
    case "error":
      return t().danger;
    default:
      return t().muted;
  }
}

function healthLabel(h: McpHealthStatus): string {
  switch (h) {
    case "ready":
      return tr("已就绪", "Ready");
    case "connecting":
      return tr("连接中…", "Connecting…");
    case "degraded":
      return tr("部分降级", "Degraded");
    case "error":
      return tr("连接异常", "Error");
    case "needs_confirmation":
      return tr("待确认命令", "Needs Confirm");
    default:
      return tr("待连接", "Idle");
  }
}

function transportLabel(trKind: McpTransportKind): string {
  switch (trKind) {
    case "streamable_http":
      return "HTTP";
    case "sse":
      return "SSE";
    default:
      return "stdio";
  }
}

function oauthDescription(status: McpOAuthStatus): string {
  switch (status) {
    case "authorized":
      return tr("已完成 OAuth 2.1 浏览器授权，访问令牌已加密保存在本机 Vault。", "Authorized via OAuth 2.1. Tokens are encrypted in your local Vault.");
    case "authorizing":
      return tr("正在等待浏览器完成授权，完成后会自动回到 Legato…", "Waiting for browser authorization to complete…");
    case "expired":
      return tr("授权已过期，重新授权后即可恢复工具调用。", "Authorization expired. Re-authorize to restore tool access.");
    case "error":
      return tr("上次授权未能完成，可重新在浏览器中授权。", "Previous authorization failed. Try authorizing again.");
    default:
      return tr("若此远程服务需要账号登录，点击右侧即可在浏览器完成 OAuth 2.1 授权。", "If this remote server requires sign-in, authorize directly via OAuth 2.1.");
  }
}

function humanRevisionNote(raw: string): string {
  if (!raw) return tr("版本快照", "Snapshot");
  if (raw.startsWith("Initial install")) {
    if (raw.includes("CreatedInLegato")) return tr("初始创建", "Created in Legato");
    if (raw.includes("Git")) return tr("从 Git 仓库安装", "Installed from Git");
    if (raw.includes("Zip")) return tr("从 Zip 压缩包安装", "Installed from Zip");
    if (raw.includes("NativeImport")) return tr("从本机原生目录导入", "Imported from native harness");
    return tr("初始安装", "Initial install");
  }
  return raw;
}

function parseKeyValueLines(raw: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of raw.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const eq = trimmed.indexOf("=");
    const colon = trimmed.indexOf(":");
    const cut = eq >= 0 && (colon < 0 || eq < colon) ? eq : colon;
    if (cut <= 0) continue;
    const key = trimmed.slice(0, cut).trim();
    const val = trimmed.slice(cut + 1).trim();
    if (key) out[key] = val;
  }
  return out;
}

function formatTimeShort(ts: number): string {
  if (!ts) return "";
  try {
    const d = new Date(ts);
    const pad = (n: number) => String(n).padStart(2, "0");
    return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
  } catch {
    return "";
  }
}

function shortEndpoint(srv: Pick<McpServerView, "command" | "args" | "url">): string {
  if (srv.command) return [srv.command, ...srv.args].join(" ");
  if (srv.url) return srv.url.replace(/^https?:\/\//, "");
  return "";
}

function syncHint(state: CapabilitySyncState): string | null {
  switch (state) {
    case "both_diverged":
      return tr("与原生有差异", "Diverged");
    case "native_only":
      return tr("仅原生有", "Native only");
    default:
      return null;
  }
}

// ---------------------------------------------------------------------------
// Shared Visual Primitives (Matching Providers & Gateway Golden Gate Craft)
// ---------------------------------------------------------------------------

function CapabilityMark(p: {
  kind: "skill" | "mcp";
  transport?: McpTransportKind;
  name?: string;
  size?: number;
}) {
  const sz = () => p.size ?? 28;
  const iconName = () => {
    if (p.kind === "skill") return "layers";
    if (p.transport === "stdio") return "terminal";
    return "activity";
  };
  const iconColor = () => {
    if (p.kind === "skill") return t().skill;
    return t().primary;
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
      <Icon name={iconName()} size={Math.round(sz() * 0.5)} color={iconColor()} />
    </View>
  );
}

function ScopeSegment(p: {
  id: string;
  value: McpCapabilityScope;
  workspaceAvailable: boolean;
  onChange: (next: McpCapabilityScope) => void;
}) {
  return (
    <ToggleGroup
      testID={p.id}
      size="sm"
      variant="outline"
      accessibilityLabel={tr("生效范围", "Scope")}
      value={[p.value]}
      onChange={(e) => {
        const picked = e.value[0];
        if (picked === "global" || picked === "workspace") {
          if (picked === "workspace" && !p.workspaceAvailable) return;
          p.onChange(picked);
        }
      }}
    >
      <ToggleGroupItem value="global" testID={p.id + "-global"}>
        <Text>{tr("全局（所有工作区）", "Global")}</Text>
      </ToggleGroupItem>
      <ToggleGroupItem
        value="workspace"
        testID={p.id + "-workspace"}
        disabled={!p.workspaceAvailable}
      >
        <Text>{tr("仅当前工作区", "Current Workspace")}</Text>
      </ToggleGroupItem>
    </ToggleGroup>
  );
}

// ---------------------------------------------------------------------------
// Native Detection & Batch Import Subview
// ---------------------------------------------------------------------------

function CapabilityImportView(p: {
  scan: CapabilityScanResult;
  workspaceId: string | undefined;
  onBack: () => void;
  onImported: (msg: string) => void;
}) {
  const totalActionable =
    p.scan.mcp_entries.filter((e) => e.sync_state !== "both_synced").length +
    p.scan.skill_entries.filter((e) => e.sync_state !== "both_synced").length;

  // Smart default: auto-select when <= 8 items; when > 8 (e.g. 38), start clean so user isn't forced to uncheck 36 boxes.
  const preselect = totalActionable <= 8;
  const selectedMcps = signal<string[]>(
    preselect
      ? p.scan.mcp_entries
          .filter((e) => e.sync_state !== "both_synced")
          .map((e) => `${e.harness_id}|${e.source_path}|${e.name}`)
      : [],
  );
  const selectedSkills = signal<string[]>(
    preselect
      ? p.scan.skill_entries
          .filter((e) => e.sync_state !== "both_synced")
          .map((e) => `${e.harness_id}|${e.source_path}`)
      : [],
  );
  const filterKind = signal<"all" | "skills" | "mcp">("all");
  const filterHarness = signal<string>("all");
  const query = signal("");
  const conflictAction = signal<CapabilityConflictAction>("update_legato");
  const confirmStdio = signal(false);
  const importing = signal(false);
  const error = signal("");

  const availableHarnesses = computed(() => {
    const set = new Set<string>();
    for (const s of p.scan.skill_entries) set.add(s.harness_id);
    for (const m of p.scan.mcp_entries) set.add(m.harness_id);
    return [...set];
  });

  const filteredSkills = computed(() => {
    if (filterKind() === "mcp") return [];
    const q = query().trim().toLowerCase();
    const fh = filterHarness();
    return p.scan.skill_entries.filter((e) => {
      if (fh !== "all" && e.harness_id !== fh) return false;
      if (!q) return true;
      return `${e.name} ${e.slug} ${e.description} ${harnessTitle(e.harness_id)}`.toLowerCase().includes(q);
    });
  });

  const filteredMcps = computed(() => {
    if (filterKind() === "skills") return [];
    const q = query().trim().toLowerCase();
    const fh = filterHarness();
    return p.scan.mcp_entries.filter((e) => {
      if (fh !== "all" && e.harness_id !== fh) return false;
      if (!q) return true;
      const cmd = e.draft.command ? [e.draft.command, ...e.draft.args].join(" ") : e.draft.url || "";
      return `${e.name} ${cmd} ${harnessTitle(e.harness_id)}`.toLowerCase().includes(q);
    });
  });

  const selectedTotal = computed(() => selectedMcps().length + selectedSkills().length);

  const hasDiverged = computed(
    () =>
      p.scan.diverged_mcp_count > 0 ||
      p.scan.diverged_skill_count > 0 ||
      p.scan.skill_entries.some((e) => e.sync_state === "both_diverged") ||
      p.scan.mcp_entries.some((e) => e.sync_state === "both_diverged"),
  );

  const selectedStdioMcps = computed(() =>
    p.scan.mcp_entries.filter(
      (e) =>
        selectedMcps().includes(`${e.harness_id}|${e.source_path}|${e.name}`) &&
        e.draft.requires_stdio_confirmation,
    ),
  );

  function toggleMcp(key: string) {
    const cur = selectedMcps();
    selectedMcps.set(cur.includes(key) ? cur.filter((k) => k !== key) : [...cur, key]);
  }

  function toggleSkill(key: string) {
    const cur = selectedSkills();
    selectedSkills.set(cur.includes(key) ? cur.filter((k) => k !== key) : [...cur, key]);
  }

  function selectAllVisible() {
    const nextSkills = new Set(selectedSkills());
    for (const s of filteredSkills()) {
      if (s.sync_state !== "both_synced") nextSkills.add(`${s.harness_id}|${s.source_path}`);
    }
    const nextMcps = new Set(selectedMcps());
    for (const m of filteredMcps()) {
      if (m.sync_state !== "both_synced") nextMcps.add(`${m.harness_id}|${m.source_path}|${m.name}`);
    }
    selectedSkills.set([...nextSkills]);
    selectedMcps.set([...nextMcps]);
    error.set("");
  }

  function clearSelection() {
    selectedSkills.set([]);
    selectedMcps.set([]);
    error.set("");
  }

  async function commitImport() {
    const mcpItems = p.scan.mcp_entries
      .filter((e) => selectedMcps().includes(`${e.harness_id}|${e.source_path}|${e.name}`))
      .map((e) => ({
        name: e.name,
        harness_id: e.harness_id,
        source_path: e.source_path,
        is_project_level: e.is_project_level,
      }));
    const skillItems = p.scan.skill_entries
      .filter((e) => selectedSkills().includes(`${e.harness_id}|${e.source_path}`))
      .map((e) => ({
        source_path: e.source_path,
        harness_id: e.harness_id,
        is_project_level: e.is_project_level,
      }));
    if (mcpItems.length === 0 && skillItems.length === 0) {
      error.set(tr("请先勾选至少 1 项要导入的能力", "Select at least one capability to import"));
      return;
    }
    importing.set(true);
    error.set("");
    try {
      const res = await v2CapabilityImport({
        mcp_items: mcpItems,
        skill_items: skillItems,
        workspace_id: p.workspaceId,
        confirm_stdio: confirmStdio(),
        conflict_action: conflictAction(),
      });
      const count = res.imported_mcps.length + res.imported_skills.length;
      p.onImported(
        tr(
          `已复制纳管 ${count} 项能力（Skill ${res.imported_skills.length} · MCP ${res.imported_mcps.length}），原配置文件未改动`,
          `Imported ${count} capabilities (${res.imported_skills.length} Skill, ${res.imported_mcps.length} MCP); native files untouched`,
        ),
      );
    } catch (e) {
      error.set((e as Error).message);
    } finally {
      importing.set(false);
    }
  }

  return (
    <View testID="capability-import-view" style={{ gap: 18 }}>
      {/* Clean back header + primary action */}
      <View style={{ ...row, marginHorizontal: -8, justifyContent: "space-between", alignItems: "center" }}>
        <Quiet
          id="cap-import-back"
          icon="chevron_left"
          label={tr("Skills 与 MCP", "Skills & MCP")}
          action={p.onBack}
        />
        <Quiet
          id="cap-import-submit"
          primary
          disabled={selectedTotal() === 0 || importing()}
          label={
            selectedTotal() > 0
              ? tr(`导入选中 (${selectedTotal()})`, `Import (${selectedTotal()})`)
              : tr("导入选中项", "Import Selected")
          }
          action={() => void commitImport()}
        />
      </View>

      {/* Title */}
      <View style={{ gap: 4 }}>
        <Text style={{ ...text(21, 580), letterSpacing: -0.4 }}>
          {tr("从本机执行者导入", "Import from Local Agents")}
        </Text>
        <Text style={muted(12)}>
          {tr(
            "只读扫描各执行者目录。勾选后复制一份到 Legato 统一管理，原配置文件保持原样。",
            "Read-only scan across local agents. Selected items are copied into Legato; native configs stay untouched.",
          )}
        </Text>
      </View>

      {/* Filter Bar: Kind Segments + Search */}
      <View style={{ ...row, gap: 10, flexWrap: "wrap", alignItems: "center" }}>
        <ToggleGroup
          testID="import-kind-filter"
          size="sm"
          variant="outline"
          accessibilityLabel={tr("按类型筛选", "Filter by Type")}
          value={[filterKind()]}
          onChange={(e) => {
            const v = e.value[0];
            if (v === "all" || v === "skills" || v === "mcp") filterKind.set(v);
          }}
        >
          <ToggleGroupItem value="all">
            <Text>{tr(`全部 (${p.scan.skill_entries.length + p.scan.mcp_entries.length})`, `All (${p.scan.skill_entries.length + p.scan.mcp_entries.length})`)}</Text>
          </ToggleGroupItem>
          <ToggleGroupItem value="skills">
            <Text>{`Skills (${p.scan.skill_entries.length})`}</Text>
          </ToggleGroupItem>
          <ToggleGroupItem value="mcp">
            <Text>{`MCP (${p.scan.mcp_entries.length})`}</Text>
          </ToggleGroupItem>
        </ToggleGroup>

        <View style={{ flex: 1, minWidth: 160 }}>
          <Input
            size="sm"
            cleanable={false}
            testID="import-search-input"
            accessibilityLabel={tr("搜索原生能力", "Filter native capabilities")}
            value={query()}
            placeholder={tr("搜索名称、描述或来源…", "Filter by name or source…")}
            autoCorrect={false}
            onChange={(e) => query.set(e.value)}
          />
        </View>
      </View>

      {/* Source Harness Filter Pills + Bulk Select Controls */}
      <View style={{ ...row, justifyContent: "space-between", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
        <View style={{ ...row, gap: 4, flexWrap: "wrap" }}>
          <If when={availableHarnesses().length > 1}>
            <ActionButton
              variant={filterHarness() === "all" ? "secondary" : "ghost"}
              size="xs"
              testID="import-src-all"
              onPress={() => filterHarness.set("all")}
            >
              {tr("全部来源", "All Sources")}
            </ActionButton>
            <Each of={availableHarnesses()} key={(h) => h}>
              {(hid) => (
                <ActionButton
                  variant={filterHarness() === hid() ? "secondary" : "ghost"}
                  size="xs"
                  testID={"import-src-" + hid()}
                  onPress={() => filterHarness.set(hid())}
                >
                  {harnessTitle(hid())}
                </ActionButton>
              )}
            </Each>
          </If>
        </View>

        <View style={{ ...row, gap: 6, alignItems: "center" }}>
          <Text style={muted(11)}>
            {tr(`已选 ${selectedTotal()} 项`, `${selectedTotal()} selected`)}
          </Text>
          <ActionButton
            variant="ghost"
            size="xs"
            testID="import-select-all-btn"
            onPress={selectAllVisible}
          >
            {tr("全选当前", "Select Visible")}
          </ActionButton>
          <If when={selectedTotal() > 0}>
            <ActionButton
              variant="ghost"
              size="xs"
              testID="import-clear-all-btn"
              onPress={clearSelection}
            >
              {tr("清空", "Clear")}
            </ActionButton>
          </If>
        </View>
      </View>

      {/* Progressive Disclosure: Conflict Strategy ONLY when diverged items exist */}
      <If when={hasDiverged()}>
        <View style={{ ...row, gap: 12, alignItems: "center", paddingTop: 10, borderTopWidth: 1, borderColor: t().line }}>
          <Text style={{ ...muted(12, 520), flex: 1 }}>
            {tr("遇到与 Legato 同名且内容有差异的项目", "When a native item differs from Legato")}
          </Text>
          <View style={{ width: 240 }}>
            <Select
              size="sm"
              style={{ width: "100%" }}
              triggerTestID="import-conflict-select"
              accessibilityLabel={tr("差异处理策略", "Conflict Strategy")}
              value={conflictAction()}
              items={[
                { value: "update_legato", title: tr("更新 Legato 副本（保留历史）", "Update Legato copy (snapshot)") },
                { value: "keep_current", title: tr("保持现状（跳过差异项）", "Keep Legato copy (skip)") },
              ]}
              onChange={(e) => {
                if (e.value) conflictAction.set(e.value as CapabilityConflictAction);
              }}
            />
          </View>
        </View>
      </If>

      {/* Top-Surfaced Stdio Security Gate whenever stdio MCPs are selected */}
      <If when={selectedStdioMcps().length > 0}>
        <View
          testID="import-stdio-gate"
          style={{
            padding: 12,
            borderRadius: radii.field,
            borderWidth: 1,
            borderColor: t().line,
            backgroundColor: t().fill,
            gap: 8,
          }}
        >
          <Text style={text(12, 560, t().warning)}>
            {tr(
              `已选 ${selectedStdioMcps().length} 个本地 stdio MCP 服务`,
              `${selectedStdioMcps().length} local stdio MCP server(s) selected`,
            )}
          </Text>
          <Checkbox
            testID="import-confirm-stdio"
            checked={confirmStdio()}
            onChange={(e) => confirmStdio.set(e.checked)}
          >
            {tr(
              "我已核对下方启动命令，允许 Legato 在运行时启动（不勾选也可先导入，稍后在详情页单独确认）",
              "I reviewed the launch commands below and allow Legato to run them (or leave unchecked to confirm later)",
            )}
          </Checkbox>
        </View>
      </If>

      <If when={error()}>
        <Text style={text(12, 480, t().danger)}>{error()}</Text>
      </If>

      {/* Filtered Skills List */}
      <If when={filteredSkills().length > 0}>
        <View style={{ gap: 6 }}>
          <Text style={muted(12, 560)}>
            {tr(`Skills (${filteredSkills().length})`, `Skills (${filteredSkills().length})`)}
          </Text>
          <View style={{ borderTopWidth: 1, borderColor: t().line }}>
            <Each of={filteredSkills()} key={(e) => `${e.harness_id}|${e.source_path}`}>
              {(entry) => {
                const key = `${entry().harness_id}|${entry().source_path}`;
                const checked = () => selectedSkills().includes(key);
                const hint = () => syncHint(entry().sync_state);
                return (
                  <View
                    style={{
                      ...row,
                      gap: 10,
                      minHeight: 54,
                      paddingVertical: 8,
                      borderBottomWidth: 1,
                      borderColor: t().line,
                    }}
                  >
                    <Checkbox
                      testID={"pick-skill-" + entry().slug}
                      checked={checked()}
                      accessibilityLabel={entry().name}
                      onChange={() => toggleSkill(key)}
                    />
                    <ActionButton
                      variant="ghost"
                      size="sm"
                      onPress={() => toggleSkill(key)}
                      style={[
                        actionLayout.row,
                        { ...row, flex: 1, minWidth: 0, minHeight: 38, paddingHorizontal: 0, paddingVertical: 0, gap: 10 },
                      ]}
                    >
                      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                        <View style={{ ...row, gap: 7, flexWrap: "wrap" }}>
                          <Text style={text(13, 550)}>{entry().name}</Text>
                          <Text style={muted(11)}>{harnessTitle(entry().harness_id)}</Text>
                          <If when={entry().sync_state === "both_diverged"}>
                            <Badge variant="destructive">{hint()}</Badge>
                          </If>
                          <If when={entry().sync_state === "both_synced"}>
                            <Text style={text(11, 500, t().success)}>{tr("已同步", "Synced")}</Text>
                          </If>
                          <If when={entry().scripts.length > 0}>
                            <Text style={text(11, 480, t().warning)}>
                              {tr(`含 ${entry().scripts.length} 个脚本`, `${entry().scripts.length} script(s)`)}
                            </Text>
                          </If>
                        </View>
                        <Text style={{ ...muted(12), numberOfLines: 1 }}>
                          {entry().description || entry().source_path}
                        </Text>
                      </View>
                    </ActionButton>
                  </View>
                );
              }}
            </Each>
          </View>
        </View>
      </If>

      {/* Filtered MCP Servers List */}
      <If when={filteredMcps().length > 0}>
        <View style={{ gap: 6 }}>
          <Text style={muted(12, 560)}>
            {tr(`MCP 服务 (${filteredMcps().length})`, `MCP Servers (${filteredMcps().length})`)}
          </Text>
          <View style={{ borderTopWidth: 1, borderColor: t().line }}>
            <Each of={filteredMcps()} key={(e) => `${e.harness_id}|${e.source_path}|${e.name}`}>
              {(entry) => {
                const key = `${entry().harness_id}|${entry().source_path}|${entry().name}`;
                const checked = () => selectedMcps().includes(key);
                const cmdPreview = entry().draft.command
                  ? [entry().draft.command, ...entry().draft.args].join(" ")
                  : entry().draft.url || "";
                return (
                  <View
                    style={{
                      ...row,
                      gap: 10,
                      minHeight: 54,
                      paddingVertical: 8,
                      borderBottomWidth: 1,
                      borderColor: t().line,
                    }}
                  >
                    <Checkbox
                      testID={"pick-mcp-" + entry().name}
                      checked={checked()}
                      accessibilityLabel={entry().name}
                      onChange={() => toggleMcp(key)}
                    />
                    <ActionButton
                      variant="ghost"
                      size="sm"
                      onPress={() => toggleMcp(key)}
                      style={[
                        actionLayout.row,
                        { ...row, flex: 1, minWidth: 0, minHeight: 38, paddingHorizontal: 0, paddingVertical: 0, gap: 10 },
                      ]}
                    >
                      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                        <View style={{ ...row, gap: 7, flexWrap: "wrap" }}>
                          <Text style={text(13, 550)}>{entry().name}</Text>
                          <Text style={muted(11)}>
                            {`${transportLabel(entry().draft.transport)} · ${harnessTitle(entry().harness_id)}`}
                          </Text>
                          <If when={entry().sync_state === "both_diverged"}>
                            <Badge variant="destructive">{tr("有差异", "Diverged")}</Badge>
                          </If>
                          <If when={entry().sync_state === "both_synced"}>
                            <Text style={text(11, 500, t().success)}>{tr("已同步", "Synced")}</Text>
                          </If>
                        </View>
                        <Text style={{ ...muted(11), fontFamily: "Menlo", numberOfLines: 1 }}>
                          {cmdPreview}
                        </Text>
                      </View>
                    </ActionButton>
                  </View>
                );
              }}
            </Each>
          </View>
        </View>
      </If>

      <If when={filteredSkills().length === 0 && filteredMcps().length === 0}>
        <View style={{ paddingVertical: 20 }}>
          <Text style={muted(12)}>{tr("没有匹配当前筛选条件的原生能力。", "No native capabilities match your filter.")}</Text>
        </View>
      </If>
    </View>
  );
}

// ---------------------------------------------------------------------------
// MCP Install Subview (Live Auto-Parse Paste JSON + Streamlined Manual Form)
// ---------------------------------------------------------------------------

function McpInstallView(p: {
  initialMode?: "json" | "form";
  editServer?: McpServerView;
  workspaceId: string | undefined;
  onBack: () => void;
  onSaved: (msg: string) => void;
}) {
  const editing = p.editServer;
  const mode = signal<"json" | "form">(editing ? "form" : (p.initialMode ?? "json"));
  const scope = signal<McpCapabilityScope>(editing?.scope ?? "global");

  // Paste JSON state with live debounced auto-parse
  const jsonText = signal("");
  const parsed = signal<McpParseJsonResult | null>(null);
  const parsing = signal(false);
  const confirmJsonStdio = signal(false);
  let parseTimer: ReturnType<typeof setTimeout> | undefined;
  let parseGen = 0;

  cleanup(() => {
    if (parseTimer) clearTimeout(parseTimer);
  });

  // Manual form state (pre-populated when editing an existing MCP server!)
  const name = signal(editing?.name ?? "");
  const transport = signal<McpTransportKind>(editing?.transport ?? "stdio");
  const command = signal(editing?.command ?? "");
  const argsText = signal(editing?.args?.join("\n") ?? "");
  const envText = signal(
    editing?.env
      ? Object.entries(editing.env)
          .map(([k, v]) => `${k}=${v}`)
          .join("\n")
      : "",
  );
  const secretEnvText = signal("");
  const url = signal(editing?.url ?? "");
  const headersText = signal(
    editing?.headers
      ? Object.entries(editing.headers)
          .map(([k, v]) => `${k}: ${v}`)
          .join("\n")
      : "",
  );
  const oauthEnabled = signal(Boolean(editing?.oauth?.enabled));
  const instancePolicy = signal<McpInstancePolicy>(editing?.instance_policy ?? "workspace");
  const directMode = signal(Boolean(editing?.direct_mode));
  const confirmFormStdio = signal(Boolean(editing?.stdio_confirmed));
  const showAdvanced = signal(Boolean(editing && (Object.keys(editing.env || {}).length > 0 || Object.keys(editing.headers || {}).length > 0)));

  const busy = signal(false);
  const error = signal("");

  const fullStdioCommand = computed(() => {
    const cmd = command().trim();
    if (!cmd) return "";
    const parts = argsText()
      .split(/\n+/)
      .map((s) => s.trim())
      .filter(Boolean);
    return [cmd, ...parts].join(" ");
  });

  async function runParseJson(rawOverride?: string) {
    const raw = (rawOverride ?? jsonText()).trim();
    if (!raw) {
      parsed.set(null);
      error.set("");
      return;
    }
    const gen = ++parseGen;
    parsing.set(true);
    error.set("");
    try {
      const res = await v2McpParseJson({ json_text: raw });
      if (gen !== parseGen) return;
      parsed.set(res);
      confirmJsonStdio.set(false);
    } catch (e) {
      if (gen !== parseGen) return;
      parsed.set(null);
      error.set((e as Error).message);
    } finally {
      if (gen === parseGen) parsing.set(false);
    }
  }

  function onJsonChanged(next: string) {
    jsonText.set(next);
    if (parseTimer) clearTimeout(parseTimer);
    if (!next.trim()) {
      parsed.set(null);
      error.set("");
      return;
    }
    parseTimer = setTimeout(() => {
      void runParseJson(next);
    }, 220);
  }

  async function importJson() {
    if (!jsonText().trim()) return;
    busy.set(true);
    error.set("");
    try {
      const res = await v2McpImportJson({
        json_text: jsonText(),
        scope: scope(),
        workspace_id: scope() === "workspace" ? p.workspaceId : undefined,
        confirm_stdio: confirmJsonStdio(),
        source_kind: "pasted_json",
      });
      p.onSaved(
        tr(
          `已添加 ${res.servers.length} 个 MCP 服务`,
          `Added ${res.servers.length} MCP server(s)`,
        ),
      );
    } catch (e) {
      error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function saveForm() {
    if (!name().trim()) {
      error.set(tr("请填写服务名称", "Enter a server name"));
      return;
    }
    if (transport() === "stdio" && !command().trim()) {
      error.set(tr("请填写启动命令（如 npx / uvx / python3）", "Enter a launch command (e.g. npx, uvx)"));
      return;
    }
    if (transport() !== "stdio" && !url().trim()) {
      error.set(tr("请填写远程 MCP 地址（URL）", "Enter the remote server URL"));
      return;
    }
    busy.set(true);
    error.set("");
    try {
      const args = argsText()
        .split(/\n+/)
        .map((s) => s.trim())
        .filter(Boolean);
      const view = await v2McpUpsert({
        id: editing?.id,
        name: name().trim(),
        transport: transport(),
        command: transport() === "stdio" ? command().trim() : undefined,
        args: transport() === "stdio" ? args : [],
        env: transport() === "stdio" ? parseKeyValueLines(envText()) : {},
        secret_env: transport() === "stdio" ? parseKeyValueLines(secretEnvText()) : {},
        url: transport() !== "stdio" ? url().trim() : undefined,
        headers: transport() !== "stdio" ? parseKeyValueLines(headersText()) : {},
        secret_headers: {},
        oauth:
          transport() !== "stdio" && oauthEnabled()
            ? {
                enabled: true,
                scopes: editing?.oauth?.scopes ?? [],
                has_client_secret: editing?.oauth?.has_client_secret ?? false,
              }
            : undefined,
        instance_policy: instancePolicy(),
        direct_mode: directMode(),
        scope: scope(),
        workspace_ids:
          scope() === "workspace" && p.workspaceId
            ? [...new Set([...(editing?.workspace_ids ?? []), p.workspaceId])]
            : editing?.workspace_ids ?? [],
        enabled: editing?.enabled ?? true,
        source_kind: editing?.source_kind ?? "manual",
        stdio_confirmed: transport() !== "stdio" || confirmFormStdio(),
      });
      p.onSaved(
        editing
          ? tr(`已更新 MCP 服务「${view.name}」`, `Updated MCP server "${view.name}"`)
          : tr(`已添加 MCP 服务「${view.name}」`, `Added MCP server "${view.name}"`),
      );
    } catch (e) {
      error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  return (
    <View testID="mcp-install-view" style={{ gap: 20 }}>
      <View style={{ ...row, marginHorizontal: -8 }}>
        <Quiet
          id="mcp-install-back"
          icon="chevron_left"
          label={tr("Skills 与 MCP", "Skills & MCP")}
          action={p.onBack}
        />
      </View>

      <View style={{ ...row, gap: 14 }}>
        <CapabilityMark kind="mcp" transport={mode() === "form" ? transport() : "stdio"} size={40} />
        <View style={{ flex: 1, gap: 3 }}>
          <Text style={{ ...text(21, 580), letterSpacing: -0.4 }}>
            {editing ? tr(`编辑 MCP · ${editing.name}`, `Edit MCP · ${editing.name}`) : tr("添加 MCP 服务", "Add MCP Server")}
          </Text>
          <Text style={muted(12)}>
            {tr(
              "粘贴任意 README 中的 mcpServers JSON 即可自动识别；敏感密钥自动加密存入本机 Vault。",
              "Paste any README mcpServers JSON to auto-detect servers; secrets are encrypted in your local Vault.",
            )}
          </Text>
        </View>
      </View>

      <Tabs
        value={mode()}
        onChange={(e) => {
          mode.set(e.value as "json" | "form");
          error.set("");
        }}
      >
        <TabsList variant="line" size="sm" accessibilityLabel={tr("添加方式", "Install Method")}>
          <TabsTrigger value="json" testID="mcp-install-tab-json">
            {tr("粘贴 JSON（推荐）", "Paste JSON")}
          </TabsTrigger>
          <TabsTrigger value="form" testID="mcp-install-tab-form">
            {tr("手动填写", "Manual Form")}
          </TabsTrigger>
        </TabsList>

        <TabsContent value="json">
          <View style={{ gap: 16, paddingTop: 16 }}>
            <View style={{ gap: 6 }}>
              <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
                <Text style={text(13, 550)}>
                  {tr("mcpServers JSON 配置", "mcpServers JSON")}
                </Text>
                <View style={{ ...row, gap: 4 }}>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID="mcp-json-sample-btn"
                    onPress={() => onJsonChanged(SAMPLE_MCP_JSON)}
                  >
                    {tr("填入示例", "Insert Example")}
                  </ActionButton>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID="mcp-json-parse-btn"
                    loading={parsing()}
                    onPress={() => void runParseJson()}
                  >
                    {tr("重新解析", "Parse")}
                  </ActionButton>
                </View>
              </View>
              <Textarea
                testID="mcp-json-input"
                accessibilityLabel={tr("粘贴 mcpServers JSON", "Paste mcpServers JSON")}
                value={jsonText()}
                autoCorrect={false}
                autoCapitalize="none"
                placeholder={SAMPLE_MCP_JSON}
                submitBehavior="newline"
                onChange={(e) => onJsonChanged(e.value)}
                size="sm"
                class="font-mono"
                style={{ height: 156 }}
              />
              <Text style={muted(11)}>
                {tr(
                  "直接粘贴即可自动解析预览，支持带 ```json 代码块的 README 片段。",
                  "Auto-parses on paste; Markdown ```json code fences are supported.",
                )}
              </Text>
            </View>

            {/* Live Parsed Preview */}
            <If when={parsed()}>
              {(res) => (
                <View
                  testID="mcp-json-preview"
                  style={{
                    gap: 10,
                    padding: 14,
                    borderRadius: radii.field,
                    borderWidth: 1,
                    borderColor: t().line,
                    backgroundColor: t().fill,
                  }}
                >
                  <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
                    <Text style={text(13, 560)}>
                      {tr(`已识别 ${res().drafts.length} 个服务`, `Detected ${res().drafts.length} server(s)`)}
                    </Text>
                    <Text style={text(11, 500, t().success)}>
                      {tr("格式校验通过", "Valid JSON")}
                    </Text>
                  </View>

                  <Each of={res().drafts} key={(d) => d.name}>
                    {(draft) => (
                      <View style={{ ...row, gap: 10, paddingTop: 10, borderTopWidth: 1, borderColor: t().line }}>
                        <CapabilityMark kind="mcp" transport={draft().transport} size={26} />
                        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                          <View style={{ ...row, gap: 7, flexWrap: "wrap" }}>
                            <Text style={text(13, 550)}>{draft().name}</Text>
                            <Text style={muted(11)}>{transportLabel(draft().transport)}</Text>
                            <If when={draft().pinned_version}>
                              <Text style={{ ...muted(11), fontFamily: "Menlo" }}>
                                {draft().pinned_version}
                              </Text>
                            </If>
                            <If when={draft().secret_env_keys.length + draft().secret_header_keys.length > 0}>
                              <Text style={text(11, 500, t().primary)}>
                                {tr(
                                  `${draft().secret_env_keys.length + draft().secret_header_keys.length} 项密钥将加密存入 Vault`,
                                  `${draft().secret_env_keys.length + draft().secret_header_keys.length} secret(s) → Vault`,
                                )}
                              </Text>
                            </If>
                          </View>
                          <View selectable>
                            <Text style={{ ...muted(11), fontFamily: "Menlo" }}>
                              {draft().command
                                ? [draft().command, ...draft().args].join(" ")
                                : draft().url || ""}
                            </Text>
                          </View>
                        </View>
                      </View>
                    )}
                  </Each>

                  <If when={res().drafts.some((d) => d.requires_stdio_confirmation)}>
                    <View style={{ paddingTop: 8, borderTopWidth: 1, borderColor: t().line }}>
                      <Checkbox
                        testID="mcp-json-confirm-stdio"
                        checked={confirmJsonStdio()}
                        onChange={(e) => confirmJsonStdio.set(e.checked)}
                      >
                        {tr(
                          "我已核对上述本地启动命令，允许 Legato 运行这些 stdio 服务",
                          "I reviewed the launch commands above and allow Legato to run them",
                        )}
                      </Checkbox>
                    </View>
                  </If>
                </View>
              )}
            </If>

            {/* Clean Scope Row */}
            <View style={{ ...row, justifyContent: "space-between", alignItems: "center", gap: 12, paddingTop: 12, borderTopWidth: 1, borderColor: t().line }}>
              <View style={{ gap: 2 }}>
                <Text style={text(13, 540)}>{tr("生效范围", "Scope")}</Text>
                <Text style={muted(11)}>
                  {tr("选择全局可用或仅在当前工作区生效", "Available everywhere or scoped to this workspace")}
                </Text>
              </View>
              <ScopeSegment
                id="mcp-json-scope"
                value={scope()}
                workspaceAvailable={!!p.workspaceId}
                onChange={(next) => scope.set(next)}
              />
            </View>

            <If when={error()}>
              <Text style={text(12, 480, t().danger)}>{error()}</Text>
            </If>

            <View style={{ ...row, gap: 10, paddingTop: 14, borderTopWidth: 1, borderColor: t().line }}>
              <View style={{ flex: 1 }} />
              <Quiet label={tr("取消", "Cancel")} action={p.onBack} />
              <Quiet
                id="mcp-json-import-btn"
                primary
                disabled={!jsonText().trim() || busy() || (!!error() && !parsed())}
                label={
                  parsed()?.drafts.length
                    ? tr(`导入 ${parsed()!.drafts.length} 个服务`, `Import ${parsed()!.drafts.length} Server(s)`)
                    : tr("导入到 Legato", "Import to Legato")
                }
                action={() => void importJson()}
              />
            </View>
          </View>
        </TabsContent>

        <TabsContent value="form">
          <View style={{ gap: 16, paddingTop: 16 }}>
            {/* Transport Segmented Picker */}
            <View style={{ gap: 6 }}>
              <Text style={text(13, 540)}>{tr("连接方式", "Transport")}</Text>
              <ToggleGroup
                testID="mcp-form-transport"
                size="sm"
                variant="outline"
                accessibilityLabel={tr("连接方式", "Transport")}
                value={[transport()]}
                onChange={(e) => {
                  const v = e.value[0];
                  if (v === "stdio" || v === "streamable_http" || v === "sse") {
                    transport.set(v);
                    instancePolicy.set(v === "stdio" ? "workspace" : "global");
                  }
                }}
              >
                <ToggleGroupItem value="stdio">
                  <Text>{tr("本地进程 (stdio)", "Local (stdio)")}</Text>
                </ToggleGroupItem>
                <ToggleGroupItem value="streamable_http">
                  <Text>{tr("远程 HTTP", "Remote HTTP")}</Text>
                </ToggleGroupItem>
                <ToggleGroupItem value="sse">
                  <Text>{tr("旧版 SSE", "Legacy SSE")}</Text>
                </ToggleGroupItem>
              </ToggleGroup>
            </View>

            <Field>
              <FieldLabel><Text>{tr("服务名称", "Server Name")}</Text></FieldLabel>
              <Input
                size="md"
                cleanable={false}
                testID="mcp-form-name"
                accessibilityLabel={tr("服务名称", "Server Name")}
                value={name()}
                placeholder={tr("例如：github / filesystem / linear", "e.g. github, filesystem, linear")}
                autoCorrect={false}
                onChange={(e) => name.set(e.value)}
              />
            </Field>

            <If when={transport() === "stdio"}>
              <View style={{ gap: 14 }}>
                <Field>
                  <FieldLabel><Text>{tr("启动命令", "Command")}</Text></FieldLabel>
                  <Input
                    size="md"
                    cleanable={false}
                    testID="mcp-form-command"
                    accessibilityLabel={tr("启动命令", "Command")}
                    value={command()}
                    placeholder="npx"
                    autoCorrect={false}
                    onChange={(e) => command.set(e.value)}
                  />
                </Field>

                <Field>
                  <FieldLabel><Text>{tr("启动参数（每行一个，可选）", "Arguments (one per line, optional)")}</Text></FieldLabel>
                  <Textarea
                    testID="mcp-form-args"
                    accessibilityLabel={tr("启动参数", "Arguments")}
                    value={argsText()}
                    autoCorrect={false}
                    autoCapitalize="none"
                    placeholder={"-y\n@modelcontextprotocol/server-filesystem\n."}
                    submitBehavior="newline"
                    onChange={(e) => argsText.set(e.value)}
                    size="sm"
                    class="font-mono"
                    style={{ height: 78 }}
                  />
                </Field>

                <If when={fullStdioCommand()}>
                  <View style={{ padding: 12, borderRadius: radii.field, borderWidth: 1, borderColor: t().line, backgroundColor: t().fill, gap: 8 }}>
                    <Text style={muted(11, 540)}>{tr("运行时完整命令预览", "Command Preview")}</Text>
                    <View selectable>
                      <Text style={{ ...text(12, 460), fontFamily: "Menlo" }}>{fullStdioCommand()}</Text>
                    </View>
                    <Checkbox
                      testID="mcp-form-confirm-stdio"
                      checked={confirmFormStdio()}
                      onChange={(e) => confirmFormStdio.set(e.checked)}
                    >
                      {tr("我已核对完整命令，允许 Legato 运行此本地进程", "I verified the command above and authorize Legato to run it")}
                    </Checkbox>
                  </View>
                </If>
              </View>
            </If>

            <If when={transport() !== "stdio"}>
              <View style={{ gap: 14 }}>
                <Field>
                  <FieldLabel><Text>{tr("远程服务地址 (URL)", "Server URL")}</Text></FieldLabel>
                  <Input
                    size="md"
                    cleanable={false}
                    testID="mcp-form-url"
                    accessibilityLabel="Server URL"
                    value={url()}
                    placeholder="https://mcp.example.com/mcp"
                    autoCorrect={false}
                    onChange={(e) => url.set(e.value)}
                  />
                </Field>

                <View style={{ ...row, gap: 12 }}>
                  <View style={{ flex: 1, gap: 2 }}>
                    <Text style={text(13, 520)}>{tr("启用 OAuth 2.1 浏览器登录", "Use OAuth 2.1 Browser Sign-in")}</Text>
                    <Text style={muted(11)}>
                      {tr("保存后可直接在应用内拉起浏览器完成授权，无需手填令牌。", "Authorize in browser right after saving — no manual tokens needed.")}
                    </Text>
                  </View>
                  <Switch
                    testID="mcp-form-oauth"
                    checked={oauthEnabled()}
                    accessibilityLabel="OAuth 2.1"
                    onChange={(e) => oauthEnabled.set(e.checked)}
                  />
                </View>
              </View>
            </If>

            {/* Clean Scope Row */}
            <View style={{ ...row, justifyContent: "space-between", alignItems: "center", gap: 12, paddingTop: 12, borderTopWidth: 1, borderColor: t().line }}>
              <Text style={text(13, 540)}>{tr("生效范围", "Scope")}</Text>
              <ScopeSegment
                id="mcp-form-scope"
                value={scope()}
                workspaceAvailable={!!p.workspaceId}
                onChange={(next) => scope.set(next)}
              />
            </View>

            {/* Progressive Disclosure: Advanced Options */}
            <View style={{ gap: 10, paddingTop: 10, borderTopWidth: 1, borderColor: t().line }}>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="mcp-form-advanced-toggle"
                onPress={() => showAdvanced.set(!showAdvanced())}
                style={[actionLayout.row, { ...row, gap: 6, alignSelf: "flex-start" }]}
              >
                <Icon name={showAdvanced() ? "chevron_down" : "chevron_right"} size={12} />
                <Text style={muted(12, 520)}>
                  {tr("高级选项（密钥、环境变量、实例策略与直连）", "Advanced (Secrets, Env, Instance Policy, Direct Mode)")}
                </Text>
              </ActionButton>

              <If when={showAdvanced()}>
                <View style={{ gap: 14, paddingTop: 4 }}>
                  <If when={transport() === "stdio"}>
                    <View style={{ gap: 12 }}>
                      <Field>
                        <FieldLabel><Text>{tr("普通环境变量（KEY=VALUE，支持 ${VAR} 运行时展开）", "Environment Variables (KEY=VALUE, supports ${VAR} expansion)")}</Text></FieldLabel>
                        <Textarea
                          testID="mcp-form-env"
                          accessibilityLabel={tr("普通环境变量", "Environment Variables")}
                          value={envText()}
                          autoCorrect={false}
                          autoCapitalize="none"
                          placeholder={"LOG_LEVEL=info\nGITHUB_TOKEN=${GITHUB_TOKEN}"}
                          submitBehavior="newline"
                          onChange={(e) => envText.set(e.value)}
                          size="sm"
                          class="font-mono"
                          style={{ height: 64 }}
                        />
                      </Field>
                      <Field>
                        <FieldLabel><Text>{tr("敏感密钥（自动加密存入本机 Vault）", "Secret Env (Encrypted in Local Vault)")}</Text></FieldLabel>
                        <Textarea
                          testID="mcp-form-secret-env"
                          accessibilityLabel={tr("敏感密钥", "Secret Environment Variables")}
                          value={secretEnvText()}
                          autoCorrect={false}
                          autoCapitalize="none"
                          placeholder="GITHUB_PERSONAL_ACCESS_TOKEN=ghp_..."
                          submitBehavior="newline"
                          onChange={(e) => secretEnvText.set(e.value)}
                          size="sm"
                          class="font-mono"
                          style={{ height: 64 }}
                        />
                      </Field>
                    </View>
                  </If>

                  <If when={transport() !== "stdio"}>
                    <Field>
                      <FieldLabel><Text>{tr("自定义请求头（KEY: VALUE，每行一条）", "Custom Headers (KEY: VALUE)")}</Text></FieldLabel>
                      <Textarea
                        testID="mcp-form-headers"
                        accessibilityLabel={tr("自定义请求头", "Custom Headers")}
                        value={headersText()}
                        autoCorrect={false}
                        autoCapitalize="none"
                        placeholder="X-Workspace: default"
                        submitBehavior="newline"
                        onChange={(e) => headersText.set(e.value)}
                        size="sm"
                        class="font-mono"
                        style={{ height: 64 }}
                      />
                    </Field>
                  </If>

                  <Field>
                    <FieldLabel><Text>{tr("进程实例策略", "Instance Policy")}</Text></FieldLabel>
                    <Select
                      size="md"
                      style={{ width: "100%" }}
                      triggerTestID="mcp-form-policy"
                      accessibilityLabel={tr("进程实例策略", "Instance Policy")}
                      value={instancePolicy()}
                      items={[
                        { value: "workspace", title: tr("按工作区隔离（推荐用于本地文件工具）", "Per Workspace (Recommended for local tools)") },
                        { value: "global", title: tr("全局共享单实例", "Global Shared") },
                        { value: "per_run", title: tr("按每次运行独立启停", "Per Run") },
                      ]}
                      onChange={(e) => { if (e.value) instancePolicy.set(e.value as McpInstancePolicy); }}
                    />
                  </Field>

                  <View style={{ ...row, gap: 12 }}>
                    <View style={{ flex: 1, gap: 2 }}>
                      <Text style={text(13, 520)}>{tr("直连例外", "Direct Mode Exception")}</Text>
                      <Text style={muted(11)}>
                        {tr("跳过 Legato 中枢聚合，按原生格式直接注入当前执行者。", "Bypass Legato Hub aggregation and inject natively into the Harness.")}
                      </Text>
                    </View>
                    <Switch
                      testID="mcp-form-direct"
                      checked={directMode()}
                      accessibilityLabel={tr("直连例外", "Direct Mode")}
                      onChange={(e) => directMode.set(e.checked)}
                    />
                  </View>
                </View>
              </If>
            </View>

            <If when={error()}>
              <Text style={text(12, 480, t().danger)}>{error()}</Text>
            </If>

            <View style={{ ...row, gap: 10, paddingTop: 14, borderTopWidth: 1, borderColor: t().line }}>
              <View style={{ flex: 1 }} />
              <Quiet label={tr("取消", "Cancel")} action={p.onBack} />
              <Quiet
                id="mcp-form-save-btn"
                primary
                disabled={busy()}
                label={tr("保存服务", "Save Server")}
                action={() => void saveForm()}
              />
            </View>
          </View>
        </TabsContent>
      </Tabs>
    </View>
  );
}

// ---------------------------------------------------------------------------
// MCP Server Detail Subview (Test, OAuth, Scope, Per-Tool Policies, Audit)
// ---------------------------------------------------------------------------

function McpDetailView(p: {
  server: McpServerView;
  workspaceId: string | undefined;
  onBack: () => void;
  onEdit: (srv: McpServerView) => void;
  onChanged: (msg?: string) => void;
  onDeleted: (msg: string) => void;
}) {
  const srv = () => p.server;
  const testing = signal(false);
  const busy = signal(false);
  const notice = signal("");
  const showAudits = signal(false);
  const audits = signal<McpAuditLogEntry[]>([]);
  const deleteWarnings = signal<McpReferenceWarning[]>([]);
  const deleteDialogOpen = signal(false);

  async function runTest() {
    testing.set(true);
    notice.set("");
    try {
      const res = await v2McpTest({ server_id: srv().id, workspace_id: p.workspaceId });
      notice.set(
        res.ok
          ? tr(
              `连接成功 (${res.latency_ms}ms) · 发现 ${res.tools.length} 个工具`,
              `Connected (${res.latency_ms}ms) · Discovered ${res.tools.length} tool(s)`,
            )
          : res.error || tr("连接测试失败", "Connection test failed"),
      );
      p.onChanged();
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      testing.set(false);
    }
  }

  async function confirmAndTestStdio() {
    busy.set(true);
    notice.set("");
    try {
      await v2McpConfirmStdio({ server_id: srv().id, confirmed: true });
      const res = await v2McpTest({ server_id: srv().id, workspace_id: p.workspaceId });
      notice.set(
        res.ok
          ? tr(
              `已确认命令并连通 (${res.latency_ms}ms) · 发现 ${res.tools.length} 个工具`,
              `Confirmed & connected (${res.latency_ms}ms) · ${res.tools.length} tool(s) discovered`,
            )
          : tr("已确认启动命令；", "Command confirmed; ") + (res.error || tr("稍后可重试连接", "retry test anytime")),
      );
      p.onChanged();
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function startOAuth() {
    busy.set(true);
    notice.set("");
    try {
      const session = await v2McpOAuthStart({ server_id: srv().id });
      notice.set(
        session.authorize_url
          ? tr("已在浏览器打开授权页面，完成后自动同步令牌…", "Opened browser authorization; token will sync automatically…")
          : tr("已发起 OAuth 2.1 授权流程", "OAuth 2.1 flow started"),
      );
      p.onChanged();
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function revokeOAuth() {
    busy.set(true);
    try {
      await v2McpOAuthRevoke({ server_id: srv().id });
      notice.set(tr("已吊销 OAuth 令牌并清理本地缓存", "OAuth token revoked and purged"));
      p.onChanged();
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function updateScope(patch: {
    scope?: McpCapabilityScope;
    enabled?: boolean;
    direct_mode?: boolean;
    instance_policy?: McpInstancePolicy;
  }) {
    try {
      const nextScope = patch.scope ?? srv().scope;
      await v2McpSetScope({
        server_id: srv().id,
        scope: nextScope,
        workspace_ids:
          nextScope === "workspace" && p.workspaceId
            ? [...new Set([...srv().workspace_ids, p.workspaceId])]
            : srv().workspace_ids,
        enabled: patch.enabled ?? srv().enabled,
        direct_mode: patch.direct_mode ?? srv().direct_mode,
        instance_policy: patch.instance_policy ?? srv().instance_policy,
      });
      p.onChanged();
    } catch (e) {
      notice.set((e as Error).message);
    }
  }

  async function updateToolPolicy(
    toolName: string,
    patch: { enabled?: boolean; approval?: McpApprovalPolicy; pinned?: boolean },
  ) {
    try {
      await v2McpSetToolPolicy({
        server_id: srv().id,
        tool_name: toolName,
        enabled: patch.enabled,
        approval: patch.approval,
        pinned: patch.pinned,
      });
      p.onChanged();
    } catch (e) {
      notice.set((e as Error).message);
    }
  }

  const argRuleTool = signal<string | null>(null);
  const argRulePath = signal("");
  const argRuleOp = signal<ArgConditionOp>("contains");
  const argRuleValue = signal("");
  const argRuleEffect = signal<PolicyEffect>("deny");

  async function saveToolArgRule(toolName: string) {
    const jp = argRulePath().trim();
    const val = argRuleValue().trim();
    if (!jp || !val) {
      notice.set(tr("请填写参数路径与匹配值", "Enter argument path and match value"));
      return;
    }
    busy.set(true);
    try {
      await v2PolicyUpsert({
        name: `${srv().slug}/${toolName} · ${jp}`,
        effect: argRuleEffect(),
        scope: p.workspaceId
          ? { kind: "workspace", workspace_id: p.workspaceId }
          : { kind: "global" },
        origin: "user_configured",
        target: {
          kind: "mcp_tool",
          server_id: srv().id,
          tool_pattern: toolName,
          arg_conditions: [{ json_path: jp, op: argRuleOp(), value: val }],
        },
        enabled: true,
      });
      argRuleTool.set(null);
      argRulePath.set("");
      argRuleValue.set("");
      notice.set(
        tr(
          `已为 ${toolName} 添加参数护栏规则（可在「安全护栏」统一管理）`,
          `Added parameter guardrail for ${toolName} (manage in Guardrails)`,
        ),
      );
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function setAllToolPolicies(approval: McpApprovalPolicy) {
    busy.set(true);
    try {
      for (const tool of srv().tools) {
        if (tool.approval !== approval) {
          await v2McpSetToolPolicy({
            server_id: srv().id,
            tool_name: tool.name,
            approval,
          });
        }
      }
      notice.set(
        approval === "auto"
          ? tr("已将全部工具设为自动放行", "All tools set to Auto")
          : tr("已将全部工具设为每次询问（进入收件箱审批）", "All tools set to Ask (Inbox approval)"),
      );
      p.onChanged();
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function approveQuarantinedTool(toolName: string) {
    busy.set(true);
    try {
      await v2McpApproveQuarantine({ server_id: srv().id, tool_name: toolName });
      notice.set(
        tr(`已批准「${toolName}」的新 Schema 并解除隔离`, `Approved new schema for "${toolName}" and lifted quarantine`),
      );
      p.onChanged();
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  function toolRiskLabel(risk: ToolRiskClass): string {
    switch (risk) {
      case "destructive":
        return tr("高危", "Destructive");
      case "write":
        return tr("写入", "Write");
      default:
        return tr("只读", "Read");
    }
  }

  async function toggleAudits() {
    const next = !showAudits();
    showAudits.set(next);
    if (next) {
      try {
        const res = await v2McpAuditList({ server_id: srv().id, limit: 25 });
        audits.set(res.entries);
      } catch (e) {
        notice.set((e as Error).message);
      }
    }
  }

  async function prepareDelete() {
    busy.set(true);
    try {
      const check = await v2McpDelete({ server_id: srv().id, force: false });
      if (check.deleted) {
        deleteDialogOpen.set(false);
        p.onDeleted(tr(`已卸载 MCP 服务「${srv().name}」`, `Uninstalled MCP server "${srv().name}"`));
        return;
      }
      deleteWarnings.set(check.warnings);
      deleteDialogOpen.set(true);
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function confirmForceDelete() {
    busy.set(true);
    try {
      const res = await v2McpDelete({ server_id: srv().id, force: true });
      deleteDialogOpen.set(false);
      p.onDeleted(
        tr(
          `已卸载「${srv().name}」（停止 ${res.stopped_instances} 实例 · 清理 ${res.cleared_secrets} 密钥）`,
          `Uninstalled "${srv().name}" (${res.stopped_instances} stopped, ${res.cleared_secrets} secrets purged)`,
        ),
      );
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  const approvalItems: { value: McpApprovalPolicy; title: string }[] = [
    { value: "auto", title: tr("自动放行", "Auto") },
    { value: "ask", title: tr("每次询问", "Ask") },
    { value: "deny", title: tr("拒绝", "Deny") },
  ];

  return (
    <View testID="mcp-detail-view" style={{ gap: 20 }}>
      {/* Clean back header (non-destructive action only) */}
      <View style={{ ...row, marginHorizontal: -8, justifyContent: "space-between", alignItems: "center" }}>
        <Quiet
          id="mcp-detail-back"
          icon="chevron_left"
          label={tr("Skills 与 MCP", "Skills & MCP")}
          action={p.onBack}
        />
        <View style={{ ...row, gap: 8 }}>
          <ActionButton
            variant="ghost"
            size="sm"
            testID="mcp-edit-btn"
            onPress={() => p.onEdit(srv())}
          >
            {tr("编辑配置", "Edit Config")}
          </ActionButton>
          <ActionButton
            variant="outline"
            size="sm"
            testID="mcp-test-btn"
            loading={testing()}
            disabled={srv().transport === "stdio" && !srv().stdio_confirmed}
            onPress={() => void runTest()}
          >
            {tr("测试连接", "Test Connection")}
          </ActionButton>
        </View>
      </View>

      {/* Branded Title Block matching ProviderDetailView */}
      <View style={{ ...row, gap: 14, alignItems: "center" }}>
        <CapabilityMark kind="mcp" transport={srv().transport} size={40} />
        <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
          <Text style={{ ...text(21, 580), letterSpacing: -0.4, numberOfLines: 1 }}>{srv().name}</Text>
          <View style={{ ...row, gap: 7, alignItems: "center" }}>
            <View style={{ width: 7, height: 7, borderRadius: radii.round, backgroundColor: healthDotColor(srv().health), flexShrink: 0 }} />
            <Text style={{ ...text(12, 500, srv().health === "error" ? t().danger : srv().health === "needs_confirmation" ? t().warning : t().muted), flexShrink: 0 }}>
              {healthLabel(srv().health)}
            </Text>
            <Text style={{ ...muted(12), flexShrink: 0 }}>· {transportLabel(srv().transport)}</Text>
            <Text style={{ ...muted(12), fontFamily: "Menlo", flex: 1, minWidth: 0, numberOfLines: 1 }}>
              · {shortEndpoint(srv())}
            </Text>
          </View>
        </View>
        <Switch
          testID="mcp-detail-enabled"
          checked={srv().enabled}
          accessibilityLabel={tr("启用服务", "Enable Server")}
          onChange={(e) => void updateScope({ enabled: e.checked })}
        />
      </View>

      <If when={notice() || srv().health_error}>
        <Text style={text(12, 480, srv().health_error && !notice() ? t().danger : t().primary)}>
          {notice() || srv().health_error}
        </Text>
      </If>

      {/* Restrained Stdio Security Gate */}
      <If when={srv().transport === "stdio" && !srv().stdio_confirmed}>
        <View
          testID="mcp-stdio-gate"
          style={{
            gap: 10,
            padding: 14,
            borderRadius: radii.field,
            borderWidth: 1,
            borderColor: t().line,
            backgroundColor: t().fill,
          }}
        >
          <View style={{ ...row, gap: 7 }}>
            <Icon name="shield_check" size={14} color={t().warning} />
            <Text style={text(13, 560, t().warning)}>
              {tr("首次运行前请核对本地启动命令", "Confirm Local Command Before First Run")}
            </Text>
          </View>
          <View selectable>
            <Text style={{ ...text(12, 450), fontFamily: "Menlo" }}>
              {[srv().command || "", ...srv().args].join(" ")}
            </Text>
          </View>
          <View style={{ ...row, gap: 8 }}>
            <Quiet
              id="mcp-confirm-stdio-btn"
              primary
              disabled={busy()}
              label={tr("确认命令并测试连接", "Confirm & Test Connection")}
              action={() => void confirmAndTestStdio()}
            />
          </View>
        </View>
      </If>

      {/* Remote OAuth 2.1 Section */}
      <If when={srv().transport !== "stdio"}>
        <View style={{ ...row, gap: 14, paddingTop: 16, borderTopWidth: 1, borderColor: t().line, alignItems: "center" }}>
          <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
            <View style={{ ...row, gap: 7 }}>
              <Text style={text(13, 550)}>{tr("远程账号授权（OAuth 2.1）", "Remote Sign-in (OAuth 2.1)")}</Text>
              <If when={srv().oauth_status === "authorized"}>
                <Text style={text(11, 520, t().success)}>{tr("已授权", "Authorized")}</Text>
              </If>
            </View>
            <Text style={muted(12)}>{oauthDescription(srv().oauth_status)}</Text>
          </View>
          <ActionButton
            variant="outline"
            size="sm"
            testID="mcp-oauth-start-btn"
            loading={busy()}
            onPress={() => void startOAuth()}
          >
            {srv().oauth_status === "authorized"
              ? tr("重新授权", "Re-authorize")
              : tr("浏览器授权", "Sign in via Browser")}
          </ActionButton>
          <If when={srv().oauth_status === "authorized"}>
            <ActionButton
              variant="ghost"
              size="sm"
              testID="mcp-oauth-revoke-btn"
              onPress={() => void revokeOAuth()}
            >
              {tr("吊销", "Revoke")}
            </ActionButton>
          </If>
        </View>
      </If>

      {/* Scope, Instance Policy & Direct Mode */}
      <View style={{ gap: 14, paddingTop: 16, borderTopWidth: 1, borderColor: t().line }}>
        <View style={{ ...row, justifyContent: "space-between", alignItems: "center", gap: 12, flexWrap: "wrap" }}>
          <View style={{ gap: 2 }}>
            <Text style={text(13, 540)}>{tr("生效范围", "Scope")}</Text>
            <Text style={muted(11)}>{tr("决定哪些工作区可使用此服务", "Controls which workspaces receive this server")}</Text>
          </View>
          <ScopeSegment
            id="mcp-detail-scope"
            value={srv().scope}
            workspaceAvailable={!!p.workspaceId || srv().workspace_ids.length > 0}
            onChange={(next) => void updateScope({ scope: next })}
          />
        </View>

        <View style={{ ...row, justifyContent: "space-between", alignItems: "center", gap: 12 }}>
          <View style={{ flex: 1, gap: 2 }}>
            <Text style={text(13, 540)}>{tr("实例隔离策略", "Instance Policy")}</Text>
            <Text style={muted(11)}>
              {tr("依赖工作目录的服务建议按工作区隔离", "Workspace isolation is recommended for directory-scoped tools")}
            </Text>
          </View>
          <View style={{ width: 200 }}>
            <Select
              size="sm"
              style={{ width: "100%" }}
              triggerTestID="mcp-detail-policy"
              accessibilityLabel={tr("实例隔离策略", "Instance Policy")}
              value={srv().instance_policy}
              items={[
                { value: "workspace", title: tr("按工作区隔离", "Per Workspace") },
                { value: "global", title: tr("全局共享", "Global Shared") },
                { value: "per_run", title: tr("按每次运行启停", "Per Run") },
              ]}
              onChange={(e) => { if (e.value) void updateScope({ instance_policy: e.value as McpInstancePolicy }); }}
            />
          </View>
        </View>

        <View style={{ ...row, gap: 12, alignItems: "center" }}>
          <View style={{ flex: 1, gap: 2 }}>
            <Text style={text(13, 540)}>{tr("直连例外", "Direct Mode Exception")}</Text>
            <Text style={muted(11)}>
              {tr("开启后跳过 Legato 中枢聚合，按执行者原生格式直接注入。", "Bypass Legato Hub aggregation and inject natively per Harness.")}
            </Text>
          </View>
          <Switch
            testID="mcp-detail-direct"
            checked={srv().direct_mode}
            accessibilityLabel={tr("直连例外", "Direct Mode")}
            onChange={(e) => void updateScope({ direct_mode: e.checked })}
          />
        </View>
      </View>

      {/* Per-Tool Approval & Toggle Table */}
      <View style={{ gap: 10, paddingTop: 16, borderTopWidth: 1, borderColor: t().line }}>
        <View style={{ ...row, justifyContent: "space-between", alignItems: "center", gap: 8 }}>
          <Text style={muted(12, 560)}>
            {tr(`工具与审批策略 (${srv().tools.length})`, `Tools & Approvals (${srv().tools.length})`)}
          </Text>
          <If
            when={srv().tools.length > 0}
            else={
              <Text style={muted(11)}>
                {tr("「每次询问」将自动推入收件箱审批", "“Ask” routes tool calls to Inbox")}
              </Text>
            }
          >
            <View style={{ ...row, gap: 4 }}>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="mcp-tools-all-auto"
                disabled={busy()}
                onPress={() => void setAllToolPolicies("auto")}
              >
                {tr("全部自动", "All Auto")}
              </ActionButton>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="mcp-tools-all-ask"
                disabled={busy()}
                onPress={() => void setAllToolPolicies("ask")}
              >
                {tr("全部询问", "All Ask")}
              </ActionButton>
            </View>
          </If>
        </View>

        <If
          when={srv().tools.length > 0}
          else={
            <View style={{ ...row, gap: 12, paddingVertical: 8, alignItems: "center" }}>
              <Text style={{ ...muted(12), flex: 1 }}>
                {srv().transport === "stdio" && !srv().stdio_confirmed
                  ? tr("请先在上方确认本地启动命令，确认后将自动拉取工具列表。", "Confirm the launch command above to discover tools automatically.")
                  : tr("尚未拉取工具列表，测试连接后即可按单个工具配置审批策略。", "No tools discovered yet. Run a connection test to inspect tools.")}
              </Text>
              <If when={srv().transport !== "stdio" || srv().stdio_confirmed}>
                <ActionButton variant="outline" size="xs" loading={testing()} onPress={() => void runTest()}>
                  {tr("立即探测工具", "Discover Tools")}
                </ActionButton>
              </If>
            </View>
          }
        >
          <View style={{ borderTopWidth: 1, borderColor: t().line }}>
            <Each of={srv().tools} key={(tool) => tool.name}>
              {(tool) => (
                <View
                  testID={"mcp-tool-row-" + tool().name}
                  style={{ gap: 8, paddingVertical: 10, borderBottomWidth: 1, borderColor: t().line }}
                >
                  <View style={{ ...row, gap: 10, alignItems: "center" }}>
                    <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                      <View style={{ ...row, gap: 7, alignItems: "center", flexWrap: "wrap" }}>
                        <Text style={{ ...text(13, 540), fontFamily: "Menlo", numberOfLines: 1 }}>
                          {tool().namespaced_name}
                        </Text>
                        <Text
                          testID={"mcp-tool-risk-" + tool().name}
                          style={{
                            ...text(
                              10.5,
                              560,
                              tool().risk_class === "destructive"
                                ? t().danger
                                : tool().risk_class === "write"
                                  ? t().primary
                                  : t().muted,
                            ),
                            paddingHorizontal: 6,
                            paddingVertical: 1,
                            borderRadius: radii.tag,
                            backgroundColor:
                              tool().risk_class === "destructive"
                                ? t().danger + "16"
                                : tool().risk_class === "write"
                                  ? t().primary + "14"
                                  : t().fill,
                          }}
                        >
                          {toolRiskLabel(tool().risk_class)}
                        </Text>
                        <If when={tool().quarantined}>
                          <Text
                            style={{
                              ...text(10.5, 600, t().warning),
                              paddingHorizontal: 6,
                              paddingVertical: 1,
                              borderRadius: radii.tag,
                              backgroundColor: t().warning + "1A",
                            }}
                          >
                            {tr("Schema 变更已隔离", "Quarantined")}
                          </Text>
                        </If>
                      </View>
                      <If when={tool().description}>
                        <Text style={{ ...muted(11), numberOfLines: 1 }}>{tool().description}</Text>
                      </If>
                    </View>
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      testID={"mcp-tool-pin-" + tool().name}
                      tooltip={tr(
                        "固定直出：渐进发现模式下仍直接暴露给模型",
                        "Pin tool: always expose directly even in progressive discovery mode",
                      )}
                      onPress={() => void updateToolPolicy(tool().name, { pinned: !tool().pinned })}
                      style={[
                        actionLayout.row,
                        {
                          height: 24,
                          paddingHorizontal: 7,
                          borderRadius: radii.tag,
                          backgroundColor: tool().pinned ? t().primary + "16" : "transparent",
                        },
                      ]}
                    >
                      <Text
                        style={
                          tool().pinned ? text(11, 580, t().primary) : muted(11, 500)
                        }
                      >
                        {tool().pinned ? tr("已固定", "Pinned") : tr("固定", "Pin")}
                      </Text>
                    </ActionButton>
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      testID={"mcp-tool-argrule-" + tool().name}
                      tooltip={tr("按参数内容配置拦截/询问护栏", "Add parameter-level guardrail rule")}
                      onPress={() => {
                        if (argRuleTool() === tool().name) {
                          argRuleTool.set(null);
                        } else {
                          argRuleTool.set(tool().name);
                          argRulePath.set("");
                          argRuleValue.set("");
                        }
                      }}
                      style={[
                        actionLayout.row,
                        {
                          height: 24,
                          paddingHorizontal: 7,
                          borderRadius: radii.tag,
                          backgroundColor:
                            argRuleTool() === tool().name ? t().hover : "transparent",
                        },
                      ]}
                    >
                      <Text style={muted(11, 500)}>{tr("参数规则", "Args")}</Text>
                    </ActionButton>
                    <View style={{ width: 108 }}>
                      <Select
                        size="sm"
                        style={{ width: "100%" }}
                        triggerTestID={"mcp-tool-approval-" + tool().name}
                        accessibilityLabel={tr(`审批策略：${tool().name}`, `Approval for ${tool().name}`)}
                        value={tool().approval}
                        items={approvalItems}
                        onChange={(e) => {
                          if (e.value) void updateToolPolicy(tool().name, { approval: e.value as McpApprovalPolicy });
                        }}
                      />
                    </View>
                    <Switch
                      testID={"mcp-tool-enabled-" + tool().name}
                      checked={tool().enabled}
                      accessibilityLabel={tool().name}
                      onChange={(e) => void updateToolPolicy(tool().name, { enabled: e.checked })}
                    />
                  </View>
                  <If when={argRuleTool() === tool().name}>
                    <View
                      testID={"mcp-tool-argrule-form-" + tool().name}
                      style={{
                        gap: 8,
                        padding: 10,
                        borderRadius: radii.field,
                        borderWidth: 1,
                        borderColor: t().line,
                        backgroundColor: t().fill,
                      }}
                    >
                      <Text style={text(12, 560)}>
                        {p.workspaceId
                          ? tr(`为 ${tool().name} 添加工作区参数规则`, `Workspace rule for ${tool().name}`)
                          : tr(`为 ${tool().name} 添加全局参数规则`, `Global rule for ${tool().name}`)}
                      </Text>
                      <View style={{ ...row, gap: 8, flexWrap: "wrap", alignItems: "flex-end" }}>
                        <View style={{ flex: 1, minWidth: 110 }}>
                          <Field>
                            <FieldLabel>
                              <Text>{tr("参数路径", "Arg Path")}</Text>
                            </FieldLabel>
                            <Input
                              size="md"
                              placeholder="url / sql / path"
                              value={argRulePath()}
                              onChange={({ value }) => argRulePath.set(value)}
                            />
                          </Field>
                        </View>
                        <View style={{ width: 148 }}>
                          <Field>
                            <FieldLabel>
                              <Text>{tr("条件", "Op")}</Text>
                            </FieldLabel>
                            <Select
                              size="md"
                              style={{ width: "100%" }}
                              value={argRuleOp()}
                              items={[
                                { value: "equals", title: tr("等于", "Equals") },
                                { value: "starts_with", title: tr("前缀", "Starts With") },
                                { value: "contains", title: tr("包含", "Contains") },
                                { value: "not_contains", title: tr("不包含", "Not Contains") },
                                { value: "regex", title: tr("正则", "Regex") },
                                { value: "host_in", title: tr("URL 主机", "Host In") },
                              ]}
                              onChange={(e) => {
                                if (e.value) argRuleOp.set(e.value as ArgConditionOp);
                              }}
                            />
                          </Field>
                        </View>
                        <View style={{ flex: 1, minWidth: 120 }}>
                          <Field>
                            <FieldLabel>
                              <Text>{tr("匹配值", "Value")}</Text>
                            </FieldLabel>
                            <Input
                              size="md"
                              placeholder="evil.com"
                              value={argRuleValue()}
                              onChange={({ value }) => argRuleValue.set(value)}
                            />
                          </Field>
                        </View>
                        <View style={{ width: 108 }}>
                          <Field>
                            <FieldLabel>
                              <Text>{tr("效果", "Effect")}</Text>
                            </FieldLabel>
                            <Select
                              size="md"
                              style={{ width: "100%" }}
                              value={argRuleEffect()}
                              items={[
                                { value: "deny", title: tr("拒绝", "Deny") },
                                { value: "ask", title: tr("询问", "Ask") },
                                { value: "allow", title: tr("放行", "Allow") },
                              ]}
                              onChange={(e) => {
                                if (e.value) argRuleEffect.set(e.value as PolicyEffect);
                              }}
                            />
                          </Field>
                        </View>
                      </View>
                      <View style={{ ...row, justifyContent: "flex-end", gap: 6 }}>
                        <ActionButton variant="ghost" size="xs" onPress={() => argRuleTool.set(null)}>
                          {tr("取消", "Cancel")}
                        </ActionButton>
                        <ActionButton
                          variant="default"
                          size="xs"
                          loading={busy()}
                          onPress={() => void saveToolArgRule(tool().name)}
                        >
                          {tr("保存参数护栏", "Save Rule")}
                        </ActionButton>
                      </View>
                    </View>
                  </If>
                  <If when={tool().quarantined}>
                    <View
                      testID={"mcp-quarantine-banner-" + tool().name}
                      style={{
                        ...row,
                        gap: 10,
                        paddingHorizontal: 10,
                        paddingVertical: 8,
                        borderRadius: radii.field,
                        borderWidth: 1,
                        borderColor: t().warning + "44",
                        backgroundColor: t().warning + "0E",
                        alignItems: "center",
                      }}
                    >
                      <Icon name="circle_alert" size={13.5} color={t().warning} />
                      <Text style={{ ...text(11.5, 480, t().ink), flex: 1, lineHeight: 16 }}>
                        {tool().quarantine_reason ||
                          tr(
                            "检测到上游工具描述或参数 Schema 发生漂移，为防工具投毒已自动隔离。",
                            "Upstream tool description or input schema changed; quarantined to prevent tool poisoning.",
                          )}
                      </Text>
                      <ActionButton
                        variant="outline"
                        size="xs"
                        testID={"mcp-approve-quarantine-" + tool().name}
                        disabled={busy()}
                        onPress={() => void approveQuarantinedTool(tool().name)}
                      >
                        {tr("批准新 Schema", "Approve Schema")}
                      </ActionButton>
                    </View>
                  </If>
                </View>
              )}
            </Each>
          </View>
        </If>
      </View>

      {/* Audit Logs Disclosure */}
      <View style={{ gap: 8, paddingTop: 12, borderTopWidth: 1, borderColor: t().line }}>
        <ActionButton
          variant="ghost"
          size="xs"
          testID="mcp-audit-toggle"
          onPress={() => void toggleAudits()}
          style={[actionLayout.row, { ...row, gap: 6, alignSelf: "flex-start" }]}
        >
          <Icon name={showAudits() ? "chevron_down" : "chevron_right"} size={12} />
          <Text style={muted(12, 520)}>{tr("查看调用审计日志", "View Tool Audit Log")}</Text>
        </ActionButton>
        <If when={showAudits()}>
          <If
            when={audits().length > 0}
            else={<Text style={muted(12)}>{tr("暂无工具调用记录。", "No tool calls logged yet.")}</Text>}
          >
            <View style={{ borderTopWidth: 1, borderColor: t().line }}>
              <Each of={audits()} key={(a) => a.id}>
                {(entry) => (
                  <View style={{ ...row, gap: 8, paddingVertical: 8, borderBottomWidth: 1, borderColor: t().line }}>
                    <Text style={{ ...text(12, 520), fontFamily: "Menlo", flex: 1, numberOfLines: 1 }}>
                      {entry().namespaced_name}
                    </Text>
                    <Text style={text(11, 500, entry().is_error ? t().danger : t().muted)}>
                      {entry().approval_outcome}
                    </Text>
                    <Text style={muted(11)}>{entry().duration_ms}ms</Text>
                    <Text style={muted(11)}>{formatTimeShort(entry().created_at)}</Text>
                  </View>
                )}
              </Each>
            </View>
          </If>
        </If>
      </View>

      {/* Calm Footer Danger Row matching ProviderDetailView */}
      <View style={{ ...row, gap: 10, paddingTop: 16, borderTopWidth: 1, borderColor: t().line }}>
        <Quiet
          id="mcp-delete-trigger"
          label={tr("卸载此 MCP 服务…", "Uninstall MCP Server…")}
          action={() => {
            deleteWarnings.set([]);
            deleteDialogOpen.set(true);
          }}
        />
        <View style={{ flex: 1 }} />
        <Text style={muted(11)}>{tr("绝不改动本机原生配置", "Never touches native configs")}</Text>
      </View>

      {/* Uninstall Confirmation AlertDialog */}
      <AlertDialog
        open={deleteDialogOpen()}
        onOpenChange={(e) => { if (!e.open && e.reason !== "select") deleteDialogOpen.set(false); }}
      >
        <AlertDialogContent size="sm">
          <AlertDialogHeader>
            <AlertDialogTitle>{tr(`卸载 ${srv().name}`, `Uninstall ${srv().name}`)}</AlertDialogTitle>
            <AlertDialogDescription>
              {deleteWarnings().length > 0
                ? tr(
                    `以下工作流引用了此服务：${deleteWarnings().map((w) => w.workflow_name).join("、")}。确认卸载将停止全部实例、删除配置、清除 Vault 密钥并吊销 OAuth 令牌。`,
                    `Referenced by workflows: ${deleteWarnings().map((w) => w.workflow_name).join(", ")}. Uninstalling stops instances, deletes config, purges Vault secrets, and revokes OAuth tokens.`,
                  )
                : tr(
                    "确认后将停止运行中的实例、删除 Legato 配置、清除 Vault 加密密钥并吊销 OAuth 令牌。不会修改本机各执行者的原生配置文件。",
                    "Stops running instances, deletes Legato config, purges Vault secrets, and revokes OAuth tokens. Native Harness configs remain untouched.",
                  )}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{tr("取消", "Cancel")}</AlertDialogCancel>
            <ActionButton
              variant="destructive"
              size="sm"
              testID="mcp-confirm-delete-btn"
              loading={busy()}
              onPress={() => void (deleteWarnings().length > 0 ? confirmForceDelete() : prepareDelete())}
            >
              {deleteWarnings().length > 0
                ? tr("忽略提醒并卸载", "Force Uninstall")
                : tr("确认卸载", "Uninstall")}
            </ActionButton>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Skill Install Subview (Create, Git URL, Local Path, Zip)
// ---------------------------------------------------------------------------

function SkillInstallView(p: {
  workspaceId: string | undefined;
  onBack: () => void;
  onInstalled: (msg: string) => void;
}) {
  const sourceTab = signal<"create" | "git" | "local" | "zip">("create");
  const scope = signal<McpCapabilityScope>("global");

  const name = signal("");
  const description = signal("");
  const body = signal("");
  const showCustomBody = signal(false);
  const gitUrl = signal("");
  const gitRef = signal("");
  const gitSubdir = signal("");
  const localPath = signal("");
  const zipPath = signal("");

  const preview = signal<SkillPreviewResult | null>(null);
  const busy = signal(false);
  const error = signal("");

  function buildParams(): {
    source_kind: SkillSourceKind;
    path?: string;
    zip_path?: string;
    git_url?: string;
    git_ref?: string;
    git_subdir?: string;
    name?: string;
    description?: string;
    content_md?: string;
  } {
    switch (sourceTab()) {
      case "git":
        return {
          source_kind: "git",
          git_url: gitUrl().trim(),
          git_ref: gitRef().trim() || undefined,
          git_subdir: gitSubdir().trim() || undefined,
        };
      case "local": {
        const trimmed = localPath().trim();
        const isFile = trimmed.toLowerCase().endsWith(".md");
        return {
          source_kind: isFile ? "local_file" : "local_dir",
          path: trimmed,
        };
      }
      case "zip":
        return {
          source_kind: "zip",
          zip_path: zipPath().trim(),
        };
      default:
        return {
          source_kind: "created_in_legato",
          name: name().trim(),
          description: description().trim(),
          content_md: body().trim() || undefined,
        };
    }
  }

  async function runPreview() {
    busy.set(true);
    error.set("");
    try {
      const res = await v2SkillPreview(buildParams());
      preview.set(res);
    } catch (e) {
      error.set((e as Error).message);
      preview.set(null);
    } finally {
      busy.set(false);
    }
  }

  async function install() {
    busy.set(true);
    error.set("");
    try {
      const res = await v2SkillInstall({
        ...buildParams(),
        scope: scope(),
        workspace_id: scope() === "workspace" ? p.workspaceId : undefined,
        enabled: true,
      });
      p.onInstalled(tr(`已安装 Skill「${res.skill.name}」`, `Installed skill "${res.skill.name}"`));
    } catch (e) {
      error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  return (
    <View testID="skill-install-view" style={{ gap: 20 }}>
      <View style={{ ...row, marginHorizontal: -8 }}>
        <Quiet
          id="skill-install-back"
          icon="chevron_left"
          label={tr("Skills 与 MCP", "Skills & MCP")}
          action={p.onBack}
        />
      </View>

      <View style={{ ...row, gap: 14 }}>
        <CapabilityMark kind="skill" size={40} />
        <View style={{ flex: 1, gap: 3 }}>
          <Text style={{ ...text(21, 580), letterSpacing: -0.4 }}>
            {tr("安装或新建 Skill", "Install or Create Skill")}
          </Text>
          <Text style={muted(12)}>
            {tr(
              "自动校验 SKILL.md 规范并列出可执行脚本；运行时按需渐进披露，不膨胀上下文。",
              "Validates SKILL.md frontmatter and flags executable scripts; dispatched progressively at runtime.",
            )}
          </Text>
        </View>
      </View>

      <Tabs
        value={sourceTab()}
        onChange={(e) => {
          sourceTab.set(e.value as "create" | "git" | "local" | "zip");
          preview.set(null);
          error.set("");
        }}
      >
        <TabsList variant="line" size="sm" accessibilityLabel={tr("安装来源", "Install Source")}>
          <TabsTrigger value="create" testID="skill-src-create">{tr("新建 Skill", "Create New")}</TabsTrigger>
          <TabsTrigger value="git" testID="skill-src-git">{tr("Git 仓库", "Git URL")}</TabsTrigger>
          <TabsTrigger value="local" testID="skill-src-local">{tr("本地目录 / 文件", "Local Path")}</TabsTrigger>
          <TabsTrigger value="zip" testID="skill-src-zip">{tr("Zip 压缩包", "Zip Archive")}</TabsTrigger>
        </TabsList>

        <TabsContent value="create">
          <View style={{ gap: 14, paddingTop: 16 }}>
            <View style={{ gap: 5 }}>
              <Field>
                <FieldLabel><Text>{tr("Skill 名称", "Skill Name")}</Text></FieldLabel>
                <Input
                  size="md"
                  cleanable={false}
                  testID="skill-create-name"
                  accessibilityLabel={tr("Skill 名称", "Skill Name")}
                  value={name()}
                  placeholder={tr("例如：code-review-checklist", "e.g. code-review-checklist")}
                  autoCorrect={false}
                  onChange={(e) => name.set(e.value)}
                />
              </Field>
              <Text style={muted(11)}>
                {tr(
                  `对话中输入 $${slugifyPreview(name())} 即可定向触发`,
                  `Invoke in chat anytime with $${slugifyPreview(name())}`,
                )}
              </Text>
            </View>

            <Field>
              <FieldLabel><Text>{tr("一句话描述（决定自动触发时机）", "One-line Description (triggers progressive disclosure)")}</Text></FieldLabel>
              <Input
                size="md"
                cleanable={false}
                testID="skill-create-desc"
                accessibilityLabel={tr("一句话描述", "Description")}
                value={description()}
                placeholder={tr("说明它做什么、在什么任务下使用", "Explain what it does and when to apply it")}
                onChange={(e) => description.set(e.value)}
              />
            </Field>

            <View style={{ gap: 8 }}>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="skill-create-body-toggle"
                onPress={() => showCustomBody.set(!showCustomBody())}
                style={[actionLayout.row, { ...row, gap: 6, alignSelf: "flex-start" }]}
              >
                <Icon name={showCustomBody() ? "chevron_down" : "chevron_right"} size={12} />
                <Text style={muted(12, 520)}>
                  {tr("自定义完整 SKILL.md 正文（可选，留空自动生成模板）", "Customize SKILL.md content (optional; auto-scaffolded if blank)")}
                </Text>
              </ActionButton>
              <If when={showCustomBody()}>
                <Textarea
                  testID="skill-create-body"
                  accessibilityLabel={tr("SKILL.md 正文", "SKILL.md Content")}
                  value={body()}
                  autoCorrect={false}
                  autoCapitalize="none"
                  placeholder={"---\nname: my-skill\ndescription: ...\n---\n\n# Steps\n"}
                  submitBehavior="newline"
                  onChange={(e) => body.set(e.value)}
                  size="sm"
                  class="font-mono"
                  style={{ height: 132 }}
                />
              </If>
            </View>
          </View>
        </TabsContent>

        <TabsContent value="git">
          <View style={{ gap: 14, paddingTop: 16 }}>
            <Field>
              <FieldLabel><Text>{tr("Git 仓库地址", "Git Repository URL")}</Text></FieldLabel>
              <Input
                size="md"
                cleanable={false}
                testID="skill-git-url"
                accessibilityLabel="Git URL"
                value={gitUrl()}
                placeholder="https://github.com/org/skills-repo.git"
                autoCorrect={false}
                onChange={(e) => gitUrl.set(e.value)}
              />
            </Field>
            <View style={{ ...row, gap: 12, alignItems: "flex-end" }}>
              <View style={{ flex: 1, minWidth: 0 }}>
                <Field>
                  <FieldLabel><Text>{tr("分支或 Tag（可选）", "Branch / Tag (optional)")}</Text></FieldLabel>
                  <Input
                    size="md"
                    cleanable={false}
                    testID="skill-git-ref"
                    accessibilityLabel="Git Ref"
                    value={gitRef()}
                    placeholder="main"
                    autoCorrect={false}
                    onChange={(e) => gitRef.set(e.value)}
                  />
                </Field>
              </View>
              <View style={{ flex: 1, minWidth: 0 }}>
                <Field>
                  <FieldLabel><Text>{tr("子目录（Monorepo 可选）", "Subdirectory (optional)")}</Text></FieldLabel>
                  <Input
                    size="md"
                    cleanable={false}
                    testID="skill-git-subdir"
                    accessibilityLabel="Git Subdir"
                    value={gitSubdir()}
                    placeholder="skills/code-review"
                    autoCorrect={false}
                    onChange={(e) => gitSubdir.set(e.value)}
                  />
                </Field>
              </View>
            </View>
          </View>
        </TabsContent>

        <TabsContent value="local">
          <View style={{ gap: 10, paddingTop: 16 }}>
            <Field>
              <FieldLabel><Text>{tr("本地目录或 SKILL.md 路径", "Local Folder or SKILL.md Path")}</Text></FieldLabel>
              <Input
                size="md"
                cleanable={false}
                testID="skill-local-path"
                accessibilityLabel={tr("本地路径", "Local Path")}
                value={localPath()}
                placeholder="/Users/you/skills/my-skill"
                autoCorrect={false}
                onChange={(e) => localPath.set(e.value)}
              />
            </Field>
            <Text style={muted(11)}>
              {tr("安装时会完整复制进 Legato 只读能力库，原目录保持不受影响。", "Copied into Legato's read-only library; original directory stays untouched.")}
            </Text>
          </View>
        </TabsContent>

        <TabsContent value="zip">
          <View style={{ gap: 10, paddingTop: 16 }}>
            <Field>
              <FieldLabel><Text>{tr("Zip 压缩包路径", "Zip Archive Path")}</Text></FieldLabel>
              <Input
                size="md"
                cleanable={false}
                testID="skill-zip-path"
                accessibilityLabel={tr("Zip 路径", "Zip Path")}
                value={zipPath()}
                placeholder="/Users/you/Downloads/skill.zip"
                autoCorrect={false}
                onChange={(e) => zipPath.set(e.value)}
              />
            </Field>
            <Text style={muted(11)}>
              {tr("自动防路径穿越解压并扫描内部可执行脚本。", "Extracted safely with Zip-Slip protection and executable script scanning.")}
            </Text>
          </View>
        </TabsContent>
      </Tabs>

      {/* Dedicated Scope Row */}
      <View style={{ ...row, justifyContent: "space-between", alignItems: "center", gap: 12, paddingTop: 14, borderTopWidth: 1, borderColor: t().line }}>
        <View style={{ gap: 2 }}>
          <Text style={text(13, 540)}>{tr("生效范围", "Scope")}</Text>
          <Text style={muted(11)}>{tr("选择全局分发或仅在当前工作区生效", "Available globally or limited to this workspace")}</Text>
        </View>
        <ScopeSegment
          id="skill-install-scope"
          value={scope()}
          workspaceAvailable={!!p.workspaceId}
          onChange={(next) => scope.set(next)}
        />
      </View>

      {/* Validation & Script Risk Preview */}
      <If when={preview()}>
        {(pr) => (
          <View
            testID="skill-preview-card"
            style={{
              gap: 8,
              padding: 14,
              borderRadius: radii.field,
              borderWidth: 1,
              borderColor: t().line,
              backgroundColor: t().fill,
            }}
          >
            <View style={{ ...row, gap: 8, flexWrap: "wrap" }}>
              <Text style={text(13, 560)}>{pr().name}</Text>
              <Text style={{ ...muted(11), fontFamily: "Menlo" }}>${pr().slug}</Text>
              <Text style={muted(11)}>· {tr(`${pr().files.length} 个文件`, `${pr().files.length} file(s)`)}</Text>
            </View>
            <Text style={muted(12)}>{pr().description}</Text>

            <If when={pr().scripts.length > 0}>
              <View style={{ gap: 4, paddingTop: 8, borderTopWidth: 1, borderColor: t().line }}>
                <Text style={text(12, 560, t().warning)}>
                  {tr(
                    `检测到 ${pr().scripts.length} 个可执行脚本（将由执行者按只读绝对路径调用）：`,
                    `Detected ${pr().scripts.length} executable script(s):`,
                  )}
                </Text>
                <Each of={pr().scripts} key={(s) => s.relative_path}>
                  {(sc) => (
                    <Text style={{ ...muted(11), fontFamily: "Menlo" }}>
                      • {sc().relative_path} ({sc().kind})
                    </Text>
                  )}
                </Each>
              </View>
            </If>

            <If when={pr().issues.length > 0}>
              <View style={{ gap: 4, paddingTop: 8, borderTopWidth: 1, borderColor: t().line }}>
                <Each of={pr().issues} key={(i) => `${i.severity}-${i.message}`}>
                  {(iss) => (
                    <Text style={text(11, 480, iss().severity === "error" ? t().danger : t().warning)}>
                      • [{iss().severity}] {iss().message}
                    </Text>
                  )}
                </Each>
              </View>
            </If>
          </View>
        )}
      </If>

      <If when={error()}>
        <Text style={text(12, 480, t().danger)}>{error()}</Text>
      </If>

      <View style={{ ...row, gap: 10, paddingTop: 14, borderTopWidth: 1, borderColor: t().line }}>
        <ActionButton
          variant="outline"
          size="sm"
          testID="skill-preview-btn"
          loading={busy()}
          onPress={() => void runPreview()}
        >
          {tr("校验与预览", "Validate & Preview")}
        </ActionButton>
        <View style={{ flex: 1 }} />
        <Quiet label={tr("取消", "Cancel")} action={p.onBack} />
        <Quiet
          id="skill-install-submit"
          primary
          disabled={busy()}
          label={sourceTab() === "create" ? tr("创建 Skill", "Create Skill") : tr("安装到 Legato", "Install Skill")}
          action={() => void install()}
        />
      </View>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Skill Detail Subview (Built-in Editor, Dirty Tracking, History & Rollback)
// ---------------------------------------------------------------------------

function SkillDetailView(p: {
  skill: SkillView;
  workspaceId: string | undefined;
  onBack: () => void;
  onChanged: (msg?: string) => void;
  onDeleted: (msg: string) => void;
}) {
  const sk = () => p.skill;
  const activeFile = signal("SKILL.md");
  const files = signal<SkillFileEntry[]>([]);
  const loadedText = signal("");
  const editorText = signal("");
  const editNote = signal("");
  const revisions = signal<SkillRevisionView[]>([]);
  const issues = signal<SkillValidationIssue[]>([]);
  const loading = signal(true);
  const saving = signal(false);
  const updating = signal(false);
  const notice = signal("");
  const deleteWarnings = signal<SkillReferenceWarning[]>([]);
  const deleteDialogOpen = signal(false);

  const isDirty = computed(() => editorText() !== loadedText());

  async function loadBody(relPath = "SKILL.md", markBusy = true) {
    if (markBusy) loading.set(true);
    try {
      const [readRes, histRes] = await Promise.all([
        v2SkillRead({ skill_id: sk().id, relative_path: relPath }),
        v2SkillHistory({ skill_id: sk().id }),
      ]);
      activeFile.set(readRes.file_path ?? relPath);
      const content = readRes.file_content ?? readRes.skill_md ?? "";
      loadedText.set(content);
      editorText.set(content);
      files.set(readRes.files);
      revisions.set(histRes.revisions);
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      loading.set(false);
    }
  }

  queueMicrotask(() => void loadBody("SKILL.md", false));

  async function saveEditor() {
    saving.set(true);
    notice.set("");
    try {
      const res = await v2SkillSave({
        skill_id: sk().id,
        relative_path: activeFile(),
        content_md: editorText(),
        note: editNote().trim() || undefined,
      });
      loadedText.set(editorText());
      issues.set(res.validation_issues);
      editNote.set("");
      notice.set(
        tr(`已保存 ${activeFile()}（版本 ${res.revision.revision_id}）`, `Saved ${activeFile()} (${res.revision.revision_id})`),
      );
      await loadBody(activeFile());
      p.onChanged();
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      saving.set(false);
    }
  }

  async function rollbackTo(revId: string) {
    saving.set(true);
    notice.set("");
    try {
      await v2SkillRollback({ skill_id: sk().id, revision_id: revId });
      notice.set(tr(`已恢复到版本 ${revId}`, `Restored revision ${revId}`));
      await loadBody(activeFile());
      p.onChanged();
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      saving.set(false);
    }
  }

  async function pullUpdate() {
    updating.set(true);
    notice.set("");
    try {
      const res = await v2SkillUpdate({ skill_id: sk().id });
      notice.set(
        res.updated
          ? tr("已从来源同步最新内容并记录版本快照", "Updated from source and recorded snapshot")
          : tr("当前已是最新版本", "Already up to date"),
      );
      await loadBody(activeFile());
      p.onChanged();
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      updating.set(false);
    }
  }

  async function updateScope(patch: { scope?: McpCapabilityScope; enabled?: boolean }) {
    try {
      const nextScope = patch.scope ?? sk().scope;
      await v2SkillSetScope({
        skill_id: sk().id,
        scope: nextScope,
        workspace_ids:
          nextScope === "workspace" && p.workspaceId
            ? [...new Set([...sk().workspace_ids, p.workspaceId])]
            : sk().workspace_ids,
        enabled: patch.enabled ?? sk().enabled,
      });
      p.onChanged();
    } catch (e) {
      notice.set((e as Error).message);
    }
  }

  async function tryDelete(force: boolean) {
    saving.set(true);
    try {
      const res = await v2SkillDelete({ skill_id: sk().id, force });
      if (!res.deleted) {
        deleteWarnings.set(res.warnings);
        deleteDialogOpen.set(true);
        return;
      }
      deleteDialogOpen.set(false);
      p.onDeleted(tr(`已从 Legato 卸载「${sk().name}」`, `Uninstalled "${sk().name}" from Legato`));
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      saving.set(false);
    }
  }

  const textFiles = computed(() => files().filter((f) => !f.is_binary));

  return (
    <View testID="skill-detail-view" style={{ gap: 20 }}>
      {/* Clean back header (non-destructive action only) */}
      <View style={{ ...row, marginHorizontal: -8, justifyContent: "space-between", alignItems: "center" }}>
        <Quiet
          id="skill-detail-back"
          icon="chevron_left"
          label={tr("Skills 与 MCP", "Skills & MCP")}
          action={p.onBack}
        />
        <If when={sk().source_kind !== "created_in_legato"}>
          <ActionButton
            variant="outline"
            size="sm"
            testID="skill-update-btn"
            loading={updating()}
            onPress={() => void pullUpdate()}
          >
            {sk().source_kind === "git"
              ? tr("拉取 Git 更新", "Pull Git Update")
              : tr("从来源同步", "Sync from Source")}
          </ActionButton>
        </If>
      </View>

      {/* Branded Title Block matching ProviderDetailView */}
      <View style={{ ...row, gap: 14, alignItems: "center" }}>
        <CapabilityMark kind="skill" size={40} />
        <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
          <View style={{ ...row, gap: 8, flexWrap: "wrap", alignItems: "center" }}>
            <Text style={{ ...text(21, 580), letterSpacing: -0.4 }}>{sk().name}</Text>
            <If when={sk().symlink_health === "broken"}>
              <Badge variant="destructive" testID="skill-symlink-broken">
                {tr("软链失效", "Broken Symlink")}
              </Badge>
            </If>
            <If when={sk().symlink_health === "diverged"}>
              <Badge variant="outline" testID="skill-symlink-diverged">
                {tr("来源已漂移", "Source Diverged")}
              </Badge>
            </If>
            <If when={sk().sync_state === "both_diverged"}>
              <Badge variant="destructive">{tr("与原生有差异", "Diverged")}</Badge>
            </If>
          </View>
          <View style={{ ...row, gap: 7, flexWrap: "wrap" }}>
            <Text style={{ ...muted(12), fontFamily: "Menlo" }}>${sk().slug}</Text>
            <If when={sk().git_commit}>
              <Text style={{ ...muted(12), fontFamily: "Menlo" }}>· {sk().git_commit!.slice(0, 7)}</Text>
            </If>
            <Text style={{ ...muted(12), numberOfLines: 1 }}>· {sk().description}</Text>
          </View>
        </View>
        <Switch
          testID="skill-detail-enabled"
          checked={sk().enabled}
          accessibilityLabel={tr("启用 Skill", "Enable Skill")}
          onChange={(e) => void updateScope({ enabled: e.checked })}
        />
      </View>

      <If when={notice()}>
        <Text style={text(12, 480, t().primary)}>{notice()}</Text>
      </If>

      {/* Scope & Read-Only Path */}
      <View style={{ gap: 12, paddingTop: 16, borderTopWidth: 1, borderColor: t().line }}>
        <View style={{ ...row, justifyContent: "space-between", alignItems: "center", gap: 14 }}>
          <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
            <Text style={text(13, 540)}>{tr("生效范围", "Scope")}</Text>
            <Text style={{ ...muted(11), fontFamily: "Menlo", numberOfLines: 1 }}>
              {sk().root_path}
            </Text>
          </View>
          <ScopeSegment
            id="skill-detail-scope"
            value={sk().scope}
            workspaceAvailable={!!p.workspaceId || sk().workspace_ids.length > 0}
            onChange={(next) => void updateScope({ scope: next })}
          />
        </View>
      </View>

      {/* Executable Scripts Disclosure */}
      <If when={sk().scripts.length > 0}>
        <View style={{ gap: 6, padding: 12, borderRadius: radii.field, borderWidth: 1, borderColor: t().line, backgroundColor: t().fill }}>
          <Text style={text(12, 560, t().warning)}>
            {tr(
              `包含 ${sk().scripts.length} 个可执行脚本（运行时向执行者提供能力库只读绝对路径）：`,
              `Includes ${sk().scripts.length} executable script(s) (exposed as read-only absolute paths at runtime):`,
            )}
          </Text>
          <Each of={sk().scripts} key={(s) => s.relative_path}>
            {(s) => (
              <View selectable>
                <Text style={{ ...muted(11), fontFamily: "Menlo" }}>
                  • {s().relative_path} → {s().absolute_path}
                </Text>
              </View>
            )}
          </Each>
        </View>
      </If>

      {/* Built-in Editor with 1-Click File Pills & Dirty State */}
      <View style={{ gap: 10, paddingTop: 16, borderTopWidth: 1, borderColor: t().line }}>
        <View style={{ ...row, justifyContent: "space-between", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          <View style={{ ...row, gap: 8, alignItems: "center" }}>
            <Text style={text(13, 550)}>{tr("技能内容", "Skill Content")}</Text>
            <If when={isDirty()}>
              <Text style={text(11, 520, t().warning)}>{tr("● 未保存修改", "● Unsaved changes")}</Text>
            </If>
          </View>
          <If when={textFiles().length > 1}>
            <View style={{ ...row, gap: 4, flexWrap: "wrap" }}>
              <Each of={textFiles()} key={(f) => f.relative_path}>
                {(f) => (
                  <ActionButton
                    variant={activeFile() === f().relative_path ? "secondary" : "ghost"}
                    size="xs"
                    testID={"skill-file-" + f().relative_path}
                    onPress={() => void loadBody(f().relative_path)}
                  >
                    {f().relative_path}
                  </ActionButton>
                )}
              </Each>
            </View>
          </If>
        </View>

        <Textarea
          testID="skill-editor-textarea"
          accessibilityLabel={tr("Skill 内容编辑器", "Skill Content Editor")}
          value={editorText()}
          autoCorrect={false}
          autoCapitalize="none"
          disabled={loading()}
          submitBehavior="newline"
          onChange={(e) => editorText.set(e.value)}
          size="sm"
          class="font-mono"
          style={{ height: 240 }}
        />

        <Each of={issues()} key={(i) => i.message}>
          {(iss) => (
            <Text style={text(11, 480, iss().severity === "error" ? t().danger : t().warning)}>
              • {iss().message}
            </Text>
          )}
        </Each>

        <View style={{ ...row, gap: 8, alignItems: "center" }}>
          <View style={{ flex: 1, minWidth: 0 }}>
            <Input
              size="md"
              cleanable={false}
              testID="skill-save-note"
              accessibilityLabel={tr("版本备注", "Revision Note")}
              value={editNote()}
              placeholder={tr("可选：填写本次修改说明", "Optional: describe this change")}
              onChange={(e) => editNote.set(e.value)}
            />
          </View>
          <If when={isDirty()}>
            <ActionButton
              variant="ghost"
              size="sm"
              testID="skill-revert-draft-btn"
              onPress={() => {
                editorText.set(loadedText());
                editNote.set("");
              }}
            >
              {tr("还原", "Revert")}
            </ActionButton>
          </If>
          <Quiet
            id="skill-save-btn"
            primary
            disabled={!isDirty() || saving() || loading()}
            label={tr("保存版本", "Save Revision")}
            action={() => void saveEditor()}
          />
        </View>
      </View>

      {/* Revision History & Rollback */}
      <View style={{ gap: 8, paddingTop: 16, borderTopWidth: 1, borderColor: t().line }}>
        <Text style={muted(12, 560)}>
          {tr(`修改历史 (${revisions().length})`, `Revision History (${revisions().length})`)}
        </Text>
        <View style={{ borderTopWidth: 1, borderColor: t().line }}>
          <Each of={revisions()} key={(r) => r.revision_id}>
            {(rev, idx) => (
              <View style={{ ...row, gap: 10, paddingVertical: 10, borderBottomWidth: 1, borderColor: t().line }}>
                <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                  <View style={{ ...row, gap: 7 }}>
                    <Text style={text(13, 520)}>{humanRevisionNote(rev().note)}</Text>
                    <If when={idx() === 0}>
                      <Text style={text(11, 520, t().primary)}>{tr("当前版本", "Current")}</Text>
                    </If>
                  </View>
                  <Text style={{ ...muted(11), fontFamily: "Menlo" }}>
                    {rev().content_hash.slice(0, 8)} · {formatTimeShort(rev().created_at)}
                  </Text>
                </View>
                <If when={idx() > 0}>
                  <ActionButton
                    variant="outline"
                    size="xs"
                    testID={"skill-rollback-" + rev().revision_id}
                    disabled={saving()}
                    onPress={() => void rollbackTo(rev().revision_id)}
                  >
                    {tr("恢复此版本", "Restore")}
                  </ActionButton>
                </If>
              </View>
            )}
          </Each>
        </View>
      </View>

      {/* Calm Footer Danger Row */}
      <View style={{ ...row, gap: 10, paddingTop: 16, borderTopWidth: 1, borderColor: t().line }}>
        <Quiet
          id="skill-delete-trigger"
          label={tr("卸载此 Skill…", "Uninstall Skill…")}
          action={() => {
            deleteWarnings.set([]);
            deleteDialogOpen.set(true);
          }}
        />
        <View style={{ flex: 1 }} />
        <Text style={muted(11)}>{tr("仅从 Legato 移除，不触碰原生目录", "Removed from Legato only")}</Text>
      </View>

      {/* Uninstall AlertDialog */}
      <AlertDialog
        open={deleteDialogOpen()}
        onOpenChange={(e) => { if (!e.open && e.reason !== "select") deleteDialogOpen.set(false); }}
      >
        <AlertDialogContent size="sm">
          <AlertDialogHeader>
            <AlertDialogTitle>{tr(`卸载 ${sk().name}`, `Uninstall ${sk().name}`)}</AlertDialogTitle>
            <AlertDialogDescription>
              {deleteWarnings().length > 0
                ? tr(
                    `以下工作流引用了该 Skill：${deleteWarnings().map((w) => w.workflow_name).join("、")}。确认后将从 Legato 能力库与历史记录中移除，不会改动原生文件。`,
                    `Referenced by workflows: ${deleteWarnings().map((w) => w.workflow_name).join(", ")}. Removes from Legato only; native files remain untouched.`,
                  )
                : tr(
                    "确认后将从 Legato 能力库和历史版本中移除此 Skill，绝不触碰原有执行者目录中的文件。",
                    "Removes this skill and its snapshots from Legato only; original native files remain completely untouched.",
                  )}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{tr("取消", "Cancel")}</AlertDialogCancel>
            <ActionButton
              variant="destructive"
              size="sm"
              testID="skill-confirm-delete-btn"
              loading={saving()}
              onPress={() => void tryDelete(deleteWarnings().length > 0)}
            >
              {deleteWarnings().length > 0
                ? tr("忽略提醒并卸载", "Force Uninstall")
                : tr("确认卸载", "Uninstall")}
            </ActionButton>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </View>
  );
}

// ---------------------------------------------------------------------------
// Main Unified Skills & MCP Capability Hub Panel
// ---------------------------------------------------------------------------

export function CapabilitiesPanel(p: Props) {
  const { c } = p;
  const activeTab = signal<ActiveTab>("skills");
  const view = signal<SubView>({ kind: "list" });
  const skills = signal<SkillView[]>([]);
  const servers = signal<McpServerView[]>([]);
  const strictHarnesses = signal<string[]>([]);
  const scan = signal<CapabilityScanResult | null>(null);
  const filterQuery = signal("");
  const showStrictControls = signal(false);
  const surfacePolicy = signal<McpSurfacePolicy | null>(null);
  const discoveryConfig = signal<McpDiscoveryConfig>();
  const discoveryBusy = signal(false);
  const discoveryError = signal("");
  const discoveryDisabled = () => discoveryBusy() || !discoveryConfig();
  const loading = signal(true);
  const notice = signal("");

  const currentWorkspaceRoot = () => c.cwd() || undefined;
  const currentWorkspaceId = () =>
    v2WorkspaceForPath(c.cwd())?.id ?? v2ActiveWorkspaceId() ?? undefined;
  const codeModeWorkspace = () => {
    const cwd = c.cwd();
    const ws = v2WorkspaceForPath(cwd);
    // The bridge falls back to another workspace for unregistered folders.
    const root = (path: string) => path.trim().replace(/\/+$/, "") || "/";
    return cwd && ws && root(cwd) !== root(ws.root_path) ? undefined : ws;
  };
  const globalCodeModeLabel = () => tr("全局允许 Code Mode", "Allow Code Mode globally");
  const workspaceCodeModeLabel = () => {
    const name = codeModeWorkspace()?.name;
    return name
      ? tr(`在「${name}」中启用 Code Mode`, `Enable Code Mode in ${name}`)
      : tr("在当前工作区启用 Code Mode", "Enable Code Mode in this workspace");
  };
  const workspaceCodeModeEnabled = () => {
    const id = codeModeWorkspace()?.id;
    return !!id && !!discoveryConfig()?.code_mode_workspace_ids?.includes(id);
  };

  const unimportedTotal = computed(() => {
    const s = scan();
    return s ? s.unimported_mcp_count + s.unimported_skill_count : 0;
  });
  const divergedTotal = computed(() => {
    const s = scan();
    return s ? s.diverged_mcp_count + s.diverged_skill_count : 0;
  });

  const visibleSkills = computed(() => {
    const q = filterQuery().trim().toLowerCase();
    if (!q) return skills();
    return skills().filter((s) =>
      `${s.name} ${s.slug} ${s.description}`.toLowerCase().includes(q),
    );
  });

  const visibleServers = computed(() => {
    const q = filterQuery().trim().toLowerCase();
    if (!q) return servers();
    return servers().filter((s) =>
      `${s.name} ${s.slug} ${s.command || ""} ${s.url || ""}`.toLowerCase().includes(q),
    );
  });

  async function reload(markBusy = true) {
    if (markBusy) loading.set(true);
    try {
      const wsRoot = currentWorkspaceRoot();
      const [skRes, mcpRes, scanRes, surfPol] = await Promise.all([
        v2SkillList({ workspace_root: wsRoot }),
        v2McpList({}),
        v2CapabilityScan({ workspace_root: wsRoot }),
        v2McpSurfacePolicyGet().catch(() => null),
        loadDiscoveryConfig(),
      ]);
      skills.set(skRes.skills);
      servers.set(mcpRes.servers);
      strictHarnesses.set(mcpRes.strict_harnesses);
      scan.set(scanRes);
      if (surfPol) surfacePolicy.set(surfPol);
    } catch (e) {
      notice.set((e as Error).message);
    } finally {
      loading.set(false);
    }
  }

  queueMicrotask(() => void reload(false));
  cleanup(
    onV2Push((kind) => {
      if (kind === "structural") {
        void reload(false);
      }
    }),
  );

  async function toggleMcpEnabled(srv: McpServerView, on: boolean) {
    try {
      await v2McpSetScope({
        server_id: srv.id,
        scope: srv.scope,
        workspace_ids: srv.workspace_ids,
        enabled: on,
      });
      await reload(false);
    } catch (e) {
      notice.set((e as Error).message);
    }
  }

  async function toggleSkillEnabled(sk: SkillView, on: boolean) {
    try {
      await v2SkillSetScope({
        skill_id: sk.id,
        scope: sk.scope,
        workspace_ids: sk.workspace_ids,
        enabled: on,
      });
      await reload(false);
    } catch (e) {
      notice.set((e as Error).message);
    }
  }

  // Each write replaces the entire config, including other workspaces’ opt-ins.
  async function loadDiscoveryConfig() {
    if (discoveryBusy()) return;
    discoveryBusy.set(true);
    discoveryError.set("");
    try {
      discoveryConfig.set(await v2McpDiscoveryConfigGet());
    } catch {
      discoveryConfig.set(undefined);
      discoveryError.set(tr("未能读取 MCP 设置。", "Couldn’t load MCP settings."));
    } finally {
      discoveryBusy.set(false);
    }
  }

  async function updateDiscoveryConfig(patch: Partial<McpDiscoveryConfig>) {
    const config = discoveryConfig();
    if (!config || discoveryBusy()) return;
    discoveryBusy.set(true);
    discoveryError.set("");
    try {
      discoveryConfig.set(await v2McpDiscoveryConfigSet({ config: { ...config, ...patch } }));
    } catch {
      discoveryError.set(tr("未能保存 MCP 设置，请重试。", "Couldn’t save MCP settings. Try again."));
    } finally {
      discoveryBusy.set(false);
    }
  }

  function setWorkspaceCodeMode(checked: boolean) {
    const id = codeModeWorkspace()?.id;
    if (!id || checked === workspaceCodeModeEnabled()) return;
    const ids = discoveryConfig()?.code_mode_workspace_ids ?? [];
    void updateDiscoveryConfig({
      code_mode_workspace_ids: checked ? [...ids, id] : ids.filter((other) => other !== id),
    });
  }

  async function updateSurfacePolicy(patch: Partial<McpSurfacePolicy>) {
    const cur = surfacePolicy() ?? {
      desktop_ui_allow_destructive: true,
      agent_mcp_allow_destructive: false,
      cron_allow_write: false,
      cron_allow_destructive: false,
    };
    const next: McpSurfacePolicy = { ...cur, ...patch };
    try {
      const saved = await v2McpSurfacePolicySet({ policy: next });
      surfacePolicy.set(saved);
      notice.set(tr("已更新 MCP 执行面安全边界", "Updated MCP action surface policy"));
    } catch (e) {
      notice.set((e as Error).message);
    }
  }

  async function toggleStrictHarness(harnessId: string, strict: boolean) {
    try {
      const res = await v2McpSetStrictMode({ harness_id: harnessId, strict });
      strictHarnesses.set(res.strict_harnesses);
      notice.set(
        strict
          ? tr(`已为 ${harnessTitle(harnessId)} 开启原生隔离（仅用 Legato 能力集）`, `Native isolation enabled for ${harnessTitle(harnessId)}`)
          : tr(`已为 ${harnessTitle(harnessId)} 恢复默认叠加去重`, `Overlay + dedup restored for ${harnessTitle(harnessId)}`),
      );
    } catch (e) {
      notice.set((e as Error).message);
    }
  }

  const activeMcpDetail = computed(() => {
    const v = view();
    if (v.kind !== "mcp-detail") return null;
    return servers().find((s) => s.id === v.serverId) ?? null;
  });

  const activeSkillDetail = computed(() => {
    const v = view();
    if (v.kind !== "skill-detail") return null;
    return skills().find((s) => s.id === v.skillId) ?? null;
  });

  return (
    <View testID="capabilities-panel">
      <If when={view().kind === "scan" && scan()}>
        <CapabilityImportView
          scan={scan()!}
          workspaceId={currentWorkspaceId()}
          onBack={() => view.set({ kind: "list" })}
          onImported={(msg) => {
            view.set({ kind: "list" });
            notice.set(msg);
            void reload(false);
          }}
        />
      </If>

      <If when={view().kind === "mcp-install"}>
        <McpInstallView
          initialMode={view().kind === "mcp-install" ? (view() as Extract<SubView, { kind: "mcp-install" }>).initialMode : "json"}
          editServer={view().kind === "mcp-install" ? (view() as Extract<SubView, { kind: "mcp-install" }>).editServer : undefined}
          workspaceId={currentWorkspaceId()}
          onBack={() => view.set({ kind: "list" })}
          onSaved={(msg) => {
            activeTab.set("mcp");
            view.set({ kind: "list" });
            notice.set(msg);
            void reload(false);
          }}
        />
      </If>

      <If when={activeMcpDetail()}>
        {(srv) => (
          <McpDetailView
            server={srv()}
            workspaceId={currentWorkspaceId()}
            onBack={() => view.set({ kind: "list" })}
            onEdit={(target) => view.set({ kind: "mcp-install", initialMode: "form", editServer: target })}
            onChanged={(msg) => {
              if (msg) notice.set(msg);
              void reload(false);
            }}
            onDeleted={(msg) => {
              view.set({ kind: "list" });
              notice.set(msg);
              void reload(false);
            }}
          />
        )}
      </If>

      <If when={view().kind === "skill-install"}>
        <SkillInstallView
          workspaceId={currentWorkspaceId()}
          onBack={() => view.set({ kind: "list" })}
          onInstalled={(msg) => {
            activeTab.set("skills");
            view.set({ kind: "list" });
            notice.set(msg);
            void reload(false);
          }}
        />
      </If>

      <If when={activeSkillDetail()}>
        {(sk) => (
          <SkillDetailView
            skill={sk()}
            workspaceId={currentWorkspaceId()}
            onBack={() => view.set({ kind: "list" })}
            onChanged={(msg) => {
              if (msg) notice.set(msg);
              void reload(false);
            }}
            onDeleted={(msg) => {
              view.set({ kind: "list" });
              notice.set(msg);
              void reload(false);
            }}
          />
        )}
      </If>

      <If when={view().kind === "list"}>
        <View style={{ gap: 22 }}>
          {/* Clean Golden Gate Page Header matching ProvidersPanel */}
          <View style={{ gap: 6 }}>
            <View style={{ ...row, gap: 8 }}>
              <View style={{ flex: 1, minWidth: 140 }}>
                <PageHeading title={tr("Skills 与 MCP", "Skills & MCP")} />
              </View>
              <IconButton
                id="capabilities-refresh"
                icon="rotate_ccw"
                size={15}
                label={tr("重新扫描与刷新", "Refresh & Rescan")}
                action={() => void reload(true)}
              />
              <Quiet
                id="capabilities-add-btn"
                primary
                icon="plus"
                label={
                  activeTab() === "skills"
                    ? tr("安装 Skill", "Install Skill")
                    : tr("添加 MCP", "Add MCP")
                }
                action={() => view.set({ kind: activeTab() === "skills" ? "skill-install" : "mcp-install" })}
              />
            </View>
            <Text style={muted(12)}>
              {tr(
                "统一管理并在运行时分发给全部执行者（跨订阅接力自动随行）；默认叠加去重，绝不改动本机全局配置。",
                "Centrally managed and dispatched per run across all agents (carried through failover); overlay + dedup with zero global config mutation.",
              )}
            </Text>
          </View>

          {/* Restrained Native Detection Strip */}
          <If when={unimportedTotal() > 0 || divergedTotal() > 0}>
            <ActionButton
              variant="ghost"
              size="sm"
              testID="capabilities-open-import-btn"
              accessibilityLabel={tr("查看并导入本机原生能力", "Review & Import Detected Native Capabilities")}
              onPress={() => view.set({ kind: "scan" })}
              style={[
                actionLayout.row,
                {
                  ...row,
                  gap: 12,
                  height: 54,
                  paddingHorizontal: 14,
                  borderRadius: radii.field,
                  borderWidth: 1,
                  borderColor: t().line,
                  backgroundColor: t().fill,
                },
              ]}
            >
              <View testID="capabilities-detected-banner" style={{ ...row, flex: 1, minWidth: 0, gap: 12, alignItems: "center" }}>
                <View style={{ ...center, width: 32, height: 32, borderRadius: radii.field, backgroundColor: t().primarySubtle, flexShrink: 0 }}>
                  <Icon name="layers" size={15} color={t().primary} />
                </View>
                <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                  <Text style={{ ...text(13, 560), fontVariant: ["tabular-nums"] }}>
                    {unimportedTotal() > 0
                      ? tr(
                          `发现 ${unimportedTotal()} 项本机已有能力可导入`,
                          `Found ${unimportedTotal()} local capability item(s) to import`,
                        )
                      : tr(
                          `${divergedTotal()} 项能力与本机原生配置存在差异`,
                          `${divergedTotal()} item(s) diverged from native config`,
                        )}
                  </Text>
                  <Text style={{ ...muted(11.5), fontVariant: ["tabular-nums"] }}>
                    {tr(
                      `${scan()?.unimported_skill_count ?? 0} 个 Skill · ${scan()?.unimported_mcp_count ?? 0} 个 MCP${divergedTotal() > 0 ? ` · ${divergedTotal()} 项有差异` : ""} · 只读复制纳管`,
                      `${scan()?.unimported_skill_count ?? 0} Skill(s) · ${scan()?.unimported_mcp_count ?? 0} MCP(s)${divergedTotal() > 0 ? ` · ${divergedTotal()} diverged` : ""} · Read-only copy`,
                    )}
                  </Text>
                </View>
                <Text style={text(12, 540, t().primary)}>{tr("查看并导入", "Review")}</Text>
                <Icon name="chevron_right" size={13} color={t().primary} />
              </View>
            </ActionButton>
          </If>

          <If when={notice()}>
            <View style={{ ...row, justifyContent: "space-between", gap: 8, marginTop: -10 }}>
              <Text style={text(12, 480, t().primary)}>{notice()}</Text>
              <ActionButton variant="ghost" size="xs" onPress={() => notice.set("")}>
                {tr("关闭", "Dismiss")}
              </ActionButton>
            </View>
          </If>

          {/* Unified Skills / MCP Tabs + Sleek Inline Search */}
          <Tabs
            value={activeTab()}
            onChange={(e) => {
              activeTab.set(e.value as ActiveTab);
              filterQuery.set("");
            }}
          >
            <View style={{ ...row, justifyContent: "space-between", alignItems: "center", gap: 12 }}>
              <TabsList variant="line" size="sm" accessibilityLabel={tr("能力类型", "Capability Type")}>
                <TabsTrigger value="skills" testID="cap-tab-skills">
                  {`Skills (${skills().length})`}
                </TabsTrigger>
                <TabsTrigger value="mcp" testID="cap-tab-mcp">
                  {tr(`MCP 服务 (${servers().length})`, `MCP Servers (${servers().length})`)}
                </TabsTrigger>
              </TabsList>

              <If when={(activeTab() === "skills" ? skills().length : servers().length) >= 4}>
                <View style={{ width: 196 }}>
                  <Input
                    size="sm"
                    cleanable={false}
                    testID="capabilities-search-input"
                    accessibilityLabel={tr("搜索能力", "Filter capabilities")}
                    value={filterQuery()}
                    placeholder={tr("搜索…", "Filter…")}
                    autoCorrect={false}
                    onChange={(e) => filterQuery.set(e.value)}
                  />
                </View>
              </If>
            </View>

            {/* Skills List */}
            <TabsContent value="skills">
              <View style={{ paddingTop: 12 }}>
                <If
                  when={skills().length > 0}
                  else={
                    <View style={{ gap: 10, padding: 20, borderRadius: radii.sheet, borderWidth: 1, borderColor: t().line, backgroundColor: t().raised }}>
                      <Text style={text(14, 560)}>
                        {loading()
                          ? tr("正在加载 Skill 能力库…", "Loading Skills…")
                          : tr("尚未纳管任何 Skill", "No Skills Managed Yet")}
                      </Text>
                      <Text style={{ ...muted(12.5), lineHeight: 19 }}>
                        {tr(
                          "在对话中输入 $技能名 即可按需调用。你可以新建、从 Git / Zip / 本地目录安装，或直接从本机已有工具复制导入。",
                          "Invoke any Skill in chat with $skill-name. Create new, install from Git / Zip / folder, or copy from your local agents.",
                        )}
                      </Text>
                      <View style={{ ...row, gap: 8, paddingTop: 4 }}>
                        <ActionButton
                          variant="outline"
                          size="sm"
                          testID="skills-empty-install-btn"
                          onPress={() => view.set({ kind: "skill-install" })}
                        >
                          {tr("新建或安装 Skill", "Create or Install Skill")}
                        </ActionButton>
                        <If when={(scan()?.unimported_skill_count ?? 0) > 0}>
                          <ActionButton
                            variant="secondary"
                            size="sm"
                            onPress={() => view.set({ kind: "scan" })}
                          >
                            {tr(`从本机导入 (${scan()!.unimported_skill_count})`, `Import Local (${scan()!.unimported_skill_count})`)}
                          </ActionButton>
                        </If>
                      </View>
                    </View>
                  }
                >
                  <View style={{ borderTopWidth: 1, borderColor: t().line }}>
                    <Each of={visibleSkills()} key={(s) => s.id}>
                      {(sk) => (
                        <View
                          testID={"skill-row-" + sk().slug}
                          style={{
                            ...row,
                            gap: 12,
                            height: 60,
                            borderBottomWidth: 1,
                            borderColor: t().line,
                          }}
                        >
                          <ActionButton
                            variant="ghost"
                            size="sm"
                            testID={"skill-open-" + sk().slug}
                            accessibilityLabel={sk().name}
                            onPress={() => view.set({ kind: "skill-detail", skillId: sk().id })}
                            style={[
                              actionLayout.row,
                              { ...row, flex: 1, minWidth: 0, height: 56, paddingHorizontal: 0, gap: 12 },
                            ]}
                          >
                            <CapabilityMark kind="skill" size={28} />
                            <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                              <View style={{ ...row, gap: 8 }}>
                                <Text style={{ ...text(14, 540), numberOfLines: 1 }}>{sk().name}</Text>
                                <Text style={{ ...muted(11), fontFamily: "Menlo" }}>${sk().slug}</Text>
                                <If when={sk().sync_state === "both_diverged"}>
                                  <Badge variant="destructive">{tr("有差异", "Diverged")}</Badge>
                                </If>
                              </View>
                              <Text style={{ ...muted(12), numberOfLines: 1 }}>
                                {sk().description}
                                {sk().scope === "workspace" ? tr(" · 当前工作区", " · Workspace") : ""}
                                {sk().scripts.length > 0 ? tr(` · 含 ${sk().scripts.length} 脚本`, ` · ${sk().scripts.length} script(s)`) : ""}
                              </Text>
                            </View>
                            <Icon name="chevron_right" size={13} />
                          </ActionButton>
                          <Switch
                            testID={"skill-toggle-" + sk().slug}
                            checked={sk().enabled}
                            accessibilityLabel={sk().name}
                            onChange={(e) => void toggleSkillEnabled(sk(), e.checked)}
                          />
                        </View>
                      )}
                    </Each>
                  </View>
                </If>
              </View>
            </TabsContent>

            {/* MCP Servers List */}
            <TabsContent value="mcp">
              <View style={{ paddingTop: 12 }}>
                <If
                  when={servers().length > 0}
                  else={
                    <View style={{ gap: 10, padding: 20, borderRadius: radii.sheet, borderWidth: 1, borderColor: t().line, backgroundColor: t().raised }}>
                      <Text style={text(14, 560)}>
                        {loading()
                          ? tr("正在加载 MCP 服务…", "Loading MCP Servers…")
                          : tr("尚未配置 MCP 服务", "No MCP Servers Configured")}
                      </Text>
                      <Text style={{ ...muted(12.5), lineHeight: 19 }}>
                        {tr(
                          "粘贴任意 README 中的 mcpServers JSON 即可接入，支持 stdio / Streamable HTTP / SSE 与应用内 OAuth，自动分发给全部 7 个执行者。",
                          "Paste any README mcpServers JSON (stdio / Streamable HTTP / SSE + in-app OAuth) to dispatch across all 7 agents.",
                        )}
                      </Text>
                      <View style={{ ...row, gap: 8, paddingTop: 4 }}>
                        <ActionButton
                          variant="outline"
                          size="sm"
                          testID="mcp-empty-add-btn"
                          onPress={() => view.set({ kind: "mcp-install", initialMode: "json" })}
                        >
                          {tr("粘贴 mcpServers JSON", "Paste mcpServers JSON")}
                        </ActionButton>
                        <ActionButton
                          variant="secondary"
                          size="sm"
                          onPress={() => view.set({ kind: "mcp-install", initialMode: "form" })}
                        >
                          {tr("手动填写", "Manual Setup")}
                        </ActionButton>
                      </View>
                    </View>
                  }
                >
                  <View style={{ borderTopWidth: 1, borderColor: t().line }}>
                    <Each of={visibleServers()} key={(s) => s.id}>
                      {(srv) => (
                        <View
                          testID={"mcp-row-" + srv().slug}
                          style={{
                            ...row,
                            gap: 12,
                            height: 60,
                            borderBottomWidth: 1,
                            borderColor: t().line,
                          }}
                        >
                          <ActionButton
                            variant="ghost"
                            size="sm"
                            testID={"mcp-open-" + srv().slug}
                            accessibilityLabel={srv().name}
                            onPress={() => view.set({ kind: "mcp-detail", serverId: srv().id })}
                            style={[
                              actionLayout.row,
                              { ...row, flex: 1, minWidth: 0, height: 56, paddingHorizontal: 0, gap: 12 },
                            ]}
                          >
                            <CapabilityMark kind="mcp" transport={srv().transport} size={28} />
                            <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                              <View style={{ ...row, gap: 8 }}>
                                <Text style={{ ...text(14, 540), numberOfLines: 1 }}>{srv().name}</Text>
                                <Text style={muted(11)}>{transportLabel(srv().transport)}</Text>
                                <If when={srv().direct_mode}>
                                  <Text style={muted(11)}>· {tr("直连", "Direct")}</Text>
                                </If>
                              </View>
                              <Text style={{ ...muted(12), fontFamily: "Menlo", numberOfLines: 1 }}>
                                {srv().tools.length > 0
                                  ? tr(
                                      `${srv().tools.length} 个工具 · ${shortEndpoint(srv())}`,
                                      `${srv().tools.length} tools · ${shortEndpoint(srv())}`,
                                    )
                                  : shortEndpoint(srv())}
                                {srv().scope === "workspace" ? tr(" · 工作区", " · Workspace") : ""}
                              </Text>
                            </View>
                            <View style={{ ...row, gap: 6 }}>
                              <View
                                style={{
                                  width: 6,
                                  height: 6,
                                  borderRadius: radii.round,
                                  backgroundColor: srv().enabled ? healthDotColor(srv().health) : t().border,
                                }}
                              />
                              <Text
                                style={text(
                                  12,
                                  srv().health === "needs_confirmation" || srv().health === "error" ? 520 : 460,
                                  srv().health === "error"
                                    ? t().danger
                                    : srv().health === "needs_confirmation"
                                      ? t().warning
                                      : t().muted,
                                )}
                              >
                                {healthLabel(srv().health)}
                              </Text>
                            </View>
                            <Icon name="chevron_right" size={13} />
                          </ActionButton>
                          <Switch
                            testID={"mcp-toggle-" + srv().slug}
                            checked={srv().enabled}
                            accessibilityLabel={srv().name}
                            onChange={(e) => void toggleMcpEnabled(srv(), e.checked)}
                          />
                        </View>
                      )}
                    </Each>
                  </View>
                </If>
              </View>
            </TabsContent>
          </Tabs>

          {/* Phase 3: MCP Progressive Tool Discovery */}
          <View
            testID="mcp-progressive-discovery-section"
            style={{ gap: 10, paddingTop: 14, borderTopWidth: 1, borderColor: t().line }}
          >
            <View style={{ gap: 2 }}>
              <Text style={text(13.5, 580)}>
                {tr("MCP 工具渐进发现（Progressive Discovery）", "MCP Progressive Tool Discovery")}
              </Text>
              <Text style={muted(12)}>
                {tr(
                  "渐进模式按需连接服务。已固定和 @mcp 点名的工具可直接调用，其他工具通过 mcp_search_tools 查找、mcp_call_tool 调用。",
                  "Progressive mode connects on demand. Pinned tools and @mcp mentions stay available. Use mcp_search_tools and mcp_call_tool for other tools.",
                )}
              </Text>
            </View>
            <View style={{ ...row, gap: 12, alignItems: "flex-end" }}>
              <View style={{ flex: 1 }}>
                <Field>
                  <FieldLabel>
                    <Text>{tr("暴露策略", "Discovery Mode")}</Text>
                  </FieldLabel>
                  <Select
                    size="md"
                    style={{ width: "100%" }}
                    triggerTestID="mcp-discovery-mode-select"
                    accessibilityLabel={tr("暴露策略", "Discovery Mode")}
                    disabled={discoveryDisabled()}
                    value={discoveryConfig()?.mode ?? "auto"}
                    items={[
                      { value: "auto", title: tr("自动阈值（推荐）", "Auto Threshold (Recommended)") },
                      { value: "progressive", title: tr("始终渐进发现", "Always Progressive") },
                      { value: "eager", title: tr("始终全量暴露", "Always Expose All Tools") },
                    ]}
                    onChange={(e) => {
                      if (e.value) {
                        void updateDiscoveryConfig({ mode: e.value as McpToolDiscoveryMode });
                      }
                    }}
                  />
                </Field>
              </View>
              <If when={discoveryConfig()?.mode === "auto"}>
                <View style={{ width: 170 }}>
                  <Field>
                    <FieldLabel>
                      <Text>{tr("自动切换阈值", "Auto Threshold")}</Text>
                    </FieldLabel>
                    <Select
                      size="md"
                      style={{ width: "100%" }}
                      triggerTestID="mcp-discovery-threshold-select"
                      accessibilityLabel={tr("自动切换阈值", "Auto Threshold")}
                      disabled={discoveryDisabled()}
                      value={String(discoveryConfig()?.progressive_threshold)}
                      items={[
                        { value: "10", title: tr("超过 10 个工具", "> 10 tools") },
                        { value: "20", title: tr("超过 20 个工具", "> 20 tools") },
                        { value: "40", title: tr("超过 40 个工具", "> 40 tools") },
                        { value: "60", title: tr("超过 60 个工具", "> 60 tools") },
                      ]}
                      onChange={(e) => {
                        if (e.value) {
                          void updateDiscoveryConfig({ progressive_threshold: Number(e.value) });
                        }
                      }}
                    />
                  </Field>
                </View>
              </If>
            </View>
            <Field orientation="horizontal" disabled={discoveryDisabled()}>
              <FieldContent>
                <FieldLabel><Text>{globalCodeModeLabel()}</Text></FieldLabel>
                <FieldDescription><Text>{tr(
                  "允许智能体在沙盒脚本中组合调用 MCP 工具。每次调用仍须遵守审批规则。",
                  "Agents can combine MCP tools in sandboxed scripts. Approval rules still apply to each call.",
                )}</Text></FieldDescription>
              </FieldContent>
              <Switch
                testID="mcp-code-mode-global"
                accessibilityLabel={globalCodeModeLabel()}
                checked={discoveryConfig()?.code_mode_enabled ?? false}
                onChange={({ checked }) => void updateDiscoveryConfig({ code_mode_enabled: checked })}
              />
            </Field>
            <Field orientation="horizontal" disabled={discoveryDisabled() || !codeModeWorkspace()?.id}>
              <FieldContent>
                <FieldLabel><Text>{workspaceCodeModeLabel()}</Text></FieldLabel>
                <FieldDescription><Text>{!codeModeWorkspace()?.id
                  ? tr("请先选择工作区。", "Select a workspace first.")
                  : tr(
                    "全局和工作区开关都打开后，才能使用 mcp_execute。",
                    "Both switches must be on to use mcp_execute in this workspace.",
                  )}</Text></FieldDescription>
              </FieldContent>
              <Switch
                testID="mcp-code-mode-workspace"
                accessibilityLabel={workspaceCodeModeLabel()}
                checked={workspaceCodeModeEnabled()}
                onChange={({ checked }) => setWorkspaceCodeMode(checked)}
              />
            </Field>
            <If when={discoveryError()}>
              <View style={{ ...row, gap: 8 }}>
                <Text role="alert" style={{ ...text(12, 500, t().warning), flex: 1 }}>{discoveryError()}</Text>
                <ActionButton variant="ghost" size="sm" testID="mcp-discovery-reload" onPress={() => void loadDiscoveryConfig()}>
                  {tr("重新读取", "Reload")}
                </ActionButton>
              </View>
            </If>
          </View>

          {/* Wave 3: Action Surface Security Boundaries (Desktop / Agent MCP / Cron) */}
          <If when={surfacePolicy()}>
            {(pol) => (
              <View
                testID="mcp-surface-policy-section"
                style={{ gap: 8, paddingTop: 14, borderTopWidth: 1, borderColor: t().line }}
              >
                <View style={{ gap: 2 }}>
                  <Text style={text(13.5, 580)}>
                    {tr("执行面安全边界（Action Surface Policy）", "Action Surface Policy")}
                  </Text>
                  <Text style={muted(12)}>
                    {tr(
                      "默认情况下，Agent 使用高危工具需要审批，定时任务禁止使用高危工具。",
                      "By default, agents need approval to use destructive tools. Scheduled runs cannot use them.",
                    )}
                  </Text>
                </View>
                <View style={{ borderTopWidth: 1, borderColor: t().line }}>
                  <View style={{ ...row, gap: 12, paddingVertical: 10, borderBottomWidth: 1, borderColor: t().line, alignItems: "center" }}>
                    <View style={{ flex: 1, gap: 2 }}>
                      <Text style={text(13, 520)}>{tr("Agent MCP 允许高危工具", "Agent MCP · Allow Destructive Tools")}</Text>
                      <Text style={muted(11.5)}>
                        {tr("关闭时，Agent 经 MCP 触发高危操作必须进入收件箱审批", "When off, destructive MCP calls from agents require Inbox approval")}
                      </Text>
                    </View>
                    <Switch
                      testID="surface-agent-destructive"
                      checked={pol().agent_mcp_allow_destructive}
                      accessibilityLabel={tr("Agent MCP 允许高危工具", "Agent MCP allow destructive")}
                      onChange={(e) => void updateSurfacePolicy({ agent_mcp_allow_destructive: e.checked })}
                    />
                  </View>
                  <View style={{ ...row, gap: 12, paddingVertical: 10, borderBottomWidth: 1, borderColor: t().line, alignItems: "center" }}>
                    <View style={{ flex: 1, gap: 2 }}>
                      <Text style={text(13, 520)}>{tr("定时任务（Cron）允许写入类工具", "Cron · Allow Write Tools")}</Text>
                      <Text style={muted(11.5)}>
                        {tr("无人值守定时巡检默认仅限只读工具，开启后允许写入", "Unattended scheduled runs default to read-only unless enabled")}
                      </Text>
                    </View>
                    <Switch
                      testID="surface-cron-write"
                      checked={pol().cron_allow_write}
                      accessibilityLabel={tr("Cron 允许写入工具", "Cron allow write")}
                      onChange={(e) => void updateSurfacePolicy({ cron_allow_write: e.checked })}
                    />
                  </View>
                  <View style={{ ...row, gap: 12, paddingVertical: 10, borderBottomWidth: 1, borderColor: t().line, alignItems: "center" }}>
                    <View style={{ flex: 1, gap: 2 }}>
                      <Text style={text(13, 520)}>{tr("定时任务（Cron）允许高危工具", "Cron · Allow Destructive Tools")}</Text>
                      <Text style={muted(11.5)}>
                        {tr("强烈建议保持关闭，防止夜间无人值守任务产生不可逆破坏", "Keep off to prevent unattended irreversible actions")}
                      </Text>
                    </View>
                    <Switch
                      testID="surface-cron-destructive"
                      checked={pol().cron_allow_destructive}
                      accessibilityLabel={tr("Cron 允许高危工具", "Cron allow destructive")}
                      onChange={(e) => void updateSurfacePolicy({ cron_allow_destructive: e.checked })}
                    />
                  </View>
                </View>
              </View>
            )}
          </If>

          {/* Per-Harness Native Config Isolation (Advanced Disclosure) */}
          <View style={{ gap: 8, paddingTop: 14, borderTopWidth: 1, borderColor: t().line }}>
            <ActionButton
              variant="ghost"
              size="xs"
              testID="capabilities-strict-toggle"
              onPress={() => showStrictControls.set(!showStrictControls())}
              style={[actionLayout.row, { ...row, gap: 6, alignSelf: "flex-start" }]}
            >
              <Icon name={showStrictControls() ? "chevron_down" : "chevron_right"} size={12} />
              <Text style={muted(12, 520)}>
                {tr(
                  `各执行者原生配置隔离（已开启 ${strictHarnesses().length}/7）`,
                  `Per-Agent Native Isolation (${strictHarnesses().length}/7 isolated)`,
                )}
              </Text>
            </ActionButton>
            <If when={showStrictControls()}>
              <View style={{ gap: 4 }}>
                <Text style={{ ...muted(12), marginBottom: 6 }}>
                  {tr(
                    "默认叠加各执行者本机原有配置并自动去重；开启隔离后，该执行者运行时仅使用 Legato 能力库。",
                    "Overlays native agent configs with deduplication by default. Enable isolation to use only Legato's capability hub.",
                  )}
                </Text>
                <View style={{ borderTopWidth: 1, borderColor: t().line }}>
                  <Each of={HARNESS_ORDER} key={(h) => h.id}>
                    {(h) => {
                      const on = () => strictHarnesses().includes(h().id);
                      return (
                        <View style={{ ...row, gap: 12, height: 48, borderBottomWidth: 1, borderColor: t().line }}>
                          <AgentMark id={h().uiId} size={20} />
                          <Text style={{ ...text(13, 520), flex: 1 }}>{h().label}</Text>
                          <Text style={muted(12)}>
                            {on() ? tr("仅用 Legato", "Legato Only") : tr("叠加原生", "Overlay Native")}
                          </Text>
                          <Switch
                            testID={"strict-mode-" + h().id}
                            checked={on()}
                            accessibilityLabel={tr(`${h().label} 原生隔离`, `${h().label} Native Isolation`)}
                            onChange={(e) => void toggleStrictHarness(h().id, e.checked)}
                          />
                        </View>
                      );
                    }}
                  </Each>
                </View>
              </View>
            </If>
          </View>
        </View>
      </If>
    </View>
  );
}
