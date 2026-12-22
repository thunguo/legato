import {
  Button as ActionButton,
  Checkbox,
  Field,
  FieldLabel,
  Input,
  Select,
  Switch,
  Tabs,
  TabsList,
  TabsTrigger,
  Textarea,
} from "nsh-longbridge";
import { View, Text, Scroll, signal, computed, effect, cleanup } from "nsh";
import { actionLayout, radii } from "./design";
import { QuietButton as Link } from "./formControls";
import { Quiet } from "./agentChecks";
import { DecisionPanel } from "./mission";
import { MetricPill, PageHeading, TokenBudgetBar, WhisperTip, reveal } from "./surfaces";
import { Budget } from "./budget";
import { Settings } from "./settings";
import { ReviewSettings } from "./review";
import { ProjectRules } from "./dispatch";
import { ThreadLedgerSummary } from "./threadLedger";
import { MemoryKindDot, MemorySuggestionBar } from "./memoryCapture";
import { type Client, type Scope, nameOf, folderName } from "./client";
import { tr } from "./i18n/index.ts";
import { Icon, IconButton, Button, motion, muted, text, row, theme as t } from "./common";
import type {
  ClaudeNativeMemoryMode,
  MemoryAutoSettings,
  MemoryImportCandidate,
  MemoryItem,
  MemoryKind,
  MemoryPreviewInjectionResult,
  MemoryStorage,
} from "./generated/protocol.ts";
import {
  onV2Push,
  v2ActiveWorkspaceId,
  v2CachedMemoryItems,
  v2CachedWorkspaces,
  v2MemoryDelete,
  v2MemoryExportToCli,
  v2MemoryImportApply,
  v2MemoryImportScan,
  v2MemoryList,
  v2MemoryPreviewInjection,
  v2MemoryRunDreaming,
  v2MemorySettingsGet,
  v2MemorySettingsSet,
  v2MemoryUndo,
  v2MemoryUpsert,
  v2ThreadUuidForSession,
  v2WorkspaceForPath,
} from "./v2Bridge";

type Props = { c: Client };
type MemorySubView =
  | { kind: "list" }
  | { kind: "editor"; item: MemoryItem | null; defaultKind?: MemoryKind }
  | { kind: "import" }
  | { kind: "export" };

const STALE_DAYS_MS = 30 * 24 * 60 * 60 * 1000;

const roles: Record<string, string> = {
  user: "用户",
  guidance: "运行中补充",
  assistant: "回复",
  tool: "工具",
  answer: "回答",
  question: "问题",
  excerpt: "早期摘录",
  workflow: "工作流",
  progress: "进度",
};

const size = (n: number) => (n < 1024 ? n + " B" : (n / 1024).toFixed(1) + " KiB");

function formatRelativeTime(ts?: number | null): string {
  if (!ts) return tr("尚未使用", "Not used yet");
  const diffMs = Math.max(0, Date.now() - ts);
  const mins = Math.floor(diffMs / 60_000);
  if (mins < 2) return tr("刚刚用过", "Used just now");
  if (mins < 60) return tr(`${mins} 分钟前用过`, `Used ${mins}m ago`);
  const hours = Math.floor(mins / 60);
  if (hours < 24) return tr(`${hours} 小时前用过`, `Used ${hours}h ago`);
  const days = Math.floor(hours / 24);
  if (days === 1) return tr("昨天用过", "Used yesterday");
  return tr(`${days} 天前用过`, `Used ${days}d ago`);
}

function sourceCaption(item: MemoryItem): string {
  const s = item.source;
  if (s.kind === "imported") {
    const base = s.path.split("/").pop() || s.path;
    return tr(`来自 ${base}`, `From ${base}`);
  }
  if (s.kind === "agent_suggested") {
    return tr(`${nameOf(s.agent_id)} 提议`, `Suggested by ${nameOf(s.agent_id)}`);
  }
  if (s.kind === "correction") {
    return tr("来自对话纠正", "From correction");
  }
  if (s.kind === "auto_extracted") {
    return tr("后台自动提炼", "Auto-extracted");
  }
  return "";
}

function CopyText(p: { body: string; small?: boolean; lines?: number }) {
  return (
    <View selectable>
      <Text
        style={{
          ...text(p.small ? 12 : 14, 400, p.small ? t().muted : t().copy),
          lineHeight: p.small ? 18 : 22,
          numberOfLines: p.lines,
        }}
      >
        {p.body}
      </Text>
    </View>
  );
}

function Section(p: { label: string }) {
  return <Text style={{ ...muted(12, 550), marginTop: 10, marginBottom: 3 }}>{p.label}</Text>;
}

/**
 * Dedicated Golden Gate SubView for creating or editing a Rule / Memory item.
 * Matches Providers & Skills/MCP editor ergonomics: clean `< 规则与记忆` breadcrumb,
 * zero nested card boxes, flush `size="md"` controls, and calm footer actions.
 */
