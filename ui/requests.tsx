import {
  Button as ActionButton,
  Card,
} from "nsh-longbridge";
import { View, Text, Scroll, signal, effect, computed, keymap, windowSize } from "nsh";
import type { AttentionItem } from "./generated/protocol.ts";
import { actionLayout, radii } from "./design";
import { RiskBadge, reveal } from "./surfaces";
import { AttentionDetail, attentionRiskTier, canAllowSimilar, kindAccentColor, kindLabel } from "./attentionCard";
import { Segments } from "./controls";
import { ThreadLedgerSummary } from "./threadLedger";
import { mergeGate } from "./mergeLogic.ts";
import { mergeTitle } from "./mergeVerification";
import { pendingLabel } from "./interaction";
import { type Client, jobDestination, jobName, states, letter } from "./client";
import { tr } from "./i18n/index.ts";
import {
  groupAttentionEntries,
  isActionableAttention,
  moveInboxCursor,
  sortActionableAttention,
  type InboxEntryGroup,
} from "./stores/inboxLogic.ts";
import {
  v2AttentionMarkRead,
  v2AttentionMarkSeen,
  v2AttentionResolve,
  v2Workspaces,
  v2ThreadUuidForSession,
} from "./v2Bridge";
import { menuTrigger, NavigationMenu } from "./navigationMenu";
import { Button, Empty, Icon, IconButton, column, row, theme as t, muted, text } from "./common";
import type { IconName } from "./icons";

type Props = { c: Client };

function formatShortAge(ms: number): string {
  const sec = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (sec < 60) return tr("刚刚", "now");
  if (sec < 3600) return `${Math.floor(sec / 60)}m`;
  if (sec < 86400) return `${Math.floor(sec / 3600)}h`;
  return `${Math.floor(sec / 86400)}d`;
}

/**
 * Global Application-Level Attention Bus Inbox.
 *
 * - Two unified lanes: `待我处理` (blocking items only — feeds sidebar & Dock badge)
 *   and `动态` (completion notifications & auto-handoff receipts with separate unread count).
 * - Aggregates across ALL workspaces with an explicit workspace filter.
 * - Zero v1 legacy empty sources (`coordination`, `rescues`, `reviews`, `pendingMemory`, `work.inbox`).
 */
