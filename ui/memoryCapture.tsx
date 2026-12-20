import {
  Button as ActionButton,
  Textarea,
  ToggleGroup,
  ToggleGroupItem,
} from "nsh-longbridge";
import { View, Text, signal, computed, linkedSignal } from "nsh";
import { actionLayout, radii } from "./design";
import { dark, Icon, IconButton, motion, muted, row, text, theme as t } from "./common";
import { Quiet } from "./agentChecks";
import { reveal } from "./surfaces";
import { type Client, type Scope, nameOf } from "./client";
import { tr } from "./i18n/index.ts";
import type { MemoryItem, MemoryKind, MemoryStorage } from "./generated/protocol.ts";
import {
  v2ActiveWorkspaceId,
  v2CachedMemoryItems,
  v2MemoryList,
  v2MemoryResolveSuggestion,
  v2MemoryUpsert,
  v2WorkspaceForPath,
} from "./v2Bridge";
import {
  detectRepeatedCorrection,
  findConflictingMemory,
  inferMemoryKind,
  parseQuickMemoryInput,
} from "./memoryLogic";

export {
  detectRepeatedCorrection,
  findConflictingMemory,
  inferMemoryKind,
  parseQuickMemoryInput,
};

/** Small geometric indicator: solid primary dot for always-on Rules, hollow ring for on-demand Memories. */
export function MemoryKindDot(p: { kind: MemoryKind; muted?: boolean }) {
  return (
    <View
      style={{
        width: 7,
        height: 7,
        borderRadius: radii.round,
        flexShrink: 0,
        backgroundColor:
          p.kind === "rule" ? (p.muted ? t().muted : t().primary) : "transparent",
        borderWidth: p.kind === "rule" ? 0 : 1.5,
        borderColor: p.muted ? t().border : t().muted,
      }}
    />
  );
}

/**
 * §5.1 Quick inline capture popover above composer (`# ...`, `/记住 ...`, select-to-remember,
 * or 2nd-time correction sediment).
 */