function MemoryDetailView(p: {
  initial: MemoryItem | null;
  defaultScope: Scope;
  defaultKind?: MemoryKind;
  defaultWorkspaceId: string | null;
  workspaces: { id: string; name: string; root_path: string }[];
  onSaved: (item: MemoryItem) => void;
  onUndone: (item: MemoryItem) => void;
  onDeleted: (item: MemoryItem) => void;
  onBack: () => void;
}) {
  const appear = reveal(135, 3);
  const content = signal(p.initial?.content_md ?? "");
  const scope = signal<Scope>(p.initial?.scope ?? p.defaultScope);
  const workspaceId = signal<string>(
    p.initial?.workspace_id ?? p.defaultWorkspaceId ?? p.workspaces[0]?.id ?? "",
  );
  const kind = signal<MemoryKind>(p.initial?.kind ?? p.defaultKind ?? "rule");
  const storage = signal<MemoryStorage>(p.initial?.storage ?? "local");
  const saving = signal(false);
  const errMsg = signal("");

  const activeWs = computed(() => p.workspaces.find((w) => w.id === workspaceId()));

  const scopeOptions = computed(() => [
    { value: "personal", title: tr("个人（所有工作区生效）", "Personal (all workspaces)") },
    ...p.workspaces.map((w) => ({
      value: "ws:" + w.id,
      title: tr(`工作区：${w.name}`, `Workspace: ${w.name}`),
    })),
  ]);

  const scopeSelectValue = computed(() =>
    scope() === "personal" ? "personal" : workspaceId() ? "ws:" + workspaceId() : "personal",
  );

  const kindOptions = computed(() => [
    { value: "rule", title: tr("规则 · 每轮始终生效", "Rule · Always applied") },
    { value: "memory", title: tr("记忆 · 按任务相关度想起", "Memory · Recalled on demand") },
  ]);

  const storageOptions = computed(() => [
    { value: "local", title: tr("仅自己（本机 ~/.legato-v2）", "Only me (local)") },
    {
      value: "shared_agents_md",
      title: tr("团队共享（同步到仓库 AGENTS.md）", "Team shared (AGENTS.md)"),
    },
  ]);

  const subtitle = computed(() => {
    const init = p.initial;
    if (!init) {
      return tr(
        "仅在执行者进程启动时按需注入，绝不改动任何 CLI 全局配置。",
        "Injected per run only — never modifies global CLI configs.",
      );
    }
    const parts: string[] = [];
    if (init.state === "suggested") {
      parts.push(tr("待确认提议 · 保存后立即生效", "Pending review · saving activates this item"));
    } else if (init.use_count > 0) {
      parts.push(tr(`已生效 · 用过 ${init.use_count} 次`, `Active · used ${init.use_count} times`));
    } else {
      parts.push(tr("已生效 · 尚未使用", "Active · not used yet"));
    }
    if (init.last_used_at) parts.push(formatRelativeTime(init.last_used_at));
    const src = sourceCaption(init);
    if (src) parts.push(src);
    return parts.join(" · ");
  });

  async function save(overrideStorage?: MemoryStorage) {
    const trimmed = content().trim();
    if (!trimmed || saving()) return;
    const effScope = scope();
    const effWs =
      effScope === "workspace" ? workspaceId() || p.workspaces[0]?.id || undefined : undefined;
    const effKind = kind();
    const effStorage: MemoryStorage =
      effScope === "workspace" && effKind === "rule" ? (overrideStorage ?? storage()) : "local";

    saving.set(true);
    errMsg.set("");
    try {
      const saved = await v2MemoryUpsert({
        id: p.initial?.id,
        scope: effScope,
        workspace_id: effWs,
        kind: effKind,
        storage: effStorage,
        content_md: trimmed,
      });
      p.onSaved(saved);
    } catch (e) {
      errMsg.set((e as Error).message || tr("保存失败", "Failed to save"));
    } finally {
      saving.set(false);
    }
  }

  async function revertPrevious() {
    if (!p.initial || saving()) return;
    saving.set(true);
    errMsg.set("");
    try {
      const res = await v2MemoryUndo(p.initial.id);
      p.onUndone(res.item);
    } catch (e) {
      errMsg.set((e as Error).message || tr("无法恢复上一版本", "Cannot revert"));
    } finally {
      saving.set(false);
    }
  }

  async function removeItem() {
    if (!p.initial || saving()) return;
    saving.set(true);
    errMsg.set("");
    try {
      await v2MemoryDelete(p.initial.id);
      p.onDeleted(p.initial);
    } catch (e) {
      errMsg.set((e as Error).message || tr("删除失败", "Failed to delete"));
    } finally {
      saving.set(false);
    }
  }

  return (
    <View
      testID={p.initial ? "memory-edit-form-" + p.initial.id : "memory-create-form"}
      style={{ ...appear(), gap: 20 }}
    >
      <View style={{ ...row, alignItems: "center" }}>
        <Quiet
          id="memory-editor-back"
          icon="chevron_left"
          label={tr("规则与记忆", "Rules & Memory")}
          action={p.onBack}
        />
      </View>

      <PageHeading
        title={
          p.initial
            ? kind() === "rule"
              ? tr("编辑规则", "Edit Rule")
              : tr("编辑记忆", "Edit Memory")
            : tr("新建规则或记忆", "New Rule or Memory")
        }
        subtitle={subtitle()}
      />

      <View style={{ height: 1, backgroundColor: t().line }} />

      <View style={{ gap: 18 }}>
        <Field>
          <FieldLabel>
            <Text>{tr("内容", "Content")}</Text>
          </FieldLabel>
          <Textarea
            size="md"
            testID="memory-form-content"
            accessibilityLabel={tr("规则或记忆内容", "Rule or memory content")}
            autoCorrect={false}
            style={{ minHeight: 112 }}
            value={content()}
            placeholder={tr(
              "写下一条明确、可执行的规则或事实。例如：使用 pnpm，不要使用 npm；或：单测命令为 cargo test -p legato-daemon",
              "Write a clear, actionable rule or fact, e.g. Use pnpm instead of npm, or Run tests with cargo test -p legato-daemon",
            )}
            onChange={(e) => content.set(e.value)}
          />
        </Field>

        <View style={{ flexDirection: "row", gap: 14 }}>
          <Field style={{ flex: 1 }}>
            <FieldLabel>
              <Text>{tr("生效范围", "Scope")}</Text>
            </FieldLabel>
            <Select
              size="md"
              triggerTestID="memory-form-scope"
              style={{ width: "100%" }}
              value={scopeSelectValue()}
              items={scopeOptions()}
              onChange={(e) => {
                const v = String(e.value ?? "personal");
                if (v === "personal") {
                  scope.set("personal");
                } else if (v.startsWith("ws:")) {
                  scope.set("workspace");
                  workspaceId.set(v.slice(3));
                }
              }}
            />
          </Field>

          <Field style={{ flex: 1 }}>
            <FieldLabel>
              <Text>{tr("类型", "Kind")}</Text>
            </FieldLabel>
            <Select
              size="md"
              triggerTestID="memory-form-kind"
              style={{ width: "100%" }}
              value={kind()}
              items={kindOptions()}
              onChange={(e) => {
                const v = e.value;
                if (v === "rule" || v === "memory") kind.set(v);
              }}
            />
          </Field>
        </View>

        <If when={scope() === "workspace" && kind() === "rule"}>
          <Field>
            <FieldLabel>
              <Text>{tr("存储位置", "Storage")}</Text>
            </FieldLabel>
            <Select
              size="md"
              triggerTestID="memory-form-storage"
              style={{ width: "100%" }}
              value={storage()}
              items={storageOptions()}
              onChange={(e) => {
                const v = e.value;
                if (v === "local" || v === "shared_agents_md") storage.set(v);
              }}
            />
            <Text style={{ ...muted(12), lineHeight: 18, marginTop: 4 }}>
              {storage() === "shared_agents_md"
                ? tr(
                    `将仅更新 ${activeWs()?.root_path || "."}/AGENTS.md 内的 Legato 托管区块，区块外内容逐字节不变。`,
                    `Updates only the Legato managed block in ${activeWs()?.root_path || "."}/AGENTS.md; outside bytes stay verbatim.`,
                  )
                : tr(
                    "仅保存在本机 ~/.legato-v2，不进入代码仓库，也不会修改任何 CLI 全局配置。",
                    "Stored locally in ~/.legato-v2; never enters git or global CLI configs.",
                  )}
            </Text>
          </Field>
        </If>

        <If when={errMsg()}>
          <View
            style={{
              ...row,
              gap: 10,
              paddingHorizontal: 12,
              paddingVertical: 10,
              borderRadius: radii.field,
              borderWidth: 1,
              borderColor: t().warning + "55",
              backgroundColor: t().fill,
              alignItems: "center",
              flexWrap: "wrap",
            }}
          >
            <Icon name="circle_alert" size={14} color={t().warning} />
            <Text style={{ ...text(12.5, 480, t().warning), flex: 1 }}>{errMsg()}</Text>
            <If when={storage() === "shared_agents_md"}>
              <ActionButton
                variant="outline"
                size="xs"
                testID="memory-form-fallback-local"
                onPress={() => {
                  storage.set("local");
                  void save("local");
                }}
              >
                {tr("改存为仅自己", "Save locally instead")}
              </ActionButton>
            </If>
          </View>
        </If>
      </View>

      <View
        style={{
          ...row,
          gap: 8,
          alignItems: "center",
          paddingTop: 16,
          borderTopWidth: 1,
          borderColor: t().line,
        }}
      >
        <If when={p.initial && p.initial.rev > 1}>
          <Quiet
            id={"memory-revert-" + p.initial?.id}
            icon="rotate_ccw"
            disabled={saving()}
            label={tr("恢复上一版本", "Revert")}
            action={() => void revertPrevious()}
          />
        </If>
        <If when={p.initial}>
          <Quiet
            id={"memory-detail-delete-" + p.initial?.id}
            disabled={saving()}
            label={tr("删除", "Delete")}
            action={() => void removeItem()}
          />
        </If>
        <View style={{ flex: 1 }} />
        <Quiet
          id="memory-form-cancel"
          disabled={saving()}
          label={tr("取消", "Cancel")}
          action={p.onBack}
        />
        <Quiet
          id="memory-form-save"
          primary
          disabled={!content().trim() || saving()}
          label={
            saving()
              ? tr("保存中…", "Saving…")
              : p.initial?.state === "suggested"
                ? tr("采纳并保存", "Accept & Save")
                : tr("保存", "Save")
          }
          action={() => void save()}
        />
      </View>
    </View>
  );
}

/**
 * Calm Golden Gate flat hairline row.
 * Resting state: clean 6px dot/ring + content + quiet meta + subtle chevron (ZERO button noise).
 * Hover state: gentle background tint + smoothly revealed quick kind toggle & undoable delete icons.
 */
function MemoryRow(p: {
  item: MemoryItem;
  onOpen: () => void;
  onUpdated: () => void;
  onDeleted: (item: MemoryItem) => void;
}) {
  const hovered = signal(false);
  const busy = signal(false);

  const metaLine = computed(() => {
    const parts: string[] = [];
    if (p.item.scope === "workspace" && p.item.kind === "rule") {
      parts.push(
        p.item.storage === "shared_agents_md"
          ? tr("团队共享 · AGENTS.md", "Team shared · AGENTS.md")
          : tr("仅自己", "Only me"),
      );
    }
    const src = sourceCaption(p.item);
    if (src) parts.push(src);
    parts.push(formatRelativeTime(p.item.last_used_at));
    return parts.join(" · ");
  });

  async function toggleKind() {
    if (busy()) return;
    busy.set(true);
    try {
      const nextKind: MemoryKind = p.item.kind === "rule" ? "memory" : "rule";
      await v2MemoryUpsert({
        id: p.item.id,
        scope: p.item.scope,
        workspace_id: p.item.workspace_id ?? undefined,
        kind: nextKind,
        storage: nextKind === "rule" ? p.item.storage : "local",
        content_md: p.item.content_md,
      });
      p.onUpdated();
    } finally {
      busy.set(false);
    }
  }

  async function remove() {
    if (busy()) return;
    busy.set(true);
    try {
      await v2MemoryDelete(p.item.id);
      p.onDeleted(p.item);
    } finally {
      busy.set(false);
    }
  }

  return (
    <View
      testID={"memory-row-" + p.item.id}
      onMouseEnter={() => hovered.set(true)}
      onMouseLeave={() => hovered.set(false)}
      style={{
        ...row,
        gap: 10,
        minHeight: 56,
        paddingVertical: 10,
        paddingHorizontal: 6,
        borderBottomWidth: 1,
        borderColor: t().line,
        backgroundColor: hovered() ? t().faint : "transparent",
        ...motion(100, "backgroundColor"),
      }}
    >
      <ActionButton
        variant="ghost"
        size="sm"
        testID={"memory-open-" + p.item.id}
        accessibilityLabel={p.item.content_md}
        onPress={p.onOpen}
        style={[
          actionLayout.row,
          {
            ...row,
            flex: 1,
            minWidth: 0,
            height: "auto",
            paddingHorizontal: 0,
            paddingVertical: 0,
            gap: 12,
            alignItems: "flex-start",
          },
        ]}
      >
        <View style={{ paddingTop: 6 }}>
          <MemoryKindDot kind={p.item.kind} />
        </View>
        <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
          <View style={{ ...row, gap: 6, alignItems: "center", flexWrap: "wrap" }}>
            <Text
              style={{
                ...text(13.5, 480, t().ink),
                lineHeight: 20,
                numberOfLines: 2,
                flexShrink: 1,
              }}
            >
              {p.item.content_md}
            </Text>
            <If when={p.item.category === "orchestration_pref"}>
              <MetricPill label={tr("编排习惯", "Orchestration Habit")} tone="primary" />
            </If>
            <If when={p.item.freshness_state === "stale_suspect"}>
              <MetricPill label={tr("锚点变更", "Anchor Changed")} tone="warning" />
            </If>
          </View>
          <Text style={{ ...muted(11.5), numberOfLines: 1 }}>{metaLine()}</Text>
        </View>
      </ActionButton>

      <View
        style={{
          ...row,
          gap: 2,
          alignItems: "center",
          opacity: hovered() ? 1 : 0,
          pointerEvents: hovered() ? "auto" : "none",
          ...motion(110, "opacity"),
        }}
      >
        <WhisperTip
          compact
          title={
            p.item.kind === "rule"
              ? tr("转为记忆（按需想起）", "Convert to Memory")
              : tr("转为规则（始终生效）", "Convert to Rule")
          }
        >
          <IconButton
            id={"memory-toggle-kind-" + p.item.id}
            icon="rotate_ccw"
            size={12}
            label={p.item.kind === "rule" ? tr("转为记忆", "Make memory") : tr("转为规则", "Make rule")}
            action={() => void toggleKind()}
          />
        </WhisperTip>
        <WhisperTip compact title={tr("删除（可撤销）", "Delete (undoable)")}>
          <IconButton
            id={"memory-delete-" + p.item.id}
            icon="x"
            size={13}
            label={tr("删除", "Delete")}
            action={() => void remove()}
          />
        </WhisperTip>
      </View>

      <Icon name="chevron_right" size={13} color={hovered() ? t().ink : t().muted} />
    </View>
  );
}