export function Inbox(p: Props) {
  const { c } = p;
  const lane = c.inboxLane;
  const workspaceFilter = c.inboxWorkspace;
  const showHistory = c.inboxShowHistory;
  const groupBusy = signal(false);
  const groupTabId = signal<string>("");

  // Switch lane automatically ONLY when an external navigation (e.g. macOS notification press
  // or inline "Open in Inbox") targets a new item id — never bounce manual tab clicks.
  let lastAutoNavigatedKey = "";
  effect(() => {
    const requested = c.inboxKey();
    if (!requested || requested === lastAutoNavigatedKey) return;
    const match = c.attentionItems().find((i) => i.id === requested);
    if (match) {
      lastAutoNavigatedKey = requested;
      const targetLane = match.blocking ? "actionable" : "activity";
      if (lane() !== targetLane) {
        queueMicrotask(() => {
          if (c.inboxKey() === requested && lane() !== targetLane) lane.set(targetLane);
        });
      }
    }
  });

  const scopedItems = computed<AttentionItem[]>(() => {
    const ws = workspaceFilter();
    const all = c.attentionItems();
    return ws === "__all__" ? all : all.filter((i) => i.workspace_id === ws);
  });

  const actionableList = computed<AttentionItem[]>(() =>
    sortActionableAttention(
      scopedItems().filter((i) =>
        i.blocking && (showHistory() ? true : isActionableAttention(i)),
      ),
    ),
  );

  const activityList = computed<AttentionItem[]>(() =>
    scopedItems().filter((i) => !i.blocking),
  );

  const actionableBadge = computed(() =>
    scopedItems().filter((i) => i.blocking && (i.status === "pending" || i.status === "needs_redo"))
      .length,
  );
  const activityUnread = computed(() =>
    activityList().filter((i) => i.read_at == null).length,
  );

  const entries = computed<InboxEntryGroup[]>(() =>
    lane() === "actionable"
      ? groupAttentionEntries(actionableList())
      : activityList().map((item) => ({
          key: item.id,
          primary: item,
          items: [item],
          isPermissionGroup: false,
        })),
  );

  const selectedKey = computed(() => {
    const list = entries();
    const req = c.inboxKey();
    if (req) {
      const exact = list.find(
        (g) => g.key === req || g.items.some((item) => item.id === req),
      );
      if (exact) return exact.key;
    }
    return list[0]?.key ?? "";
  });

  const activeGroup = computed<InboxEntryGroup | null>(
    () => entries().find((g) => g.key === selectedKey()) ?? null,
  );

  function selectEntry(key: string) {
    if (!key) return;
    lastAutoNavigatedKey = key;
    c.inboxResult.set("");
    c.inboxKey.set(key);
    const grp = entries().find((g) => g.key === key);
    if (grp && lane() === "actionable") {
      const unseenIds = grp.items
        .filter((it) => it.blocking && it.seen_at == null)
        .map((it) => it.id);
      if (unseenIds.length > 0) {
        void v2AttentionMarkSeen(unseenIds).catch(() => {});
      }
    }
  }

  function stepCursor(dir: "next" | "prev") {
    const keys = entries().map((e) => e.key);
    const next = moveInboxCursor(keys, selectedKey() || null, dir);
    if (next) selectEntry(next);
  }

  async function resolveActiveShortcut(action: "allow" | "allow_similar" | "deny") {
    const grp = activeGroup();
    if (!grp || lane() !== "actionable") return;
    const target =
      grp.items.find((it) => it.id === groupTabId()) ?? grp.primary;
    // Merge gates require an explicit option and a separate force confirmation.
    if (mergeGate(target)) return;
    if (action === "allow_similar" && !canAllowSimilar(target)) return;
    if (
      target.kind !== "permission" &&
      target.kind !== "human_gate" &&
      target.kind !== "mcp_tool_approval"
    ) {
      return;
    }
    if (
      target.status !== "pending" &&
      target.status !== "asking" &&
      target.status !== "needs_redo"
    ) {
      return;
    }
    try {
      const res = await v2AttentionResolve({
        item_id: target.id,
        expected_version: target.version,
        action,
      });
      if (!res.conflict) {
        c.inboxResult.set(
          action === "allow"
            ? tr(`已允许 · ${target.title}`, `Allowed · ${target.title}`)
            : action === "allow_similar"
              ? tr(`已同类放行 · ${target.title}`, `Allowed similar · ${target.title}`)
              : tr(`已拒绝 · ${target.title}`, `Denied · ${target.title}`),
        );
      }
    } catch {
      // Detail view surfaces detailed errors.
    }
  }

  async function resolveWholeGroup(grp: InboxEntryGroup, action: "allow" | "deny") {
    if (groupBusy()) return;
    groupBusy.set(true);
    try {
      let resolved = 0;
      for (const item of grp.items) {
        if (mergeGate(item)) continue;
        if (
          item.status !== "pending" &&
          item.status !== "asking" &&
          item.status !== "needs_redo"
        ) {
          continue;
        }
        const res = await v2AttentionResolve({
          item_id: item.id,
          expected_version: item.version,
          action,
        });
        if (!res.conflict) resolved += 1;
      }
      if (resolved > 0) {
        c.inboxResult.set(
          action === "allow"
            ? tr(`已允许本组 ${resolved} 项权限请求`, `Allowed ${resolved} requests in group`)
            : tr(`已拒绝本组 ${resolved} 项权限请求`, `Denied ${resolved} requests in group`),
        );
      }
    } finally {
      groupBusy.set(false);
    }
  }

  effect(() => {
    if (c.page() !== "inbox" || c.launcher()) return;
    return keymap.bind(
      {
        j: () => stepCursor("next"),
        down: () => stepCursor("next"),
        k: () => stepCursor("prev"),
        up: () => stepCursor("prev"),
        "mod+enter": () => void resolveActiveShortcut("allow"),
        "mod+shift+enter": () => void resolveActiveShortcut("allow_similar"),
        r: () => void resolveActiveShortcut("deny"),
        escape: () => c.inboxResult.set(""),
      },
      { when: "notEditing" },
    );
  });

  const wide = () => windowSize().width - (c.visibleSide() ? 244 : 0) >= 786;
  const inboxSpaces = menuTrigger();

  const workspaceMenuItems = computed(() => {
    const items = c.attentionItems();
    const inLane = (i: AttentionItem) =>
      lane() === "actionable"
        ? i.blocking && (showHistory() ? true : isActionableAttention(i))
        : !i.blocking;
    const seen = new Map<string, string>();
    for (const w of v2Workspaces()) seen.set(w.id, w.name);
    for (const it of items) {
      if (it.workspace_id && !seen.has(it.workspace_id)) {
        seen.set(it.workspace_id, it.workspace_name || it.workspace_id);
      }
    }
    const total = items.filter(inLane).length;
    return [
      {
        id: "inbox-ws-all",
        label: tr("全部工作空间", "All Workspaces"),
        icon: "layers" as IconName,
        selected: workspaceFilter() === "__all__",
        hint: total ? String(total) : undefined,
        action: () => workspaceFilter.set("__all__"),
      },
      ...[...seen.entries()].map(([id, name]) => {
        const count = items.filter((i) => i.workspace_id === id && inLane(i)).length;
        return {
          id: "inbox-ws-" + id,
          label: name,
          icon: "folder" as IconName,
          selected: workspaceFilter() === id,
          hint: count ? String(count) : undefined,
          action: () => workspaceFilter.set(id),
        };
      }),
    ];
  });

  const workspaceLabel = () => {
    const cur = workspaceFilter();
    if (cur === "__all__") return tr("全部工作空间", "All Workspaces");
    return workspaceMenuItems().find((i) => i.id === "inbox-ws-" + cur)?.label || cur;
  };

  const unreadInScope = computed(() =>
    activityList().filter((i) => i.read_at == null),
  );

  function ReceiptBanner() {
    const appear = reveal(140, 3);
    return (
      <View
        style={{
          ...row,
          ...appear(),
          paddingHorizontal: 20,
          paddingVertical: 6,
          gap: 8,
          borderBottomWidth: 1,
          borderColor: t().line,
        }}
      >
        <Icon name="check" size={14} color={t().success} />
        <Text style={{ ...muted(13), flex: 1, numberOfLines: 1 }}>{c.inboxResult()}</Text>
        <IconButton
          label={tr("关闭处理结果", "Dismiss receipt")}
          icon="x"
          action={() => c.inboxResult.set("")}
        />
      </View>
    );
  }

  const actionableTabLabel = () =>
    actionableBadge() > 0
      ? tr(`待我处理 · ${actionableBadge()}`, `Action Needed · ${actionableBadge()}`)
      : tr("待我处理", "Action Needed");
  const activityTabLabel = () =>
    activityUnread() > 0
      ? tr(`动态 · ${activityUnread()}`, `Activity · ${activityUnread()}`)
      : tr("动态", "Activity");

  return (
    <View testID="inbox-root" style={{ flex: 1, minHeight: 0 }}>
      {/* Self-Contained Single-Row Inbox Toolbar (Lane Switcher + Workspace Scope + History/Mark Read) */}
      <View
        style={{
          ...row,
          gap: 10,
          paddingHorizontal: 16,
          paddingVertical: 9,
          borderBottomWidth: 1,
          borderColor: t().line,
          backgroundColor: t().paper,
          alignItems: "center",
          flexWrap: "wrap",
        }}
      >
        <View style={{ width: wide() ? 276 : 220, flexShrink: 0 }}>
          <Segments
            id="inbox-lane-tabs"
            label={tr("收件箱分栏", "Inbox lanes")}
            tabs
            compact
            selected={lane() === "actionable" ? 0 : 1}
            testId={(i) => (i === 0 ? "inbox-tab-actionable" : "inbox-tab-activity")}
            options={[actionableTabLabel(), activityTabLabel()]}
            change={(i) => {
              lane.set(i === 0 ? "actionable" : "activity");
              lastAutoNavigatedKey = "";
              c.inboxKey.set("");
              c.inboxResult.set("");
            }}
          />
        </View>
        <View style={{ width: 1, height: 14, backgroundColor: t().line }} />
        <View ref={inboxSpaces.ref}>
          <ActionButton
            variant="ghost"
            size="sm"
            testID="inbox-workspace-filter"
            onPress={inboxSpaces.toggle}
            expanded={inboxSpaces.open()}
            accessibilityLabel={tr("按工作空间筛选", "Filter by workspace")}
            style={[
              actionLayout.row,
              {
                ...row,
                height: 28,
                paddingHorizontal: 8,
                gap: 6,
                borderRadius: radii.field,
                backgroundColor:
                  workspaceFilter() !== "__all__"
                    ? t().faint
                    : inboxSpaces.open()
                      ? t().hover
                      : "transparent",
              },
            ]}
          >
            <Icon
              name="layers"
              size={13}
              color={workspaceFilter() !== "__all__" ? t().primary : t().muted}
            />
            <Text
              style={{
                ...text(12.5, 500, workspaceFilter() !== "__all__" ? t().primary : t().copy),
                maxWidth: 168,
                numberOfLines: 1,
              }}
            >
              {workspaceLabel()}
            </Text>
            <Icon
              name="chevron_down"
              size={11}
              color={workspaceFilter() !== "__all__" ? t().primary : t().muted}
            />
          </ActionButton>
        </View>
        <If when={inboxSpaces.open()}>
          <NavigationMenu
            trigger={inboxSpaces}
            width={224}
            title={tr("工作空间范围", "Workspace Scope")}
            items={workspaceMenuItems()}
          />
        </If>
        <View style={{ flex: 1 }} />
        <If when={lane() === "actionable"}>
          <ActionButton
            variant="ghost"
            size="sm"
            testID="inbox-toggle-history"
            onPress={() => showHistory.update((v) => !v)}
            accessibilityLabel={
              showHistory()
                ? tr("仅显示待处理", "Show open items only")
                : tr("显示已处理历史", "Include resolved history")
            }
            style={[
              actionLayout.row,
              {
                ...row,
                height: 28,
                paddingHorizontal: 8,
                gap: 5,
                borderRadius: radii.field,
                backgroundColor: showHistory() ? t().faint : "transparent",
              },
            ]}
          >
            <Icon name="clock_3" size={13} color={showHistory() ? t().primary : t().muted} />
            <Text style={text(12.5, 500, showHistory() ? t().primary : t().muted)}>
              {showHistory() ? tr("含已处理", "History On") : tr("含已处理", "History")}
            </Text>
          </ActionButton>
        </If>
        <If when={lane() === "activity" && unreadInScope().length > 0}>
          <ActionButton
            variant="ghost"
            size="sm"
            testID="inbox-mark-all-read"
            onPress={() =>
              void v2AttentionMarkRead(unreadInScope().map((i) => i.id)).catch(() => {})
            }
            accessibilityLabel={tr("全部标为已读", "Mark all as read")}
            style={[actionLayout.row, { ...row, height: 28, paddingHorizontal: 8, gap: 5, borderRadius: radii.field }]}
          >
            <Icon name="check" size={13} color={t().muted} />
            <Text style={muted(12.5, 500)}>{tr("全部已读", "Mark all read")}</Text>
          </ActionButton>
        </If>
      </View>

      <If when={c.inboxResult()}>
        <ReceiptBanner />
      </If>

      {/* Single Serene Inbox Zero Canvas when empty — NEVER twin empty icons side-by-side! */}
      <If
        when={entries().length > 0}
        else={
          <View style={{ flex: 1, minHeight: 0, alignItems: "center", justifyContent: "center", padding: 32 }}>
            <View style={{ maxWidth: 420, alignItems: "center", gap: 12 }}>
              <Empty
                title={
                  lane() === "actionable"
                    ? tr("全部处理完毕", "All caught up")
                    : tr("暂无运行动态", "No activity yet")
                }
                icon="inbox"
                detail={
                  lane() === "actionable"
                    ? tr(
                        "并行会话中的权限确认、执行者提问、工作流审批和接力确认都会汇总到这里，无需来回切换会话。",
                        "Permissions, agent questions, workflow gates, and failover offers from all parallel sessions appear here.",
                      )
                    : tr(
                        "会话完成后的结构化结果摘要和自动接力回执会展示在这里。",
                        "Structured model summaries of finished runs and automatic handoff receipts appear here.",
                      )
                }
              />
              <If when={lane() === "actionable" && activityList().length > 0}>
                <ActionButton
                  variant="ghost"
                  size="sm"
                  testID="inbox-zero-fleet-pulse"
                  onPress={() => {
                    lane.set("activity");
                    lastAutoNavigatedKey = "";
                    c.inboxKey.set("");
                  }}
                  style={[
                    actionLayout.row,
                    {
                      ...row,
                      gap: 8,
                      height: 32,
                      paddingHorizontal: 12,
                      borderRadius: radii.round,
                      borderWidth: 1,
                      borderColor: t().line,
                      backgroundColor: t().raised,
                    },
                  ]}
                  hoverStyle={{ backgroundColor: t().hover }}
                >
                  <View style={{ width: 6, height: 6, borderRadius: radii.round, backgroundColor: t().success }} />
                  <Text style={text(12, 500, t().copy)}>
                    {tr(
                      `舰队动态：${activityList().length} 条摘要${activityUnread() > 0 ? ` · ${activityUnread()} 条未读` : ""}`,
                      `Fleet Pulse: ${activityList().length} update(s)${activityUnread() > 0 ? ` · ${activityUnread()} unread` : ""}`,
                    )}
                  </Text>
                  <Text style={text(12, 560, t().primary)}>{tr("查看 →", "View →")}</Text>
                </ActionButton>
              </If>
              <If when={lane() === "actionable" && !showHistory()}>
                <ActionButton
                  variant="ghost"
                  size="sm"
                  onPress={() => showHistory.set(true)}
                >
                  <Text style={text(12.5, 500, t().primary)}>
                    {tr("查看历史已处理记录", "View resolved history")}
                  </Text>
                </ActionButton>
              </If>
            </View>
          </View>
        }
      >
      <View style={{ flex: 1, minHeight: 0, flexDirection: wide() ? "row" : "column" }}>
        {/* Left Master List Pane — serene full-height source list with single hairline divider */}
        <View
          style={{
            width: wide() ? 320 : "100%",
            maxHeight: wide() ? "100%" : 228,
            borderRightWidth: wide() ? 1 : 0,
            borderBottomWidth: wide() ? 0 : 1,
            borderColor: t().line,
            flexDirection: "column",
          }}
        >
          <Scroll style={{ flex: 1 }} contentStyle={{ paddingHorizontal: 8, paddingVertical: 8, gap: 2 }}>
            <Each of={entries()} key={(e) => e.key}>
                {(entry) => {
                  const isSel = () => selectedKey() === entry().key;
                  const head = () => entry().primary;
                  const unread = () =>
                    head().blocking ? head().seen_at == null : head().read_at == null;
                  const waitingTag = () => {
                    const it = head();
                    if (!it.blocking || !isActionableAttention(it)) return formatShortAge(it.updated_at);
                    const age = formatShortAge(it.created_at);
                    return age === tr("刚刚", "now") ? age : tr(`等了 ${age}`, `wait ${age}`);
                  };
                  const askingNow = () =>
                    head().messages.some((m) => m.status === "running" || m.status === "queued");
                  const rowTitle = () => {
                    const it = head();
                    if (it.kind === "run_interrupted") return it.original_input || it.thread_title || kindLabel(it.kind);
                    if (!it.blocking && it.summary_state === "ready" && it.summary?.headline) {
                      return it.summary.headline;
                    }
                    if (!it.blocking && it.summary_state === "failed") {
                      return tr(
                        `摘要生成失败 · ${it.thread_title}`,
                        `Summary failed · ${it.thread_title}`,
                      );
                    }
                    return mergeGate(it) ? mergeTitle() : it.title;
                  };
                  const statusNote = () => {
                    const it = head();
                    if (entry().items.length > 1) {
                      return tr(`${entry().items.length} 项权限待决定`, `${entry().items.length} permissions`);
                    }
                    if (askingNow()) return tr("追问中", "Asking");
                    if (it.status === "needs_redo") return tr("需重新确认", "Needs redo");
                    if (it.status === "expired") return tr("已过期", "Expired");
                    if (it.status === "resolved") return tr("已处理", "Resolved");
                    if (!it.blocking && it.summary_state === "failed") return tr("摘要失败", "Summary failed");
                    if (!it.blocking && it.summary_state === "summarizing") return tr("生成摘要中", "Summarizing");
                    const askCount = it.messages.length;
                    return askCount > 0
                      ? `${kindLabel(it.kind)} · ${tr(`${askCount} 条追问`, `${askCount} Q&A`)}`
                      : kindLabel(it.kind);
                  };
                  return (
                    <ActionButton
                      variant="ghost"
                      size="sm"
                      testID={"inbox-row-" + entry().key}
                      selected={isSel()}
                      onPress={() => {
                        groupTabId.set("");
                        selectEntry(entry().key);
                      }}
                      style={[
                        actionLayout.stack,
                        {
                          paddingHorizontal: 10,
                          paddingVertical: 9,
                          borderRadius: radii.field,
                          borderWidth: 1,
                          borderColor: isSel() ? t().line : "transparent",
                          backgroundColor: isSel() ? t().selected : "transparent",
                        },
                      ]}
                    >
                      <View style={{ ...row, gap: 10, width: "100%", alignItems: "flex-start" }}>
                        <View style={{ width: 18, alignItems: "center", paddingTop: 2 }}>
                          <Icon
                            name={head().agent_id || "inbox"}
                            size={15}
                            color={isSel() ? t().ink : t().copy}
                          />
                        </View>
                        <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
                          <View style={{ ...row, gap: 6, width: "100%", alignItems: "center" }}>
                            <Text style={{ ...muted(11.5, 400), flex: 1, numberOfLines: 1 }}>
                              {`${head().workspace_name} · ${head().thread_title}`}
                            </Text>
                            <Text style={muted(11, 400)}>{waitingTag()}</Text>
                            <If when={unread()}>
                              <View
                                accessibilityLabel={tr("未读", "Unread")}
                                style={{
                                  width: 6,
                                  height: 6,
                                  borderRadius: radii.round,
                                  backgroundColor: t().primary,
                                }}
                              />
                            </If>
                          </View>
                          <Text
                            style={{
                              ...text(13, unread() || isSel() ? 600 : 400),
                              lineHeight: 18,
                              numberOfLines: 2,
                            }}
                          >
                            {rowTitle()}
                          </Text>
                          <ThreadLedgerSummary c={c} threadId={head().thread_id} id={"inbox-ledger-" + entry().key} compact />
                          <View style={{ ...row, gap: 6, alignItems: "center", paddingTop: 1 }}>
                            <If
                              when={head().blocking}
                              else={
                                <View
                                  style={{
                                    width: 6,
                                    height: 6,
                                    borderRadius: radii.round,
                                    backgroundColor: kindAccentColor(head()),
                                  }}
                                />
                              }
                            >
                              <RiskBadge
                                level={attentionRiskTier(head()).level}
                                label={attentionRiskTier(head()).label}
                                icon={attentionRiskTier(head()).icon}
                              />
                            </If>
                            <Text style={{ ...muted(11.5, 400), numberOfLines: 1, flex: 1 }}>
                              {statusNote()}
                            </Text>
                          </View>
                        </View>
                      </View>
                    </ActionButton>
                  );
                }}
              </Each>
          </Scroll>
        </View>

        {/* Right Detail Pane */}
        <View style={{ flex: 1, minWidth: 0, minHeight: 0, flexDirection: "column" }}>
          <If
            when={activeGroup()}
            else={
              <Empty
                title={
                  lane() === "actionable"
                    ? tr("没有待处理的请求", "No pending requests")
                    : tr("暂无运行动态", "No activity yet")
                }
                icon="inbox"
                detail={
                  lane() === "actionable"
                    ? tr(
                        "并行会话中的权限确认、执行者提问、工作流审批和接力确认都会汇总到这里，你可以直接处理而不必切换会话。",
                        "Permissions, agent questions, workflow gates, and failover offers from all parallel sessions appear here.",
                      )
                    : tr(
                        "会话完成后的结构化结果摘要和自动接力回执会展示在这里。",
                        "Structured model summaries of finished runs and automatic handoff receipts appear here.",
                      )
                }
              />
            }
          >
            {(grp) => {
              const activeItem = () =>
                grp().items.find((it) => it.id === groupTabId()) ?? grp().items[0];
              return (
                <View style={{ flex: 1, minHeight: 0, flexDirection: "column" }}>
                  {/* Grouped Multi-Permission Bar — clean switcher tabs + secondary batch actions (1 primary CTA per viewport) */}
                  <If when={grp().items.length > 1}>
                    <View
                      style={{
                        borderBottomWidth: 1,
                        borderColor: t().line,
                        paddingHorizontal: wide() ? 32 : 16,
                        paddingVertical: 10,
                        backgroundColor: t().fill,
                      }}
                    >
                      <View style={{ width: "100%", maxWidth: 680, alignSelf: "center", gap: 8 }}>
                        <View style={{ ...row, gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                          <View
                            style={{
                              width: 6,
                              height: 6,
                              borderRadius: radii.round,
                              backgroundColor: t().warning,
                            }}
                          />
                          <Text style={{ ...text(12.5, 500, t().ink), flex: 1 }}>
                            {tr(
                              `同一次运行 · ${grp().items.length} 项待审批权限`,
                              `Same run · ${grp().items.length} pending permissions`,
                            )}
                          </Text>
                          <ActionButton
                            variant="outline"
                            size="xs"
                            testID="inbox-group-allow-all"
                            disabled={groupBusy()}
                            onPress={() => void resolveWholeGroup(grp(), "allow")}
                            style={{ backgroundColor: t().raised }}
                          >
                            {tr("全部允许", "Allow All")}
                          </ActionButton>
                          <ActionButton
                            variant="outline"
                            size="xs"
                            testID="inbox-group-deny-all"
                            disabled={groupBusy()}
                            onPress={() => void resolveWholeGroup(grp(), "deny")}
                            style={{ borderColor: t().danger + "55" }}
                          >
                            <Text style={text(12, 500, t().danger)}>
                              {tr("全部拒绝", "Deny All")}
                            </Text>
                          </ActionButton>
                        </View>
                        <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
                          <Each of={grp().items} key={(it) => it.id}>
                            {(it, idx) => {
                              const currentTab = () => activeItem()?.id === it().id;
                              return (
                                <ActionButton
                                  variant="ghost"
                                  size="xs"
                                  selected={currentTab()}
                                  testID={"inbox-group-tab-" + it().id}
                                  onPress={() => groupTabId.set(it().id)}
                                  style={[
                                    actionLayout.row,
                                    {
                                      ...row,
                                      gap: 6,
                                      paddingHorizontal: 10,
                                      height: 26,
                                      borderRadius: radii.field,
                                      borderWidth: 1,
                                      borderColor: currentTab() ? t().primary : t().line,
                                      backgroundColor: currentTab() ? t().raised : "transparent",
                                      maxWidth: 280,
                                    },
                                  ]}
                                >
                                  <Text
                                    style={{
                                      ...text(12, currentTab() ? 500 : 400, currentTab() ? t().ink : t().muted),
                                      numberOfLines: 1,
                                    }}
                                  >
                                    {`${idx() + 1}. ${it().title}`}
                                  </Text>
                                </ActionButton>
                              );
                            }}
                          </Each>
                        </View>
                      </View>
                    </View>
                  </If>

                  <Each of={activeItem() ? [activeItem()!] : []} key={(it) => it.id}>
                    {(it) => (
                      <AttentionDetail
                        c={c}
                        item={it()}
                        wide={wide()}
                        onResolved={(msg) => c.inboxResult.set(msg)}
                      />
                    )}
                  </Each>
                </View>
              );
            }}
          </If>
        </View>
      </View>
      </If>
    </View>
  );
}

export function Running(p: Props) {
  const { c } = p;
  function status(flow: number, paused?: boolean) {
    const d = c.data(),
      jobs = d.active.filter((j) => j.flow === flow);
    if (d.worker && jobs.some((j) => j.state === "running")) return tr("正在执行", "Running");
    if (
      jobs.some((j) => j.state === "waiting") ||
      d.work.inbox.some((q) => q.flow === flow) ||
      d.decisions.some((q) => q.flow === flow)
    )
      return tr("等待决定", "Waiting");
    if (paused || jobs.some((j) => j.state === "blocked")) return tr("已暂停", "Paused");
    return d.worker ? tr("排队中", "Queued") : tr("本地服务已停止", "Daemon stopped");
  }
  return (
    <If
      when={c.data().work.running.length || c.data().active.some((j) => !j.flow)}
      else={
        <Empty
          title={tr("没有运行中的任务", "No running tasks")}
          icon="activity"
          detail={tr(
            "执行、排队和等待回答的任务会出现在这里。",
            "Active, queued, and waiting runs appear here.",
          )}
        />
      }
    >
      <Scroll style={{ flex: 1 }} contentStyle={{ padding: 28 }}>
        <View style={{ ...column, gap: 10 }}>
          <Each of={c.data().work.running} key={(w) => w.flow}>
            {(w) => (
              <Card style={{ padding: 16, gap: 12, ...row }}>
                <Icon name="git_branch" color={t().primary} />
                <View style={{ flex: 1, gap: 4 }}>
                  <Text style={{ ...text(14, 550), numberOfLines: 1 }}>{w().title}</Text>
                  <Text style={muted()}>
                    {tr("工作流", "Workflow")} · {status(w().flow, w().paused)}
                  </Text>
                  <ThreadLedgerSummary c={c} threadId={v2ThreadUuidForSession(w().session)} id={"flow-ledger-" + w().flow} compact />
                </View>
                <If when={c.data().inbox.some((q) => q.flow === w().flow)}>
                  <Button
                    label={tr("去处理", "Review")}
                    action={() =>
                      c.openInbox({ turn: c.data().inbox.find((q) => q.flow === w().flow)?.turn })
                    }
                  />
                </If>
                <Button
                  label={tr("查看画布", "Canvas")}
                  action={() => {
                    c.switchTo(w().session);
                    c.openFlow(w().flow);
                  }}
                />
              </Card>
            )}
          </Each>
          <Each of={c.data().active.filter((j) => !j.flow)} key={(j) => j.turn}>
            {(j) => (
              <Card style={{ padding: 16, gap: 12, ...row }}>
                <Icon name={j().outcome === "check" ? "terminal" : j().harness} size={23} />
                <ActionButton
                  variant="ghost"
                  size="sm"
                  onPress={() => c.openJob(j())}
                  style={[actionLayout.stack, { gap: 4, flex: 1 }]}
                >
                  <Text style={{ ...text(14, 550), numberOfLines: 1 }}>
                    {c.data().sessions.find((s) => s.session === j().session)?.title}
                  </Text>
                  <If when={j().staged && j().preview}>
                    <Text style={{ ...muted(12), numberOfLines: 1 }}>{j().preview}</Text>
                  </If>
                  <Text style={muted()}>
                    {j().slot != null ? letter(j().slot!) + " · " : ""}
                    {jobName(j())}
                    {j().task ? " · #" + j().task : ""} ·{" "}
                    {!c.data().worker && j().state === "running"
                      ? tr("本地服务已停止", "Daemon stopped")
                      : j().state === "waiting"
                        ? pendingLabel(c.data().inbox, j().turn).state
                        : states[j().state]}
                  </Text>
                  <ThreadLedgerSummary c={c} threadId={v2ThreadUuidForSession(j().session)} id={"job-ledger-" + j().turn} compact />
                </ActionButton>
                <If
                  when={c.data().inbox.some((q) => q.turn === j().turn)}
                  else={
                    <Button
                      label={tr("查看", "Open") + jobDestination(j())}
                      action={() => c.openJob(j())}
                    />
                  }
                >
                  <Button
                    label={pendingLabel(c.data().inbox, j().turn).action}
                    primary
                    action={() => c.openInbox({ turn: j().turn })}
                  />
                </If>
                <If
                  when={j().staged && (j().state === "queued" || j().state === "blocked")}
                  else={
                    <Button
                      label={
                        j().state === "queued" || j().state === "blocked"
                          ? tr("取消", "Cancel")
                          : tr("停止", "Stop")
                      }
                      disabled={c.pending()}
                      action={() => void c.act("cancel", { id: j().turn })}
                    />
                  }
                >
                  <Button
                    label={tr("查看队列", "Queue")}
                    action={() => {
                      c.switchTo(j().session);
                      c.organizer.set("queue");
                    }}
                  />
                </If>
              </Card>
            )}
          </Each>
        </View>
      </Scroll>
    </If>
  );
}