export function MemoryCaptureSheet(p: { c: Client; onDone?: () => void }) {
  const { c } = p;
  const seed = () => c.memoryCapture();
  const appear = reveal(130, 4);

  const body = linkedSignal(() => seed()?.text ?? "");
  const scope = linkedSignal<Scope>(() => {
    const s = seed();
    const hasWs = Boolean(v2WorkspaceForPath(c.cwd())?.id || v2ActiveWorkspaceId());
    return s?.defaultScope === "personal" || !hasWs ? "personal" : "workspace";
  });
  const kind = linkedSignal<MemoryKind>(() => {
    const s = seed();
    if (!s) return "rule";
    return s.defaultKind ?? inferMemoryKind(s.text);
  });
  const storage = linkedSignal<MemoryStorage>(() => {
    seed();
    return "local";
  });
  const saving = signal(false);
  const saveError = linkedSignal(() => {
    seed();
    return "";
  });

  const activeWorkspace = computed(() => {
    const byPath = v2WorkspaceForPath(c.cwd());
    if (byPath) return byPath;
    const id = v2ActiveWorkspaceId();
    return id ? { id, name: c.here() || tr("当前工作区", "Current Workspace") } : null;
  });

  async function save(overrideStorage?: MemoryStorage) {
    const textVal = body().trim();
    if (!textVal || saving()) return;
    const ws = activeWorkspace();
    const effScope: Scope = scope() === "workspace" && ws ? "workspace" : "personal";
    const effKind = kind();
    const effStorage: MemoryStorage =
      effScope === "workspace" && effKind === "rule" ? (overrideStorage ?? storage()) : "local";

    saving.set(true);
    saveError.set("");
    try {
      await v2MemoryUpsert({
        scope: effScope,
        workspace_id: effScope === "workspace" ? ws?.id : undefined,
        kind: effKind,
        storage: effStorage,
        content_md: textVal,
        source:
          seed()?.source === "correction"
            ? { kind: "correction", thread_id: String(c.sid() || "") }
            : { kind: "manual" },
      });
      c.closeMemoryCapture(false);
      c.notifyMemorySaved(
        effScope === "personal"
          ? tr("已存为个人记忆", "Saved to Personal")
          : effKind === "rule"
            ? tr("已存为工作区规则", "Saved as Workspace rule")
            : tr("已存为工作区记忆", "Saved as Workspace memory"),
      );
      p.onDone?.();
    } catch (e) {
      saveError.set((e as Error).message || tr("保存失败", "Failed to save"));
    } finally {
      saving.set(false);
    }
  }

  return (
    <If when={seed()}>
      <View
        testID="memory-capture-sheet"
        macos={{ backdrop: { material: "popover", blending: "withinWindow" } }}
        style={{
          ...appear(),
          gap: 11,
          paddingHorizontal: 15,
          paddingVertical: 13,
          borderRadius: radii.sheet,
          borderWidth: 1,
          borderColor: t().border,
          backgroundColor: dark() ? t().raised + "f2" : t().raised + "fa",
          boxShadow: t().floatShadow,
        }}
      >
        <View style={{ ...row, gap: 8, alignItems: "center" }}>
          <Icon name="layers" size={14} color={t().primary} />
          <Text style={{ ...text(13, 580, t().ink), flex: 1 }}>
            {seed()?.source === "correction"
              ? tr("要把这条记成规则吗？", "Save this correction as a rule?")
              : tr("记住这条", "Remember this")}
          </Text>
          <IconButton
            id="memory-capture-close"
            icon="x"
            size={13}
            label={tr("取消", "Cancel")}
            action={() => c.closeMemoryCapture(true)}
          />
        </View>

        <Textarea
          size="md"
          testID="memory-capture-input"
          accessibilityLabel={tr("要记住的内容", "Content to remember")}
          value={body()}
          style={{ minHeight: 64 }}
          autoCorrect={false}
          placeholder={tr("写下希望执行者记住的规则或事实…", "Write a rule or fact to remember…")}
          onChange={(e) => body.set(e.value)}
        />

        <View style={{ ...row, gap: 14, flexWrap: "wrap", alignItems: "center" }}>
          <View style={{ ...row, gap: 7, alignItems: "center" }}>
            <Text style={muted(12, 480)}>{tr("存到", "Save to")}</Text>
            <If
              when={activeWorkspace()}
              else={
                <View
                  style={{
                    paddingHorizontal: 9,
                    paddingVertical: 4,
                    borderRadius: radii.button,
                    backgroundColor: t().fill,
                    borderWidth: 1,
                    borderColor: t().line,
                  }}
                >
                  <Text style={text(12, 500, t().ink)}>
                    {tr("个人（所有工作区）", "Personal (all workspaces)")}
                  </Text>
                </View>
              }
            >
              {(ws) => (
                <ToggleGroup
                  size="sm"
                  variant="outline"
                  value={[scope()]}
                  onChange={(e) => {
                    const picked = e.value[0];
                    if (picked === "personal" || picked === "workspace") {
                      scope.set(picked);
                    }
                  }}
                >
                  <ToggleGroupItem value="workspace" testID="capture-scope-workspace">
                    <Text>{ws().name || tr("本工作区", "Workspace")}</Text>
                  </ToggleGroupItem>
                  <ToggleGroupItem value="personal" testID="capture-scope-personal">
                    <Text>{tr("个人", "Personal")}</Text>
                  </ToggleGroupItem>
                </ToggleGroup>
              )}
            </If>
          </View>

          <View style={{ ...row, gap: 7, alignItems: "center" }}>
            <Text style={muted(12, 480)}>{tr("类型", "Type")}</Text>
            <ToggleGroup
              size="sm"
              variant="outline"
              value={[kind()]}
              onChange={(e) => {
                const picked = e.value[0];
                if (picked === "rule" || picked === "memory") {
                  kind.set(picked);
                }
              }}
            >
              <ToggleGroupItem value="rule" testID="capture-kind-rule">
                <Text>{tr("规则", "Rule")}</Text>
              </ToggleGroupItem>
              <ToggleGroupItem value="memory" testID="capture-kind-memory">
                <Text>{tr("记忆", "Memory")}</Text>
              </ToggleGroupItem>
            </ToggleGroup>
          </View>

          <If when={scope() === "workspace" && kind() === "rule" && Boolean(activeWorkspace())}>
            <View style={{ ...row, gap: 7, alignItems: "center" }}>
              <Text style={muted(12, 480)}>{tr("存储", "Storage")}</Text>
              <ToggleGroup
                size="sm"
                variant="outline"
                value={[storage()]}
                onChange={(e) => {
                  const picked = e.value[0];
                  if (picked === "local" || picked === "shared_agents_md") {
                    storage.set(picked);
                  }
                }}
              >
                <ToggleGroupItem value="local" testID="capture-storage-local">
                  <Text>{tr("仅自己", "Only me")}</Text>
                </ToggleGroupItem>
                <ToggleGroupItem value="shared_agents_md" testID="capture-storage-shared">
                  <Text>{tr("团队共享", "AGENTS.md")}</Text>
                </ToggleGroupItem>
              </ToggleGroup>
            </View>
          </If>
        </View>

        <If when={saveError()}>
          <View style={{ ...row, gap: 8, alignItems: "center", flexWrap: "wrap" }}>
            <Text style={{ ...text(12, 480, t().warning), flex: 1 }}>{saveError()}</Text>
            <If when={storage() === "shared_agents_md"}>
              <ActionButton
                variant="outline"
                size="xs"
                testID="capture-fallback-local"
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

        <View
          style={{
            ...row,
            gap: 8,
            alignItems: "center",
            justifyContent: "space-between",
            paddingTop: 4,
            borderTopWidth: 1,
            borderColor: t().line,
          }}
        >
          <Text style={muted(11.5)}>
            {kind() === "rule"
              ? storage() === "shared_agents_md" && scope() === "workspace"
                ? tr("始终生效，并写入仓库 AGENTS.md 托管区块", "Always applied · synced to AGENTS.md")
                : tr("始终生效于每一轮对话", "Always applied to every turn")
              : tr("按当前任务相关度自动想起", "Recalled automatically when relevant")}
          </Text>
          <View style={{ ...row, gap: 6 }}>
            <Quiet
              id="capture-cancel"
              label={tr("取消", "Cancel")}
              action={() => c.closeMemoryCapture(true)}
            />
            <Quiet
              id="capture-save"
              primary
              disabled={!body().trim() || saving()}
              label={saving() ? tr("保存中…", "Saving…") : tr("记住", "Save")}
              action={() => void save()}
            />
          </View>
        </View>
      </View>
    </If>
  );
}