/**
 * Dedicated Golden Gate SubView for first-run read-only rule import (§5.3).
 * Matches `CapabilityImportView` in Skills & MCP: no cramped inner scroll box,
 * full-row click to toggle checkbox, select-all toggle, and monochrome footer CTA.
 */
function MemoryImportView(p: {
  candidates: MemoryImportCandidate[];
  workspaceId: string | null;
  onImported: (count: number) => void;
  onBack: () => void;
}) {
  const appear = reveal(135, 3);
  const unimported = computed(() => p.candidates.filter((c) => !c.already_imported));
  const selectedIds = signal<string[]>(unimported().map((c) => c.id));
  const importing = signal(false);

  const isSelected = (id: string) => selectedIds().includes(id);
  const allSelected = computed(
    () => unimported().length > 0 && selectedIds().length === unimported().length,
  );

  function toggle(id: string) {
    selectedIds.update((list) =>
      list.includes(id) ? list.filter((x) => x !== id) : [...list, id],
    );
  }

  function toggleAll() {
    if (allSelected()) {
      selectedIds.set([]);
    } else {
      selectedIds.set(unimported().map((c) => c.id));
    }
  }

  async function applyImport() {
    if (importing()) return;
    const chosen = unimported().filter((c) => selectedIds().includes(c.id));
    if (!chosen.length) {
      p.onBack();
      return;
    }
    importing.set(true);
    try {
      const res = await v2MemoryImportApply({
        workspace_id: p.workspaceId ?? undefined,
        items: chosen.map((c) => ({
          scope: c.scope,
          workspace_id: c.scope === "workspace" ? p.workspaceId ?? undefined : undefined,
          kind: c.kind,
          storage: "local",
          content_md: c.content_md,
          source_path: c.source_path,
        })),
      });
      p.onImported(res.imported.length);
    } finally {
      importing.set(false);
    }
  }

  return (
    <View testID="memory-import-panel" style={{ ...appear(), gap: 20 }}>
      <View style={{ ...row, alignItems: "center" }}>
        <Quiet
          id="memory-import-back"
          icon="chevron_left"
          label={tr("规则与记忆", "Rules & Memory")}
          action={p.onBack}
        />
      </View>

      <View style={{ ...row, gap: 12, alignItems: "flex-start" }}>
        <View style={{ flex: 1, minWidth: 160 }}>
          <PageHeading
            title={tr("从已有规则文件导入", "Import from Existing Rule Files")}
            subtitle={tr(
              "仅只读解析仓库与本机规则文件并复制到 Legato 统一管理，绝不会修改任何原文件。",
              "Read-only copy into Legato. Original AGENTS.md, CLAUDE.md, and Cursor files are never modified.",
            )}
          />
        </View>
        <Quiet
          id="memory-import-confirm"
          primary
          disabled={!selectedIds().length || importing()}
          label={
            importing()
              ? tr("导入中…", "Importing…")
              : tr(`导入已选 (${selectedIds().length})`, `Import (${selectedIds().length})`)
          }
          action={() => void applyImport()}
        />
      </View>

      <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
        <Text style={muted(12, 520)}>
          {tr(
            `已勾选 ${selectedIds().length} / ${unimported().length} 条`,
            `Selected ${selectedIds().length} of ${unimported().length}`,
          )}
        </Text>
        <ActionButton variant="ghost" size="xs" testID="memory-import-toggle-all" onPress={toggleAll}>
          <Text style={text(12, 500, t().primary)}>
            {allSelected() ? tr("取消全选", "Deselect all") : tr("全选", "Select all")}
          </Text>
        </ActionButton>
      </View>

      <View style={{ borderTopWidth: 1, borderColor: t().line }}>
        <Each of={unimported()} key={(item) => item.id}>
          {(cand) => (
            <View
              testID={"import-cand-" + cand().id}
              style={{
                ...row,
                gap: 12,
                paddingVertical: 11,
                borderBottomWidth: 1,
                borderColor: t().line,
                alignItems: "flex-start",
              }}
            >
              <View style={{ paddingTop: 2 }}>
                <Checkbox
                  checked={isSelected(cand().id)}
                  onChange={() => toggle(cand().id)}
                />
              </View>
              <ActionButton
                variant="ghost"
                size="sm"
                onPress={() => toggle(cand().id)}
                style={[
                  actionLayout.row,
                  {
                    flex: 1,
                    minWidth: 0,
                    height: "auto",
                    paddingHorizontal: 0,
                    paddingVertical: 0,
                    justifyContent: "flex-start",
                  },
                ]}
              >
                <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
                  <Text style={{ ...text(13.5, 460, t().ink), lineHeight: 20 }}>
                    {cand().content_md}
                  </Text>
                  <Text style={muted(11.5)}>
                    {cand().source_label}
                    {" · "}
                    {cand().scope === "personal"
                      ? tr("导入为个人规则", "Import as Personal rule")
                      : tr("导入为工作区规则", "Import as Workspace rule")}
                  </Text>
                </View>
              </ActionButton>
            </View>
          )}
        </Each>
      </View>

      <View
        style={{
          ...row,
          gap: 8,
          justifyContent: "flex-end",
          alignItems: "center",
          paddingTop: 12,
        }}
      >
        <Quiet label={tr("取消", "Cancel")} action={p.onBack} />
        <Quiet
          primary
          disabled={!selectedIds().length || importing()}
          label={
            importing()
              ? tr("导入中…", "Importing…")
              : tr(`导入已选 (${selectedIds().length})`, `Import Selected (${selectedIds().length})`)
          }
          action={() => void applyImport()}
        />
      </View>
    </View>
  );
}

/**
 * Dedicated Golden Gate SubView for explicit manual CLI export with backup-first guarantee (D4).
 */
function MemoryCliExportView(p: {
  scope: Scope;
  workspaceName: string;
  workspaceId: string | null;
  activeCount: number;
  onBack: () => void;
}) {
  const appear = reveal(135, 3);
  const targetCli = signal("claude");
  const exporting = signal(false);
  const result = signal<{ target: string; backup: string | null; count: number } | null>(null);
  const errMsg = signal("");

  const cliOptions = [
    { value: "claude", title: "Claude Code (~/.claude/CLAUDE.md)" },
    { value: "codex", title: "Codex CLI (~/.codex/AGENTS.md)" },
    { value: "agy", title: "Antigravity (~/.gemini/GEMINI.md)" },
    { value: "kimi", title: "Kimi Code (~/.kimi/AGENTS.md)" },
    { value: "opencode", title: "OpenCode (~/.config/opencode/AGENTS.md)" },
    { value: "dsh", title: "DeepSeek CLI (~/.dsh/AGENTS.md)" },
    { value: "pi", title: "Pi (~/.pi/AGENTS.md)" },
  ];

  async function runExport() {
    if (exporting()) return;
    exporting.set(true);
    errMsg.set("");
    result.set(null);
    try {
      const res = await v2MemoryExportToCli({
        agent_id: targetCli(),
        scope: p.scope,
        workspace_id: p.scope === "workspace" ? p.workspaceId ?? undefined : undefined,
      });
      result.set({
        target: res.target_path,
        backup: res.backup_path ?? null,
        count: res.exported_count,
      });
    } catch (e) {
      errMsg.set((e as Error).message || tr("导出失败", "Export failed"));
    } finally {
      exporting.set(false);
    }
  }

  return (
    <View testID="memory-export-panel" style={{ ...appear(), gap: 20 }}>
      <View style={{ ...row, alignItems: "center" }}>
        <Quiet
          id="memory-export-back"
          icon="chevron_left"
          label={tr("规则与记忆", "Rules & Memory")}
          action={p.onBack}
        />
      </View>

      <PageHeading
        title={tr("手动导出到 CLI 全局配置", "Export to CLI Global Config")}
        subtitle={tr(
          "Legato 默认绝不触碰各 CLI 全局文件。仅在你手动确认导出时，才会先自动备份原文件，再写入独立托管区块。",
          "Legato never touches global CLI configs automatically. Manual export creates a byte-exact backup before writing its managed block.",
        )}
      />

      <View style={{ height: 1, backgroundColor: t().line }} />

      <View style={{ gap: 16 }}>
        <View
          style={{
            ...row,
            gap: 10,
            paddingVertical: 10,
            paddingHorizontal: 12,
            borderRadius: radii.field,
            borderWidth: 1,
            borderColor: t().line,
            backgroundColor: t().fill,
            alignItems: "center",
          }}
        >
          <Icon name="shield_check" size={15} color={t().primary} />
          <Text style={{ ...text(13, 480, t().ink), flex: 1 }}>
            {p.scope === "personal"
              ? tr(
                  `将导出「个人」范围内的 ${p.activeCount} 条生效规则与记忆`,
                  `Exporting ${p.activeCount} active Personal rule(s) & memory item(s)`,
                )
              : tr(
                  `将导出「工作区：${p.workspaceName}」范围内的 ${p.activeCount} 条生效规则与记忆`,
                  `Exporting ${p.activeCount} active item(s) from Workspace: ${p.workspaceName}`,
                )}
          </Text>
        </View>

        <Field>
          <FieldLabel>
            <Text>{tr("目标 CLI", "Target CLI")}</Text>
          </FieldLabel>
          <Select
            size="md"
            triggerTestID="memory-export-target"
            style={{ width: "100%" }}
            value={targetCli()}
            items={cliOptions}
            onChange={(e) => {
              if (typeof e.value === "string") targetCli.set(e.value);
            }}
          />
          <Text style={{ ...muted(12), lineHeight: 18, marginTop: 4 }}>
            {tr(
              "写入时仅更新 <!-- legato:rules:begin --> 托管区块，原文件中的其余内容逐字节保留。",
              "Only updates the <!-- legato:rules:begin --> managed block; all surrounding content remains byte-identical.",
            )}
          </Text>
        </Field>

        <If when={result()}>
          {(r) => (
            <View
              testID="memory-export-result"
              style={{
                gap: 4,
                paddingHorizontal: 12,
                paddingVertical: 10,
                borderRadius: radii.field,
                borderWidth: 1,
                borderColor: t().success + "55",
                backgroundColor: t().fill,
              }}
            >
              <View style={{ ...row, gap: 6, alignItems: "center" }}>
                <Icon name="check" size={13} color={t().success} />
                <Text style={text(12.5, 540, t().success)}>
                  {tr(`已导出 ${r().count} 条记录`, `Exported ${r().count} item(s)`)}
                </Text>
              </View>
              <Text style={{ ...muted(11.5), fontFamily: "Menlo" }}>
                {tr("目标：", "Target: ")}
                {r().target}
              </Text>
              <If when={r().backup}>
                {(b) => (
                  <Text style={{ ...muted(11.5), fontFamily: "Menlo" }}>
                    {tr("备份：", "Backup: ")}
                    {b()}
                  </Text>
                )}
              </If>
            </View>
          )}
        </If>

        <If when={errMsg()}>
          <View style={{ ...row, gap: 8, alignItems: "center" }}>
            <Icon name="circle_alert" size={14} color={t().warning} />
            <Text style={text(12.5, 480, t().warning)}>{errMsg()}</Text>
          </View>
        </If>
      </View>

      <View
        style={{
          ...row,
          gap: 8,
          justifyContent: "flex-end",
          alignItems: "center",
          paddingTop: 16,
          borderTopWidth: 1,
          borderColor: t().line,
        }}
      >
        <Quiet label={tr("返回", "Back")} action={p.onBack} />
        <Quiet
          id="memory-export-confirm"
          primary
          disabled={exporting() || p.activeCount === 0}
          label={exporting() ? tr("导出中…", "Exporting…") : tr("备份并导出", "Backup & Export")}
          action={() => void runExport()}
        />
      </View>
    </View>
  );
}