/**
 * §5.2 Per-turn visibility chip next to the model line:
 * Shows `用到 N 条记忆` and opens an inline disclosure listing every injected rule & memory,
 * with 1-click "本轮不用" (exclude next turn), "编辑", and "管理规则与记忆".
 */
export function MemoryUsageChip(p: { c: Client; turn: number; memoryIds: string[] }) {
  const { c } = p;
  const open = signal(false);
  const loaded = signal<MemoryItem[]>(v2CachedMemoryItems() ?? []);

  const resolved = computed(() => {
    const byId = new Map<string, MemoryItem>();
    for (const item of loaded() ?? []) byId.set(item.id, item);
    for (const item of v2CachedMemoryItems() ?? []) byId.set(item.id, item);
    return (p.memoryIds ?? []).map((id) => byId.get(id)).filter((x): x is MemoryItem => Boolean(x));
  });

  function toggle() {
    const next = !open();
    open.set(next);
    if (next && resolved().length < p.memoryIds.length) {
      void v2MemoryList({})
        .then((res) => {
          if (Array.isArray(res?.items)) loaded.set(res.items);
        })
        .catch(() => {});
    }
  }

  return (
    <If when={p.memoryIds.length > 0}>
      <View style={{ gap: 6 }}>
        <ActionButton
          variant="ghost"
          size="xs"
          testID={"turn-memory-chip-" + p.turn}
          accessibilityLabel={tr(
            `用到 ${p.memoryIds.length} 条记忆`,
            `Used ${p.memoryIds.length} memories`,
          )}
          onPress={toggle}
          style={[
            actionLayout.row,
            {
              ...row,
              gap: 5,
              paddingHorizontal: 8,
              height: 23,
              borderRadius: radii.round,
              backgroundColor: open() ? t().faint : "transparent",
              ...motion(110, "backgroundColor"),
            },
          ]}
        >
          <View
            style={{
              width: 5,
              height: 5,
              borderRadius: radii.round,
              backgroundColor: t().primary,
            }}
          />
          <Text style={text(11.5, 500, open() ? t().ink : t().muted)}>
            {tr(
              `用到 ${p.memoryIds.length} 条记忆`,
              p.memoryIds.length === 1 ? "Used 1 memory" : `Used ${p.memoryIds.length} memories`,
            )}
          </Text>
          <Icon
            name={open() ? "chevron_down" : "chevron_right"}
            size={11}
            color={open() ? t().ink : t().muted}
          />
        </ActionButton>

        <If when={open()}>
          <View
            testID={"turn-memory-popover-" + p.turn}
            style={{
              gap: 4,
              paddingHorizontal: 13,
              paddingVertical: 10,
              borderRadius: radii.field,
              borderWidth: 1,
              borderColor: t().line,
              backgroundColor: t().fill,
            }}
          >
            <View style={{ ...row, gap: 8, alignItems: "center", paddingBottom: 4 }}>
              <Text style={{ ...muted(11.5, 540), flex: 1 }}>
                {tr("本轮生效的规则与记忆", "Rules & memories applied to this turn")}
              </Text>
              <ActionButton
                variant="ghost"
                size="xs"
                testID={"turn-memory-manage-" + p.turn}
                onPress={() => c.openMemoryItem()}
              >
                <Text style={text(11.5, 500, t().primary)}>
                  {tr("管理全部", "Manage all")}
                </Text>
              </ActionButton>
            </View>

            <If
              when={resolved().length > 0}
              else={
                <Text style={{ ...muted(12), paddingVertical: 4 }}>
                  {tr(
                    `已注入 ${p.memoryIds.length} 条记录（部分条目可能已归档或正在同步）`,
                    `${p.memoryIds.length} item(s) applied`,
                  )}
                </Text>
              }
            >
              <Each of={resolved()} key={(m) => m.id}>
                {(item) => {
                  const key = () => "mem:" + item().id;
                  const isExcluded = () => c.excluded().includes(key());
                  return (
                    <View
                      testID={"turn-memory-item-" + item().id}
                      style={{
                        ...row,
                        gap: 10,
                        paddingVertical: 7,
                        borderTopWidth: 1,
                        borderColor: t().line,
                        alignItems: "center",
                      }}
                    >
                      <MemoryKindDot kind={item().kind} muted={isExcluded()} />
                      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                        <Text
                          style={{
                            ...text(12.5, 470, isExcluded() ? t().muted : t().ink),
                            numberOfLines: 2,
                          }}
                        >
                          {item().content_md}
                        </Text>
                        <Text style={muted(11)}>
                          {item().scope === "personal"
                            ? tr("个人", "Personal")
                            : tr("工作区", "Workspace")}
                          {" · "}
                          {item().kind === "rule"
                            ? tr("规则", "Rule")
                            : tr("记忆", "Memory")}
                        </Text>
                      </View>
                      <ActionButton
                        variant={isExcluded() ? "secondary" : "ghost"}
                        size="xs"
                        testID={"turn-memory-exclude-" + item().id}
                        onPress={() => c.exclude(key())}
                      >
                        <Text style={text(11.5, 480, isExcluded() ? t().ink : t().muted)}>
                          {isExcluded()
                            ? tr("下轮已排除", "Excluded")
                            : tr("本轮不用", "Exclude")}
                        </Text>
                      </ActionButton>
                      <IconButton
                        id={"turn-memory-edit-" + item().id}
                        icon="chevron_right"
                        size={12}
                        label={tr("编辑", "Edit")}
                        action={() => c.openMemoryItem(item().id)}
                      />
                    </View>
                  );
                }}
              </Each>
            </If>
          </View>
        </If>
      </View>
    </If>
  );
}