function UnifiedMemoryView(p: Props) {
  const { c } = p;
  const workspaces = computed(() => {
    c.data();
    return v2CachedWorkspaces();
  });

  const initialWs =
    v2WorkspaceForPath(c.cwd())?.id ?? v2ActiveWorkspaceId() ?? workspaces()[0]?.id ?? null;

  const subView = signal<MemorySubView>({ kind: "list" });
  const activeScope = signal<Scope>(initialWs ? "workspace" : "personal");
  const selectedWsId = signal<string | null>(initialWs);
  const query = signal("");
  const showSuggested = signal(true);
  const showStale = signal(false);
  const importDismissedWs = signal<string[]>([]);

  const items = signal<MemoryItem[]>([]);
  const rulesTokensEst = signal(0);
  const rulesOverBudget = signal(false);
  const candidates = signal<MemoryImportCandidate[]>([]);
  const undoBanner = signal<{ id: string; preview: string } | null>(null);
  const notice = signal("");
  const autoSettings = signal<MemoryAutoSettings>({
    auto_extract_enabled: true,
    strict_confirm_all: false,
    claude_native_mode: "coexist_dedup",
    dreaming_enabled: true,
  });
  const dreamingBusy = signal(false);
  const showAutoConfig = signal(false);

  async function loadAutoSettings() {
    try {
      const cfg = await v2MemorySettingsGet();
      autoSettings.set(cfg);
    } catch {
      // Keep defaults on transient error
    }
  }

  async function updateAutoSettings(patch: Partial<MemoryAutoSettings>) {
    const next: MemoryAutoSettings = { ...autoSettings(), ...patch };
    autoSettings.set(next);
    try {
      const saved = await v2MemorySettingsSet(next);
      autoSettings.set(saved);
    } catch {
      void loadAutoSettings();
    }
  }

  async function triggerDreaming() {
    if (dreamingBusy()) return;
    dreamingBusy.set(true);
    try {
      const rep = await v2MemoryRunDreaming(selectedWsId() ?? undefined);
      notice.set(
        tr(
          `记忆整理完成：合并 ${rep.merged_count} 条 · 锚点过期标疑 ${rep.stale_flagged_count} 条 · 衰减归档 ${rep.decayed_archived_count} 条`,
          `Dreaming done: merged ${rep.merged_count} · stale anchors ${rep.stale_flagged_count} · decayed ${rep.decayed_archived_count}`,
        ),
      );
      void reload();
    } catch (e) {
      notice.set((e as Error).message || tr("整理失败", "Dreaming failed"));
    } finally {
      dreamingBusy.set(false);
    }
  }

  void loadAutoSettings();

  let loadSeq = 0;

  async function reload() {
    const seq = ++loadSeq;
    const scope = activeScope();
    const wsId = selectedWsId() ?? workspaces()[0]?.id ?? null;
    if (!selectedWsId() && wsId) selectedWsId.set(wsId);
    try {
      const res = await v2MemoryList({
        scope,
        workspace_id: scope === "workspace" ? wsId ?? undefined : undefined,
        query: query().trim() || undefined,
      });
      if (seq !== loadSeq) return;
      items.set(res.items);
      rulesTokensEst.set(res.rules_tokens_est);
      rulesOverBudget.set(res.rules_over_budget);
    } catch {
      // Keep previous list on transient error
    }
  }

  async function scanImports() {
    const wsId = selectedWsId() ?? workspaces()[0]?.id ?? null;
    try {
      const res = await v2MemoryImportScan({ workspace_id: wsId ?? undefined });
      candidates.set(res.candidates);
    } catch {
      candidates.set([]);
    }
  }

  // Handle jump-to-edit from MemoryUsageChip / MemorySuggestionBar without writing signals synchronously inside effect
  effect(() => {
    const targetId = c.memoryFocusId();
    if (!targetId) return;
    queueMicrotask(() => {
      c.memoryFocusId.set(null);
      void v2MemoryList({})
        .then((res) => {
          const found = res.items.find((i) => i.id === targetId);
          if (found) {
            activeScope.set(found.scope);
            if (found.workspace_id) selectedWsId.set(found.workspace_id);
            subView.set({ kind: "editor", item: found });
          }
        })
        .catch(() => {});
    });
  });

  effect(() => {
    activeScope();
    selectedWsId();
    query();
    queueMicrotask(() => void reload());
  });

  effect(() => {
    selectedWsId();
    queueMicrotask(() => void scanImports());
  });

  const unsub = onV2Push((kind) => {
    if (kind === "structural") {
      void reload();
    }
  });
  cleanup(unsub);

  const now = () => Date.now();
  const suggestedItems = computed(() => items().filter((i) => i.state === "suggested"));
  const activeItems = computed(() => items().filter((i) => i.state === "active"));

  const isStale = (item: MemoryItem) =>
    item.freshness_state === "stale_suspect" ||
    now() - (item.last_used_at ?? item.created_at) > STALE_DAYS_MS;

  const freshRules = computed(() =>
    activeItems().filter((i) => i.kind === "rule" && !isStale(i)),
  );
  const freshMemories = computed(() =>
    activeItems().filter((i) => i.kind === "memory" && !isStale(i)),
  );
  const staleItems = computed(() => activeItems().filter(isStale));

  const currentWorkspace = computed(
    () => workspaces().find((w) => w.id === selectedWsId()) ?? workspaces()[0] ?? null,
  );

  // Live counts for both underline tabs from cached list
  const workspaceCount = computed(() => {
    items();
    const wid = currentWorkspace()?.id;
    if (!wid) return 0;
    return v2CachedMemoryItems().filter(
      (i) => i.state !== "archived" && i.scope === "workspace" && i.workspace_id === wid,
    ).length;
  });
  const personalCount = computed(() => {
    items();
    return v2CachedMemoryItems().filter(
      (i) => i.state !== "archived" && i.scope === "personal",
    ).length;
  });

  const unimportedCount = computed(
    () => candidates().filter((cand) => !cand.already_imported).length,
  );
  const showImportStrip = computed(() => {
    const wsKey = selectedWsId() ?? "personal";
    return unimportedCount() > 0 && !importDismissedWs().includes(wsKey);
  });

  const workspaceSelectOptions = computed(() =>
    workspaces().map((w) => ({
      value: w.id,
      title: w.name,
    })),
  );

  async function undoLastDelete() {
    const target = undoBanner();
    if (!target) return;
    undoBanner.set(null);
    try {
      await v2MemoryUndo(target.id);
      notice.set(tr("已撤销删除", "Deletion undone"));
      void reload();
    } catch {
      // Ignore
    }
  }

  return (
    <View testID="memory-page">
      {/* SubView 1: Create / Edit Detail Pane */}
      <If when={subView().kind === "editor"}>
        <MemoryDetailView
          initial={
            subView().kind === "editor"
              ? (subView() as Extract<MemorySubView, { kind: "editor" }>).item
              : null
          }
          defaultScope={activeScope()}
          defaultKind={
            subView().kind === "editor"
              ? (subView() as Extract<MemorySubView, { kind: "editor" }>).defaultKind
              : undefined
          }
          defaultWorkspaceId={selectedWsId()}
          workspaces={workspaces()}
          onSaved={(saved) => {
            subView.set({ kind: "list" });
            activeScope.set(saved.scope);
            if (saved.workspace_id) selectedWsId.set(saved.workspace_id);
            notice.set(tr("已保存", "Saved"));
            void reload();
          }}
          onUndone={() => {
            subView.set({ kind: "list" });
            notice.set(tr("已恢复上一版本", "Reverted to previous version"));
            void reload();
          }}
          onDeleted={(del) => {
            subView.set({ kind: "list" });
            undoBanner.set({ id: del.id, preview: del.content_md.slice(0, 36) });
            void reload();
          }}
          onBack={() => subView.set({ kind: "list" })}
        />
      </If>

      {/* SubView 2: First-Run Read-Only Import Checklist */}
      <If when={subView().kind === "import"}>
        <MemoryImportView
          candidates={candidates()}
          workspaceId={selectedWsId()}
          onImported={(count) => {
            subView.set({ kind: "list" });
            notice.set(tr(`已导入 ${count} 条规则`, `Imported ${count} rule(s)`));
            void reload();
            void scanImports();
          }}
          onBack={() => subView.set({ kind: "list" })}
        />
      </If>

      {/* SubView 3: Explicit Manual CLI Export */}
      <If when={subView().kind === "export"}>
        <MemoryCliExportView
          scope={activeScope()}
          workspaceName={currentWorkspace()?.name || "Workspace"}
          workspaceId={selectedWsId()}
          activeCount={activeItems().length}
          onBack={() => subView.set({ kind: "list" })}
        />
      </If>

      {/* Main List View (Golden Gate: identical visual grammar to Skills & MCP / Providers) */}
      <If when={subView().kind === "list"}>
        <View style={{ gap: 20 }}>
          {/* Page Header */}
          <View style={{ gap: 6 }}>
            <View style={{ ...row, gap: 8, alignItems: "center" }}>
              <View style={{ flex: 1, minWidth: 140 }}>
                <PageHeading title={tr("规则与记忆", "Rules & Memory")} />
              </View>
              <Quiet
                id="memory-auto-config-toggle"
                icon="sliders_horizontal"
                label={tr("自动提炼", "Auto-Memory")}
                action={() => showAutoConfig.update((v) => !v)}
              />
              <Quiet
                id="memory-export-open"
                icon="external_link"
                label={tr("导出", "Export")}
                action={() => subView.set({ kind: "export" })}
              />
              <Quiet
                id="memory-new"
                primary
                icon="plus"
                label={tr("新建", "New")}
                action={() => subView.set({ kind: "editor", item: null })}
              />
            </View>
            <Text style={muted(12)}>
              {tr(
                "个人规则跟人走，工作区规则按项目严格隔离；仅在执行者进程运行时注入，绝不改动本机 CLI 全局配置。",
                "Personal items follow you everywhere; Workspace items stay strictly isolated per repo with zero global CLI mutation.",
              )}
            </Text>
          </View>

          {/* Collapsible Golden Gate Auto-Memory, Claude Native Coexistence & Dreaming Controls (D14) */}
          <If when={showAutoConfig()}>
            <View
              testID="memory-auto-settings-panel"
              style={{
                gap: 14,
                paddingVertical: 14,
                borderTopWidth: 1,
                borderBottomWidth: 1,
                borderColor: t().line,
              }}
            >
              <View style={{ ...row, gap: 14, alignItems: "center" }}>
                <View style={{ flex: 1, gap: 2 }}>
                  <Text style={text(13, 540, t().ink)}>
                    {tr("后台自动提炼记忆", "Background Auto-Memory Extraction")}
                  </Text>
                  <Text style={muted(11.5)}>
                    {tr(
                      "由内部小模型在已定案结论后自动提炼，低风险静默生效并可撤销，冲突或硬规则始终先确认。",
                      "Uses SmallModel on committed outcomes only; low-risk items auto-save with undo, conflicts/rules always ask first.",
                    )}
                  </Text>
                </View>
                <Switch
                  testID="memory-auto-extract-switch"
                  checked={autoSettings().auto_extract_enabled}
                  accessibilityLabel={tr("后台自动提炼记忆", "Background Auto-Memory Extraction")}
                  onChange={(e) => void updateAutoSettings({ auto_extract_enabled: e.checked })}
                />
              </View>

              <View style={{ ...row, gap: 14, alignItems: "center" }}>
                <View style={{ flex: 1, gap: 2 }}>
                  <Text style={text(13, 540, t().ink)}>
                    {tr("严格模式（全部先确认）", "Strict Mode (Confirm Everything)")}
                  </Text>
                  <Text style={muted(11.5)}>
                    {tr(
                      "开启后，所有自动提炼条目都进入「待确认」列表，必须点一下才生效。",
                      "When enabled, every extracted memory waits in Pending Review until confirmed.",
                    )}
                  </Text>
                </View>
                <Switch
                  testID="memory-strict-confirm-switch"
                  checked={autoSettings().strict_confirm_all}
                  accessibilityLabel={tr("严格模式", "Strict Mode")}
                  onChange={(e) => void updateAutoSettings({ strict_confirm_all: e.checked })}
                />
              </View>

              <View style={{ flexDirection: "row", gap: 14, alignItems: "flex-end", flexWrap: "wrap" }}>
                <Field style={{ flex: 1, minWidth: 220 }}>
                  <FieldLabel>
                    <Text>{tr("Claude 原生记忆协同", "Claude Native Memory Mode")}</Text>
                  </FieldLabel>
                  <Select
                    size="md"
                    triggerTestID="memory-claude-native-mode"
                    style={{ width: "100%" }}
                    value={autoSettings().claude_native_mode}
                    items={[
                      {
                        value: "coexist_dedup",
                        title: tr("共存去重（只读比对 MEMORY.md）", "Coexist & Dedup (read-only MEMORY.md)"),
                      },
                      {
                        value: "strict_disable",
                        title: tr("严格禁用原生（按进程注入隔离）", "Strict Legato-only (per-process env)"),
                      },
                    ]}
                    onChange={(e) => {
                      const val = String(e.value ?? "coexist_dedup") as ClaudeNativeMemoryMode;
                      void updateAutoSettings({ claude_native_mode: val });
                    }}
                  />
                </Field>
                <ActionButton
                  variant="outline"
                  size="md"
                  testID="memory-run-dreaming"
                  disabled={dreamingBusy()}
                  onPress={() => void triggerDreaming()}
                >
                  <Text style={text(12.5, 520, t().ink)}>
                    {dreamingBusy()
                      ? tr("整理中…", "Consolidating…")
                      : tr("立即整理与去重", "Consolidate & Deduplicate")}
                  </Text>
                </ActionButton>
              </View>
            </View>
          </If>

          {/* Restrained First-Run Import Strip (matching Skills & MCP) */}
          <If when={showImportStrip()}>
            <View
              testID="memory-import-banner"
              style={{
                ...row,
                gap: 6,
                height: 52,
                paddingLeft: 14,
                paddingRight: 8,
                borderRadius: radii.field,
                borderWidth: 1,
                borderColor: t().line,
                backgroundColor: t().fill,
                alignItems: "center",
              }}
            >
              <ActionButton
                variant="ghost"
                size="sm"
                testID="memory-import-review"
                accessibilityLabel={tr("查看并导入已有规则", "Review and import existing rules")}
                onPress={() => subView.set({ kind: "import" })}
                style={[
                  actionLayout.row,
                  { ...row, flex: 1, minWidth: 0, height: 48, paddingHorizontal: 0, gap: 12 },
                ]}
              >
                <Icon name="files" size={16} color={t().primary} />
                <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                  <Text style={text(13, 540)}>
                    {tr(
                      `发现 ${unimportedCount()} 条已有规则可导入`,
                      `Found ${unimportedCount()} existing rule(s) to import`,
                    )}
                  </Text>
                  <Text style={muted(11)}>
                    {tr(
                      "来自 AGENTS.md · CLAUDE.md · .cursor/rules · 只读复制纳管",
                      "From AGENTS.md · CLAUDE.md · .cursor/rules · Read-only copy",
                    )}
                  </Text>
                </View>
                <Text style={text(12, 520, t().primary)}>{tr("查看并导入", "Review")}</Text>
                <Icon name="chevron_right" size={13} color={t().primary} />
              </ActionButton>
              <IconButton
                id="memory-import-dismiss"
                icon="x"
                size={12}
                label={tr("暂不提示", "Dismiss")}
                action={() => {
                  const key = selectedWsId() ?? "personal";
                  importDismissedWs.update((list) => [...list, key]);
                }}
              />
            </View>
          </If>

          {/* Live Token Budget Gauge for Rules & On-Demand Memories */}
          <View testID="memory-token-budget-gauge">
            <TokenBudgetBar
              used={rulesTokensEst()}
              limit={2000}
              label={tr("常驻规则上下文预算", "Always-On Rules Budget")}
              detail={tr(
                `约 ${rulesTokensEst()} / 2,000 tok · ${freshRules().length} 条常驻规则 · ${freshMemories().length} 条按需记忆`,
                `~${rulesTokensEst()} / 2,000 tok · ${freshRules().length} rules · ${freshMemories().length} on-demand`,
              )}
            />
          </View>

          {/* Token budget advisory for rules (never silently truncated!) */}
          <If when={rulesOverBudget()}>
            <View
              testID="memory-budget-warning"
              style={{
                ...row,
                gap: 8,
                paddingHorizontal: 12,
                paddingVertical: 9,
                borderRadius: radii.field,
                borderWidth: 1,
                borderColor: t().warning + "55",
                backgroundColor: t().fill,
                alignItems: "center",
              }}
            >
              <Icon name="circle_alert" size={14} color={t().warning} />
              <Text style={{ ...text(12, 480, t().warning), flex: 1 }}>
                {tr(
                  `当前规则约 ${rulesTokensEst()} tokens，超出推荐上限（2,000 tokens）。不会静默截断，建议将背景事实转为「记忆」。`,
                  `Active rules estimate ~${rulesTokensEst()} tokens (above 2,000 recommended). Nothing is truncated; consider moving facts to Memory.`,
                )}
              </Text>
            </View>
          </If>

          {/* Undo Toast Bar after deletion */}
          <If when={undoBanner()}>
            {(u) => (
              <View
                testID="memory-undo-bar"
                style={{
                  ...row,
                  gap: 10,
                  paddingHorizontal: 13,
                  paddingVertical: 9,
                  borderRadius: radii.field,
                  borderWidth: 1,
                  borderColor: t().line,
                  backgroundColor: t().fill,
                  alignItems: "center",
                }}
              >
                <Icon name="rotate_ccw" size={13} color={t().muted} />
                <Text style={{ ...text(12.5, 480, t().ink), flex: 1, numberOfLines: 1 }}>
                  {tr(`已删除「${u().preview}」`, `Deleted "${u().preview}"`)}
                </Text>
                <ActionButton
                  variant="outline"
                  size="xs"
                  testID="memory-undo-delete"
                  onPress={() => void undoLastDelete()}
                >
                  {tr("撤销", "Undo")}
                </ActionButton>
                <IconButton
                  icon="x"
                  size={12}
                  label={tr("关闭", "Dismiss")}
                  action={() => undoBanner.set(null)}
                />
              </View>
            )}
          </If>

          {/* Subtle status notice */}
          <If when={notice()}>
            <View style={{ ...row, justifyContent: "space-between", alignItems: "center", marginTop: -8 }}>
              <Text style={text(12, 480, t().primary)}>{notice()}</Text>
              <ActionButton variant="ghost" size="xs" onPress={() => notice.set("")}>
                <Text style={muted(11.5)}>{tr("关闭", "Dismiss")}</Text>
              </ActionButton>
            </View>
          </If>

          {/* Single-Baseline Scope Tabs + Workspace Selector + Inline Search */}
          <View
            style={{
              ...row,
              justifyContent: "space-between",
              alignItems: "center",
              gap: 12,
              flexWrap: "wrap",
            }}
          >
            <View style={{ ...row, gap: 10, alignItems: "center" }}>
              <Tabs
                value={activeScope()}
                onChange={(e) => {
                  const picked = e.value;
                  if (picked === "personal" || picked === "workspace") {
                    activeScope.set(picked);
                    query.set("");
                  }
                }}
              >
                <TabsList variant="line" size="sm" accessibilityLabel={tr("生效范围", "Scope")}>
                  <TabsTrigger
                    value="workspace"
                    testID="memory-scope-workspace"
                    disabled={workspaces().length === 0}
                  >
                    {currentWorkspace() && workspaces().length <= 1
                      ? tr(
                          `工作区：${currentWorkspace()!.name} (${workspaceCount()})`,
                          `Workspace: ${currentWorkspace()!.name} (${workspaceCount()})`,
                        )
                      : tr(`工作区 (${workspaceCount()})`, `Workspace (${workspaceCount()})`)}
                  </TabsTrigger>
                  <TabsTrigger value="personal" testID="memory-scope-personal">
                    {tr(`个人 (${personalCount()})`, `Personal (${personalCount()})`)}
                  </TabsTrigger>
                </TabsList>
              </Tabs>

              <If when={activeScope() === "workspace" && workspaces().length > 1}>
                <View style={{ width: 172 }}>
                  <Select
                    size="sm"
                    triggerTestID="memory-workspace-picker"
                    style={{ width: "100%" }}
                    value={selectedWsId() ?? workspaces()[0]?.id ?? ""}
                    items={workspaceSelectOptions()}
                    onChange={(e) => {
                      if (typeof e.value === "string") selectedWsId.set(e.value);
                    }}
                  />
                </View>
              </If>
            </View>

            <View style={{ width: 196 }}>
              <Input
                size="sm"
                cleanable={false}
                testID="memory-search"
                accessibilityLabel={tr("搜索规则与记忆", "Search rules and memory")}
                placeholder={tr("搜索…", "Filter…")}
                autoCorrect={false}
                value={query()}
                onChange={(e) => query.set(e.value)}
              />
            </View>
          </View>

          {/* Pending Agent Suggestions (collapsible, only shown when suggestions exist) */}
          <If when={suggestedItems().length > 0}>
            <View testID="memory-suggested-section" style={{ gap: 10 }}>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="memory-suggested-toggle"
                onPress={() => showSuggested.update((v) => !v)}
                style={[actionLayout.row, { ...row, gap: 6, paddingHorizontal: 0, alignSelf: "flex-start" }]}
              >
                <Icon
                  name={showSuggested() ? "chevron_down" : "chevron_right"}
                  size={12}
                  color={t().primary}
                />
                <Text style={text(12.5, 580, t().primary)}>
                  {tr(`待确认 · ${suggestedItems().length}`, `Pending review · ${suggestedItems().length}`)}
                </Text>
              </ActionButton>
              <If when={showSuggested()}>
                <View style={{ gap: 8 }}>
                  <Each of={suggestedItems()} key={(m) => m.id}>
                    {(item) => (
                      <MemorySuggestionBar
                        c={c}
                        item={item()}
                        activeItems={activeItems()}
                        onEdit={(target) => subView.set({ kind: "editor", item: target })}
                        onResolved={() => void reload()}
                      />
                    )}
                  </Each>
                </View>
              </If>
            </View>
          </If>

          {/* Section 1: Rules (Always applied) */}
          <View testID="memory-rules-section" style={{ gap: 8 }}>
            <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
              <Text style={muted(12, 560)}>
                {freshRules().length > 0
                  ? tr(`规则 · 始终生效 · ${freshRules().length}`, `Rules · Always applied · ${freshRules().length}`)
                  : tr("规则 · 始终生效", "Rules · Always applied")}
              </Text>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="memory-quick-add-rule"
                onPress={() => subView.set({ kind: "editor", item: null, defaultKind: "rule" })}
              >
                <Text style={muted(11.5, 500)}>{tr("+ 添加规则", "+ Add rule")}</Text>
              </ActionButton>
            </View>

            <If
              when={freshRules().length > 0}
              else={
                <View
                  style={{
                    borderTopWidth: 1,
                    borderColor: t().line,
                    paddingVertical: 14,
                  }}
                >
                  <Text style={{ ...muted(12.5), lineHeight: 19 }}>
                    {tr(
                      "还没有规则。点击右上角「新建」，或在对话输入框输入「& 用 pnpm 不要用 npm」随手记下。",
                      'No rules yet. Click "New" above, or type "& Use pnpm instead of npm" in chat.',
                    )}
                  </Text>
                </View>
              }
            >
              <View style={{ borderTopWidth: 1, borderColor: t().line }}>
                <Each of={freshRules()} key={(m) => m.id}>
                  {(item) => (
                    <MemoryRow
                      item={item()}
                      onOpen={() => subView.set({ kind: "editor", item: item() })}
                      onUpdated={() => void reload()}
                      onDeleted={(del) => {
                        undoBanner.set({ id: del.id, preview: del.content_md.slice(0, 36) });
                        void reload();
                      }}
                    />
                  )}
                </Each>
              </View>
            </If>
          </View>

          {/* Section 2: Memories (Recalled on demand) */}
          <View testID="memory-facts-section" style={{ gap: 8 }}>
            <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
              <Text style={muted(12, 560)}>
                {freshMemories().length > 0
                  ? tr(`记忆 · 按需想起 · ${freshMemories().length}`, `Memories · On demand · ${freshMemories().length}`)
                  : tr("记忆 · 按需想起", "Memories · On demand")}
              </Text>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="memory-quick-add-fact"
                onPress={() => subView.set({ kind: "editor", item: null, defaultKind: "memory" })}
              >
                <Text style={muted(11.5, 500)}>{tr("+ 添加记忆", "+ Add memory")}</Text>
              </ActionButton>
            </View>

            <If
              when={freshMemories().length > 0}
              else={
                <View
                  style={{
                    borderTopWidth: 1,
                    borderColor: t().line,
                    paddingVertical: 14,
                  }}
                >
                  <Text style={{ ...muted(12.5), lineHeight: 19 }}>
                    {tr(
                      "还没有记忆。适合记录仓库事实、测试命令或个人偏好，Legato 会按当前任务相关度自动挑选注入。",
                      "No memories yet. Store repo facts, test commands, or habits — Legato recalls only the relevant ones per task.",
                    )}
                  </Text>
                </View>
              }
            >
              <View style={{ borderTopWidth: 1, borderColor: t().line }}>
                <Each of={freshMemories()} key={(m) => m.id}>
                  {(item) => (
                    <MemoryRow
                      item={item()}
                      onOpen={() => subView.set({ kind: "editor", item: item() })}
                      onUpdated={() => void reload()}
                      onDeleted={(del) => {
                        undoBanner.set({ id: del.id, preview: del.content_md.slice(0, 36) });
                        void reload();
                      }}
                    />
                  )}
                </Each>
              </View>
            </If>
          </View>

          {/* Section 3: Potentially stale (>30 days unused, collapsed by default) */}
          <If when={staleItems().length > 0}>
            <View testID="memory-stale-section" style={{ gap: 6 }}>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="memory-stale-toggle"
                onPress={() => showStale.update((v) => !v)}
                style={[actionLayout.row, { ...row, gap: 6, paddingHorizontal: 0, alignSelf: "flex-start" }]}
              >
                <Icon name={showStale() ? "chevron_down" : "chevron_right"} size={12} />
                <Text style={muted(12, 540)}>
                  {tr(`可能已过时 · ${staleItems().length}`, `Possibly stale · ${staleItems().length}`)}
                </Text>
              </ActionButton>
              <If when={showStale()}>
                <View style={{ borderTopWidth: 1, borderColor: t().line }}>
                  <Each of={staleItems()} key={(m) => m.id}>
                    {(item) => (
                      <MemoryRow
                        item={item()}
                        onOpen={() => subView.set({ kind: "editor", item: item() })}
                        onUpdated={() => void reload()}
                        onDeleted={(del) => {
                          undoBanner.set({ id: del.id, preview: del.content_md.slice(0, 36) });
                          void reload();
                        }}
                      />
                    )}
                  </Each>
                </View>
              </If>
            </View>
          </If>
        </View>
      </If>
    </View>
  );
}