/**
 * §5.1.3 & §5.2 Agent-proposed memory strip displayed below a completed turn or in Pending Review.
 * Strictly requires 1 explicit click to accept — NEVER active until clicked (D2).
 */
export function MemorySuggestionBar(p: {
  c: Client;
  item: MemoryItem;
  activeItems: MemoryItem[];
  onEdit?: (item: MemoryItem) => void;
  onResolved?: () => void;
}) {
  const { c } = p;
  const busy = signal(false);
  const conflict = computed(() =>
    findConflictingMemory(
      p.item.content_md,
      p.activeItems,
      p.item.scope,
      p.item.workspace_id,
    ),
  );

  const originText = computed(() => {
    const kindLabel =
      p.item.kind === "rule" ? tr("提议规则", "Suggested rule") : tr("提议记忆", "Suggested memory");
    if (p.item.source.kind === "agent_suggested" && p.item.source.agent_id && p.item.source.agent_id !== "mcp") {
      return `${nameOf(p.item.source.agent_id)} · ${kindLabel}`;
    }
    return kindLabel;
  });

  async function resolve(accept: boolean, scopeOverride?: Scope) {
    if (busy()) return;
    busy.set(true);
    try {
      const targetScope = scopeOverride ?? p.item.scope;
      const ws =
        targetScope === "workspace"
          ? p.item.workspace_id ??
            v2WorkspaceForPath(c.cwd())?.id ??
            v2ActiveWorkspaceId() ??
            undefined
          : undefined;
      await v2MemoryResolveSuggestion({
        id: p.item.id,
        accept,
        scope: targetScope,
        workspace_id: ws,
        replace_memory_id: accept && conflict() ? conflict()!.id : undefined,
      });
      if (accept) {
        c.notifyMemorySaved(
          conflict()
            ? tr("已替换原有条目并生效", "Replaced conflicting item")
            : targetScope === "personal"
              ? tr("已存为个人记忆", "Saved to Personal")
              : tr("已存为工作区记忆", "Saved to Workspace"),
        );
      }
      p.onResolved?.();
    } finally {
      busy.set(false);
    }
  }

  return (
    <View
      testID={"memory-suggestion-" + p.item.id}
      style={{
        flexDirection: "row",
        borderRadius: radii.field,
        borderWidth: 1,
        borderColor: t().line,
        backgroundColor: t().fill,
        overflow: "hidden",
      }}
    >
      <View
        style={{
          width: 3,
          backgroundColor: conflict() ? t().warning : t().primary,
          flexShrink: 0,
        }}
      />
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 13, paddingVertical: 11, gap: 8 }}>
        <View style={{ ...row, gap: 8, alignItems: "flex-start" }}>
          <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
            <Text style={{ ...text(13.5, 500, t().ink), lineHeight: 20 }}>
              {p.item.content_md}
            </Text>
            <Text style={muted(11.5)}>{originText()}</Text>
          </View>
          <IconButton
            id={"suggestion-dismiss-" + p.item.id}
            icon="x"
            size={13}
            label={tr("忽略", "Dismiss")}
            action={() => void resolve(false)}
          />
        </View>

        <If when={conflict()}>
          {(existing) => (
            <View style={{ ...row, gap: 6, alignItems: "center" }}>
              <Icon name="circle_alert" size={12} color={t().warning} />
              <Text style={{ ...text(12, 480, t().warning), flex: 1, numberOfLines: 2 }}>
                {tr("将替换已有条目：", "Will replace: ")}
                {existing().content_md}
              </Text>
            </View>
          )}
        </If>

        <View style={{ ...row, gap: 8, flexWrap: "wrap", alignItems: "center", paddingTop: 2 }}>
          <ActionButton
            variant="default"
            size="xs"
            testID={"suggestion-accept-ws-" + p.item.id}
            disabled={busy()}
            onPress={() => void resolve(true, "workspace")}
            style={[
              actionLayout.square,
              {
                height: 28,
                paddingHorizontal: 12,
                borderRadius: radii.round,
                backgroundColor: t().ink,
              },
            ]}
          >
            <Text style={text(12, 520, t().paper)}>
              {conflict()
                ? tr("采纳并替换", "Accept & Replace")
                : p.item.kind === "rule"
                  ? tr("存为工作区规则", "Save as workspace rule")
                  : tr("存为工作区记忆", "Save to workspace")}
            </Text>
          </ActionButton>
          <ActionButton
            variant="outline"
            size="xs"
            testID={"suggestion-accept-personal-" + p.item.id}
            disabled={busy()}
            onPress={() => void resolve(true, "personal")}
            style={[
              actionLayout.square,
              { height: 28, paddingHorizontal: 10, borderRadius: radii.round },
            ]}
          >
            <Text style={text(12, 460, t().ink)}>{tr("存为个人", "Save to personal")}</Text>
          </ActionButton>
          <ActionButton
            variant="ghost"
            size="xs"
            testID={"suggestion-edit-" + p.item.id}
            disabled={busy()}
            onPress={() => {
              if (p.onEdit) p.onEdit(p.item);
              else c.openMemoryItem(p.item.id);
            }}
          >
            <Text style={text(12, 450, t().muted)}>{tr("先编辑", "Edit first")}</Text>
          </ActionButton>
        </View>
      </View>
    </View>
  );
}