export function MemoryPage(p: Props) {
  const { c } = p;
  if (c.page() === "memory") {
    return (
      <Scroll keyboardShouldPersistTaps="handled" style={{ flex: 1 }} contentStyle={{ paddingHorizontal: 36, paddingTop: 24, paddingBottom: 48 }}>
        <View style={{ width: "100%", maxWidth: 760, alignSelf: "center" }}>
          <UnifiedMemoryView c={c} />
        </View>
      </Scroll>
    );
  }
  if (c.page() === "personal") {
    return <Settings c={c} />;
  }

  // Project Overview page (§6.1): "项目指令" and "记忆" removed; only "执行规范" & "持续审查" remain under 项目设置.
  const settings = ["执行规范", "持续审查"];
  const storedTab = c.projectTabs.get(c.projectRoot()) || "概览";
  const initialTab = storedTab === "项目指令" || storedTab === "记忆" ? "执行规范" : storedTab;
  const tab = signal(initialTab);
  const pickTab = (v: string) => {
    tab.set(v);
    c.projectTabs.set(c.projectRoot(), v);
  };
  const sessions = computed(() =>
    c.data().sessions.filter((s) => s.cwd === c.projectRoot() && !s.archived),
  );

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 32, paddingTop: 20 }}>
      <View style={{ width: "100%", maxWidth: 700, alignSelf: "center", gap: 20 }}>
        <View style={{ gap: 19 }}>
          <View style={{ ...row, gap: 10 }}>
            <Icon name="folder_open" size={23} color={t().copy} />
            <Text style={{ ...text(24, 620), flex: 1, numberOfLines: 1 }}>
              {folderName(c.projectRoot())}
            </Text>
            <Button
              id="chat-here"
              label={tr("新会话", "New Chat")}
              icon="square_pen"
              action={() => c.switchTo(0, c.projectRoot())}
            />
          </View>
          <CopyText small body={c.projectRoot()} />
          <View
            style={{
              ...row,
              gap: 4,
              flexWrap: "wrap",
              borderBottomWidth: 1,
              borderColor: t().line,
              paddingBottom: 10,
            }}
          >
            <Each
              of={[
                "概览",
                "会话",
                ...(c.library().flows.length || tab() === "工作流" ? ["工作流"] : []),
                "项目设置",
              ]}
            >
              {(v) => (
                <Link
                  compact
                  id={"project-" + v()}
                  label={v()}
                  on={v() === "项目设置" ? settings.includes(tab()) : tab() === v()}
                  action={() => pickTab(v() === "项目设置" ? "执行规范" : v())}
                />
              )}
            </Each>
            <View style={{ flex: 1 }} />
            <Link
              compact
              id="project-open-memory"
              label={tr("规则与记忆", "Rules & Memory")}
              action={() => c.openSettings("记忆")}
            />
          </View>
          <If when={settings.includes(tab())}>
            <View style={{ ...row, gap: 4, flexWrap: "wrap" }}>
              <Each of={settings}>
                {(v) => (
                  <Link
                    compact
                    id={"project-" + v()}
                    label={v() === "执行规范" ? tr("执行默认值", "Execution Defaults") : v()}
                    on={tab() === v()}
                    action={() => pickTab(v())}
                  />
                )}
              </Each>
            </View>
          </If>
          <If when={tab() === "执行规范"}>
            <ProjectRules c={c} session={sessions()[0]?.session || 0} />
          </If>
          <If when={tab() === "概览" || tab() === "会话"}>
            <View style={{ gap: 5 }}>
              <Section
                label={
                  tab() === "概览"
                    ? tr("继续最近的会话", "Resume Recent")
                    : tr(`会话 · ${sessions().length}`, `Threads · ${sessions().length}`)
                }
              />
              <Each of={sessions().slice(0, tab() === "概览" ? 1 : undefined)} key={(s) => s.session}>
                {(s) => (
                  <ActionButton
                    variant="ghost"
                    size="sm"
                    onPress={() => c.switchTo(s().session)}
                    style={[actionLayout.row, { ...row, padding: 9, gap: 9 }]}
                  >
                    <Icon name="corner_down_right" size={14} />
                    <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
                      <Text style={{ ...text(14, 500), numberOfLines: 1 }}>{s().title}</Text>
                      <ThreadLedgerSummary c={c} threadId={v2ThreadUuidForSession(s().session)} id={"project-ledger-" + s().session} compact />
                    </View>
                    <Icon name="chevron_right" size={13} />
                  </ActionButton>
                )}
              </Each>
              <If when={!sessions().length}>
                <CopyText small body={tr("还没有会话，可在此项目中开始对话。", "No threads in this project yet.")} />
              </If>
            </View>
          </If>
          <If when={tab() === "工作流"}>
            <View style={{ gap: 5 }}>
              <Section label={tr(`工作流 · ${c.library().flows.length}`, `Workflows · ${c.library().flows.length}`)} />
              <Each of={c.library().flows} key={(f) => f.id}>
                {(f) => (
                  <ActionButton
                    variant="ghost"
                    size="sm"
                    onPress={() => {
                      c.switchTo(f().session);
                      c.openFlow(f().id);
                    }}
                    style={[actionLayout.row, { ...row, padding: 9, gap: 9 }]}
                  >
                    <Icon name="git_branch" />
                    <Text style={{ ...text(14, 500), flex: 1 }}>{f().title}</Text>
                    <Text style={muted(12)}>
                      {f().active ? tr("运行中", "Running") : tr(`${f().runs} 次运行`, `${f().runs} runs`)}
                    </Text>
                    <Icon name="chevron_right" size={13} />
                  </ActionButton>
                )}
              </Each>
            </View>
          </If>
          <If when={tab() === "持续审查"}>
            <ReviewSettings c={c} />
          </If>
        </View>
      </View>
    </Scroll>
  );
}

function Material(p: Props & { id: string; label: string; value: string; detail?: string; readonly?: boolean }) {
  const { c } = p;
  const expanded = signal(false);
  const used = () => !c.excluded().includes(p.id);
  return (
    <View style={{ paddingVertical: 8, borderBottomWidth: 1, borderColor: t().line, gap: 6 }}>
      <View style={{ ...row, gap: 4 }}>
        <ActionButton
          variant="ghost"
          size="sm"
          testID={"detail-" + p.id}
          accessibilityLabel={p.label}
          onPress={() => expanded.set(!expanded())}
          style={[actionLayout.row, { ...row, height: 30, flex: 1, gap: 6 }]}
        >
          <Icon name={expanded() ? "chevron_down" : "chevron_right"} size={13} />
          <Text
            style={{
              ...text(13, 500, used() || p.readonly ? t().ink : t().muted),
              flex: 1,
              numberOfLines: 1,
            }}
          >
            {p.label}
          </Text>
        </ActionButton>
        <If when={!p.readonly}>
          <Link
            compact
            id={"toggle-" + p.id}
            label={used() ? tr("本轮排除", "Exclude") : tr("恢复使用", "Restore")}
            on={!used()}
            action={() => c.exclude(p.id)}
          />
        </If>
      </View>
      <If when={expanded() && p.detail}>
        <CopyText small body={p.detail || ""} />
      </If>
      <CopyText small={!expanded()} lines={expanded() ? undefined : 2} body={p.value} />
    </View>
  );
}

function Inputs(p: Props) {
  const { c } = p;
  const full = signal(false);
  const preview = signal<MemoryPreviewInjectionResult | null>(null);

  const rounds = computed(() =>
    c
      .stream()
      .filter((t) => c.owner(t.turn) === c.goalId() && t.state === "done" && (!t.round || t.round.state === "done"))
      .slice()
      .reverse(),
  );

  // Live preview of exactly which rules & memories will be injected on the next send (§6.1)
  effect(() => {
    const sid = c.sid();
    const cwd = c.cwd();
    const prompt = c.draft();
    const excl = c
      .excluded()
      .map((k) => (k.startsWith("mem:") ? k.slice(4) : ""))
      .filter(Boolean);
    const threadId = sid ? v2ThreadUuidForSession(sid) : undefined;
    const wsId = v2WorkspaceForPath(cwd)?.id ?? v2ActiveWorkspaceId() ?? undefined;
    if (!threadId && !wsId) {
      queueMicrotask(() => preview.set(null));
      return;
    }
    let active = true;
    void v2MemoryPreviewInjection({
      thread_id: threadId,
      workspace_id: threadId ? undefined : wsId,
      agent_id: c.target(),
      prompt,
      excluded_memory_ids: excl,
    })
      .then((res) => {
        if (active) preview.set(res);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  });

  const injectedItems = computed(() => {
    const pr = preview();
    if (!pr) return [] as MemoryItem[];
    return [...pr.rules, ...pr.memories];
  });

  return (
    <View style={{ gap: 9 }}>
      <View style={{ ...row, gap: 7, flexWrap: "wrap" }}>
        <Icon name={c.target()} size={18} />
        <Text style={text(13, 550)}>
          {c.multi() ? tr("各实例共享材料", "Shared across agents") : nameOf(c.target())}
        </Text>
        <View style={{ flex: 1 }} />
        <Text style={muted(11)}>
          {tr("可用历史约 ", "History ~")}
          {size(c.library().bytes)}
        </Text>
      </View>

      <If when={c.excluded().length}>
        <CopyText
          small
          body={tr(
            "已在本轮排除部分条目，仅对下一次发送生效，发送后自动恢复。",
            "Excluded items apply only to your next send and reset automatically afterward.",
          )}
        />
        <Button
          label={tr("还原本轮选择", "Reset exclusions")}
          action={() => {
            c.excluded.set([]);
          }}
        />
      </If>

      <If when={c.materials().length}>
        <Section label={tr("本轮附件 · 在输入框移除", "Attachments · remove in composer")} />
        <Each of={c.materials()}>
          {(m) => (
            <Material
              c={c}
              readonly
              id={"file-" + m().name}
              label={
                m().name +
                (m().live ? tr(" · 动态", " · live") : tr(" · 快照", " · snapshot"))
              }
              value={m().text}
            />
          )}
        </Each>
      </If>

      {/* Read-only preview of rules & recalled memories for this turn + per-turn exclude toggle */}
      <View style={{ gap: 4 }}>
        <View style={{ ...row, gap: 6, alignItems: "center" }}>
          <Section
            label={tr(
              `本轮将注入的规则与记忆 · ${injectedItems().length} 条`,
              `Rules & memories for next turn · ${injectedItems().length}`,
            )}
          />
          <View style={{ flex: 1 }} />
          <Link
            compact
            id="context-open-memory"
            label={tr("管理规则与记忆", "Manage")}
            action={() => c.openSettings("记忆")}
          />
        </View>
        <If
          when={injectedItems().length > 0}
          else={
            <CopyText
              small
              body={tr(
                "当前没有匹配的规则或记忆。可在输入框以「& 内容」随手记下。",
                'No matching rules or memories yet. Type "& note" in chat to save one.',
              )}
            />
          }
        >
          <Each of={injectedItems()} key={(item) => item.id}>
            {(item) => (
              <Material
                c={c}
                id={"mem:" + item().id}
                label={
                  (item().kind === "rule" ? "● " : "○ ") +
                  (item().scope === "personal" ? tr("个人", "Personal") : tr("工作区", "Workspace")) +
                  " · " +
                  (item().kind === "rule" ? tr("规则", "Rule") : tr("记忆", "Memory"))
                }
                value={item().content_md}
              />
            )}
          </Each>
        </If>
        <If when={preview()?.repo_docs?.length}>
          <Text style={muted(11.5)}>
            {tr("仓库指令文件：", "Repo docs: ")}
            {preview()!.repo_docs.join(" · ")}
          </Text>
        </If>
      </View>

      <Budget c={c} />
      <DecisionPanel c={c} />

      <If when={rounds().length}>
        <Section label={tr(`会话历史 · ${rounds().length} 轮`, `Thread history · ${rounds().length} turns`)} />
        <Each of={rounds().slice(0, full() ? undefined : 6)} key={(v) => v.turn}>
          {(v) => (
            <View style={{ gap: 4 }}>
              <Material
                c={c}
                id={"t:" + v().turn}
                label={"#" + v().turn + " · " + nameOf(v().harness)}
                value={
                  v()
                    .messages.map((m) => (roles[m.role] || m.role) + " · " + m.body)
                    .join("\n") || v().prompt
                }
              />
              <View style={row}>
                <Button
                  id={"keep-" + v().turn}
                  label={
                    c.current()?.kept?.includes(v().turn)
                      ? tr("取消固定", "Unpin turn")
                      : tr("固定本轮原文", "Pin verbatim turn")
                  }
                  action={() => c.toggleKeep(v().turn)}
                />
              </View>
            </View>
          )}
        </Each>
        <If when={rounds().length > 6}>
          <Link
            compact
            label={full() ? tr("收起", "Show less") : tr("显示全部历史", "Show all")}
            action={() => full.set(!full())}
          />
        </If>
      </If>
    </View>
  );
}

export function Inspector(p: Props) {
  const { c } = p;
  return (
    <View style={{ flex: 1, minHeight: 0, backgroundColor: t().paper }}>
      <View style={{ ...row, height: 36, paddingHorizontal: 20 }}>
        <Text style={muted(12, 550)}>
          {c.receipt() ? tr("当时发送的内容", "Sent in this turn") : tr("下次发送", "Next turn context")}
        </Text>
      </View>
      <Scroll style={{ flex: 1 }} contentStyle={{ paddingHorizontal: 20, paddingBottom: 32, gap: 8 }}>
        <If when={c.receipt()} else={<Inputs c={c} />}>
          {(r) => (
            <View style={{ gap: 8 }}>
              <Text style={text(14, 550)}>
                #{r().turn} · {nameOf(r().target)} ·{" "}
                {r().resumed ? tr("沿用线程", "Resumed") : tr("新线程", "Fresh session")}
              </Text>
              <CopyText
                small
                body={
                  (r().state === "done" ? tr("执行已完成。", "Completed. ") : tr("执行未确认。", "Unconfirmed. ")) +
                  tr("以下为 Legato 组装的本轮输入。", "Inputs assembled by Legato for this turn.")
                }
              />
              <If when={r().excluded.length}>
                <CopyText
                  small
                  body={
                    tr("本轮排除 · ", "Excluded · ") +
                    r()
                      .excluded.map((k) =>
                        k.replace("mem:", tr("记忆 ", "Memory ")).replace("t:", tr("对话 #", "Turn #")),
                      )
                      .join("、")
                  }
                />
              </If>
              <Section label={tr("本轮指令", "Prompt")} />
              <CopyText body={r().prompt} />
              <Section label={tr(`本轮补入 · ${r().sent.length} 项`, `Injected · ${r().sent.length}`)} />
              <Each of={r().sent} key="index">
                {(m, i) => (
                  <Material
                    readonly
                    c={c}
                    id={"sent-" + i()}
                    label={m().title || (roles[m().role] || m().role) + " · " + m().harness}
                    value={m().body}
                  />
                )}
              </Each>
              <Button
                label={tr("查看下一轮", "Inspect next turn")}
                id="next-context"
                action={() => c.receipt.set(null)}
              />
            </View>
          )}
        </If>
      </Scroll>
    </View>
  );
}
