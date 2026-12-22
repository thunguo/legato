import { Button as ActionButton, Input, Kbd, Spinner } from "nsh-longbridge";
import { View, Text, signal, computed, effect, cleanup } from "nsh";
import type {
  IntentSuggestion,
  MemoryItem,
  QueuedThreadMessage,
  RollbackMode,
  RunActivityEvent,
} from "./generated/protocol.ts";
import { actionLayout, radii } from "./design";
import { Icon, IconButton, muted, row, text, theme as t } from "./common";
import { tr } from "./i18n/index.ts";
import { nameOf, type Client, type Turn } from "./client";
import {
  v2AutoSavedMemories,
  v2DismissAutoSavedMemory,
  v2EnsureThread,
  v2IntentAnalyze,
  v2MemoryDelete,
  v2QueuedMessagesForThread,
  v2RunActivitiesForRun,
  v2RunEscalateCompare,
  v2RunStart,
  v2SessionNumForThread,
  v2ThreadQueueDelete,
  v2ThreadQueueReorder,
  v2ThreadQueueUpdate,
  v2ThreadRollback,
  v2ThreadUuidForSession,
  v2WorkflowPlanFromPrompt,
} from "./v2Bridge";

/**
 * Calm, borderless collapsible `RunActivityEvent` stream (Zed / Codex / Claude style).
 * Collapses to a single quiet typographic status line when finished; zero heavy box chrome.
 */
export function LiveActivityStrip(p: { c: Client; runId: string; active: boolean }) {
  const { c } = p;
  const open = signal(false);

  const events = computed<RunActivityEvent[]>(() => {
    c.flowRevision();
    return p.runId ? v2RunActivitiesForRun(p.runId) : [];
  });

  const summaryLine = computed(() => {
    const list = events();
    if (!list.length) return "";
    let reads = 0;
    let writes = 0;
    let cmds = 0;
    let sandboxAuto = 0;
    for (const ev of list) {
      if (ev.kind === "file_changed") writes++;
      else if (ev.kind === "tool_finished" || ev.kind === "tool_started") {
        const l = ev.label.toLowerCase();
        if (l.includes("read") || l.includes("glob") || l.includes("grep") || l.includes("search")) {
          reads++;
        } else if (l.includes("bash") || l.includes("shell") || l.includes("run") || l.includes("test")) {
          cmds++;
        } else {
          writes++;
        }
      } else if (ev.kind === "sandbox_auto_allowed") {
        sandboxAuto++;
      }
    }
    const parts: string[] = [];
    if (reads > 0) parts.push(tr(`阅读 ${reads} 次`, `${reads} read(s)`));
    if (writes > 0) parts.push(tr(`编辑 ${writes} 处`, `${writes} edit(s)`));
    if (cmds > 0) parts.push(tr(`运行命令 ${cmds} 次`, `${cmds} command(s)`));
    if (sandboxAuto > 0) parts.push(tr(`沙盒自动放行 ${sandboxAuto}`, `${sandboxAuto} sandbox auto-allowed`));
    if (!parts.length) {
      const last = list[list.length - 1];
      return last ? last.label : "";
    }
    return parts.join(" · ");
  });

  const hasSandboxAuto = computed(() =>
    events().some((e) => e.kind === "sandbox_auto_allowed"),
  );

  return (
    <If when={events().length > 0}>
      <View testID={"live-activity-" + p.runId} style={{ gap: 6, paddingVertical: 2 }}>
        <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
          <If when={p.active} else={<Icon name="check" size={12.5} color={t().success} />}>
            <Spinner size="sm" />
          </If>
          <ActionButton
            variant="ghost"
            size="xs"
            testID={"live-activity-toggle-" + p.runId}
            onPress={() => open.update((v) => !v)}
            style={[actionLayout.row, { ...row, gap: 5, flex: 1, paddingHorizontal: 2 }]}
          >
            <Text style={{ ...muted(12, 500), flexShrink: 1, numberOfLines: 1 }}>
              {summaryLine()}
            </Text>
            <Icon name={open() ? "chevron_down" : "chevron_right"} size={11.5} color={t().muted} />
          </ActionButton>
          <If when={hasSandboxAuto() || p.active}>
            <ActionButton
              variant="ghost"
              size="xs"
              testID={"sandbox-auto-toggle-" + p.runId}
              onPress={() => c.sandboxAutoAllow.update((v) => !v)}
              style={[actionLayout.row, { paddingHorizontal: 6 }]}
            >
              <Text style={muted(11.5)}>
                {c.sandboxAutoAllow()
                  ? tr("沙盒放行 · 切回询问", "Sandbox auto · Ask")
                  : tr("已切回逐次询问", "Strict Ask")}
              </Text>
            </ActionButton>
          </If>
        </View>
        <If when={open() || p.active}>
          <View
            style={{
              gap: 4,
              marginLeft: 6,
              paddingLeft: 10,
              borderLeftWidth: 1,
              borderColor: t().line,
            }}
          >
            <Each of={events().slice(-6)} key={(e) => e.id}>
              {(ev) => (
                <View style={{ ...row, gap: 6 }}>
                  <Icon
                    name={
                      ev().kind === "file_changed"
                        ? "file_diff"
                        : ev().kind === "sandbox_auto_allowed"
                          ? "shield_check"
                          : "activity"
                    }
                    size={11.5}
                    color={t().muted}
                  />
                  <Text style={{ ...text(11.5, 450, t().copy), numberOfLines: 1, flex: 1 }}>
                    {ev().label}
                    {ev().path ? ` · ${ev().path}` : ""}
                  </Text>
                  <If when={ev().status}>
                    <Text style={muted(11)}>{ev().status}</Text>
                  </If>
                </View>
              )}
            </Each>
          </View>
        </If>
      </View>
    </If>
  );
}

/**
 * D7 Silent Queue Shelf — designed to dock flush inside `ComposerAttachedTray`
 * (zero standalone boxed banner!).
 */
export function SilentQueueBar(p: { c: Client; docked?: boolean }) {
  const { c } = p;
  const busyId = signal("");
  const editingId = signal("");
  const editDraft = signal("");

  const items = computed<QueuedThreadMessage[]>(() => {
    c.flowRevision();
    const tid = v2ThreadUuidForSession(c.sid());
    return tid ? v2QueuedMessagesForThread(tid) : [];
  });

  async function promoteToSteer(id: string) {
    if (busyId()) return;
    busyId.set(id);
    try {
      await v2ThreadQueueUpdate({ id, promote_to_steer: true });
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busyId.set("");
    }
  }

  async function saveEdit(id: string) {
    const trimmed = editDraft().trim();
    if (!trimmed || busyId()) return;
    busyId.set(id);
    try {
      await v2ThreadQueueUpdate({ id, prompt: trimmed, promote_to_steer: false });
      editingId.set("");
      editDraft.set("");
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busyId.set("");
    }
  }

  async function moveQueued(index: number, delta: -1 | 1) {
    const list = items();
    const target = index + delta;
    const tid = v2ThreadUuidForSession(c.sid());
    if (!tid || target < 0 || target >= list.length || busyId()) return;
    const reordered = [...list];
    const [picked] = reordered.splice(index, 1);
    if (!picked) return;
    reordered.splice(target, 0, picked);
    busyId.set(picked.id);
    try {
      await v2ThreadQueueReorder(tid, reordered.map((x) => x.id));
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busyId.set("");
    }
  }

  async function removeQueued(id: string) {
    if (busyId()) return;
    busyId.set(id);
    try {
      await v2ThreadQueueDelete(id);
      if (editingId() === id) editingId.set("");
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busyId.set("");
    }
  }

  return (
    <If when={items().length > 0 || !!c.steerBanner()}>
      <View testID="silent-queue-bar" style={{ gap: 2 }}>
        <If when={c.steerBanner()}>
          <View
            testID="steer-feedback-pill"
            style={{
              ...row,
              gap: 6,
              paddingHorizontal: 12,
              paddingVertical: 5,
            }}
          >
            <View
              style={{
                width: 6,
                height: 6,
                borderRadius: radii.round,
                backgroundColor: t().primary,
              }}
            />
            <Text style={text(12, 500, t().primary)}>{c.steerBanner()}</Text>
          </View>
        </If>
        <Each of={items()} key={(q) => q.id}>
          {(q, idx) => (
            <View
              testID={"queued-msg-" + q().id}
              style={{
                ...row,
                gap: 6,
                paddingHorizontal: 12,
                paddingVertical: 5,
                minHeight: 30,
              }}
            >
              <View
                style={{
                  width: 6,
                  height: 6,
                  borderRadius: radii.round,
                  backgroundColor: t().queue,
                }}
              />
              <Text style={muted(11.5, 550)}>{tr("排队中", "Queued")}</Text>
              <If
                when={editingId() === q().id}
                else={
                  <Text style={{ ...text(12, 440, t().copy), flex: 1, numberOfLines: 1 }}>
                    {q().prompt}
                  </Text>
                }
              >
                <View style={{ ...row, flex: 1, gap: 4 }}>
                  <Input
                    size="sm"
                    cleanable={false}
                    testID={"queue-edit-input-" + q().id}
                    accessibilityLabel={tr("编辑排队消息", "Edit queued message")}
                    value={editDraft()}
                    onChange={(e) => editDraft.set(e.value)}
                    onSubmit={() => void saveEdit(q().id)}
                    style={{ flex: 1 }}
                  />
                  <IconButton
                    id={"queue-save-" + q().id}
                    icon="check"
                    size={11.5}
                    label={tr("保存修改", "Save edit")}
                    action={() => void saveEdit(q().id)}
                  />
                  <IconButton
                    id={"queue-cancel-edit-" + q().id}
                    icon="x"
                    size={11.5}
                    label={tr("取消编辑", "Cancel edit")}
                    action={() => editingId.set("")}
                  />
                </View>
              </If>
              <If when={editingId() !== q().id}>
                <If when={items().length > 1}>
                  <IconButton
                    id={"queue-up-" + q().id}
                    icon="chevron_up"
                    size={11}
                    label={tr("上移顺序", "Move up")}
                    action={() => void moveQueued(idx(), -1)}
                  />
                  <IconButton
                    id={"queue-down-" + q().id}
                    icon="chevron_down"
                    size={11}
                    label={tr("下移顺序", "Move down")}
                    action={() => void moveQueued(idx(), 1)}
                  />
                </If>
                <IconButton
                  id={"queue-edit-" + q().id}
                  icon="square_pen"
                  size={11}
                  label={tr("编辑排队消息", "Edit queued message")}
                  action={() => {
                    editingId.set(q().id);
                    editDraft.set(q().prompt);
                  }}
                />
                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID={"queue-promote-" + q().id}
                  disabled={busyId() === q().id}
                  onPress={() => void promoteToSteer(q().id)}
                  style={[actionLayout.row, { paddingHorizontal: 6 }]}
                >
                  <Text style={text(11.5, 540, t().primary)}>
                    {tr("立即引导", "Steer")}
                  </Text>
                </ActionButton>
                <IconButton
                  id={"queue-del-" + q().id}
                  icon="x"
                  size={11.5}
                  label={tr("移除排队消息", "Remove queued message")}
                  action={() => void removeQueued(q().id)}
                />
              </If>
            </View>
          )}
        </Each>
      </View>
    </If>
  );
}

/**
 * D2 Post-Turn Seamless Escalation + D13 3-State Rollback (Decision 2A: Quiet History / Active Frontier).
 * - On the active frontier turn (latest completed turn), renders a single whisper-quiet inline strip.
 * - On historical turns, gently recedes unless hovered or rollback drawer is open.
 * - Never renders "拆步执行" on an already-Workflow (`dag`) turn.
 */
export function TurnEscalationBar(p: {
  c: Client;
  turn: Turn;
  runId: string;
  shape?: "single" | "dag";
  activeFrontier?: boolean;
  hovered?: boolean;
}) {
  const { c } = p;
  const busy = signal(false);
  const showRollback = signal(false);
  const notice = signal("");

  const secondAgent = computed(() => {
    const cur = p.turn.harness;
    const alt = c.agents().find((a) => a !== cur && !c.unavailable(a));
    return alt || (cur === "claude" ? "codex" : "claude");
  });

  async function escalateToDiscuss() {
    const tid = v2ThreadUuidForSession(c.sid());
    if (!tid || busy()) return;
    busy.set(true);
    try {
      const started = await v2RunStart({
        thread_id: tid,
        prompt: tr(
          `请围绕刚才的方案挑刺，定位潜在边界问题与架构风险：${p.turn.prompt}`,
          `Critique the previous solution, verify code facts, and uncover edge-case risks: ${p.turn.prompt}`,
        ),
        shape: "discuss",
        agents: [
          {
            agent_id: p.turn.harness,
            model: p.turn.options.model || undefined,
            role_tag: "Author",
          },
          {
            agent_id: secondAgent(),
            role_tag: "Critic",
          },
        ],
        isolation_mode: "read_only",
      });
      c.flowRevision.update((n) => n + 1);
      if (started?.run?.id) c.refresh(true);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function escalateToCompare() {
    if (!p.runId || busy()) return;
    busy.set(true);
    try {
      const started = await v2RunEscalateCompare({
        source_run_id: p.runId,
        challenger_agents: [
          {
            agent_id: secondAgent(),
            role_tag: `Challenger · ${nameOf(secondAgent())}`,
          },
        ],
        auto_verify: true,
      });
      c.flowRevision.update((n) => n + 1);
      if (started?.run?.id) {
        c.openComparePanel(started.run.id);
      }
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function escalateToWorkflow() {
    const tid = v2ThreadUuidForSession(c.sid());
    if (!tid || busy()) return;
    busy.set(true);
    try {
      const draft = await v2WorkflowPlanFromPrompt({
        thread_id: tid,
        prompt: p.turn.prompt,
      });
      c.activeLivingPlan.set(draft);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function doRollback(mode: RollbackMode) {
    const tid = v2ThreadUuidForSession(c.sid());
    if (!tid || !p.runId || busy()) return;
    busy.set(true);
    try {
      const res = await v2ThreadRollback(tid, p.runId, mode);
      showRollback.set(false);
      notice.set(
        mode === "fork_thread"
          ? tr("已从该轮创建新分支会话", "Forked new thread from this turn")
          : mode === "code_only_keep_memory"
            ? tr(
                `已回滚 ${res.restored_files} 个文件并保留踩坑经验`,
                `Rolled back ${res.restored_files} file(s); lesson preserved in ledger`,
              )
            : tr(
                `已回滚代码与后续对话（恢复 ${res.restored_files} 个文件）`,
                `Rolled back code & chat (${res.restored_files} file(s) restored)`,
              ),
      );
      c.flowRevision.update((n) => n + 1);
      if (mode === "fork_thread" && res.forked_thread_id) {
        const forkedSid = v2SessionNumForThread(res.forked_thread_id);
        c.switchTo(forkedSid);
      } else {
        c.refresh(true);
      }
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  const visible = () => !!p.activeFrontier || !!p.hovered || showRollback() || !!notice();

  return (
    <If when={p.turn.state === "done" && !!p.runId}>
      <View
        testID={"turn-escalate-" + p.turn.turn}
        style={{
          gap: 6,
          opacity: visible() ? 1 : 0,
        }}
      >
        <View style={{ ...row, gap: 2, flexWrap: "nowrap", alignItems: "center" }}>
          <ActionButton
            variant="ghost"
            size="xs"
            testID={"escalate-discuss-" + p.turn.turn}
            disabled={busy()}
            onPress={() => void escalateToDiscuss()}
            style={[actionLayout.row, { ...row, gap: 3, paddingHorizontal: 5 }]}
          >
            <Icon name="corner_down_right" size={11.5} color={t().muted} />
            <Text style={muted(11.5, 500)}>{tr("挑刺", "Critique")}</Text>
          </ActionButton>
          <ActionButton
            variant="ghost"
            size="xs"
            testID={"escalate-compare-" + p.turn.turn}
            disabled={busy()}
            onPress={() => void escalateToCompare()}
            style={[actionLayout.row, { ...row, gap: 3, paddingHorizontal: 5 }]}
          >
            <Icon name="file_diff" size={11.5} color={t().muted} />
            <Text style={muted(11.5, 500)}>{tr("另写一版", "Alt")}</Text>
          </ActionButton>
          <If when={p.shape !== "dag"}>
            <ActionButton
              variant="ghost"
              size="xs"
              testID={"escalate-workflow-" + p.turn.turn}
              disabled={busy()}
              onPress={() => void escalateToWorkflow()}
              style={[actionLayout.row, { ...row, gap: 3, paddingHorizontal: 5 }]}
            >
              <Icon name="workflow" size={11.5} color={t().muted} />
              <Text style={muted(11.5, 500)}>{tr("拆步", "Steps")}</Text>
            </ActionButton>
          </If>
          <View style={{ width: 1, height: 11, backgroundColor: t().line, marginHorizontal: 2 }} />
          <ActionButton
            variant="ghost"
            size="xs"
            testID={"rollback-menu-" + p.turn.turn}
            disabled={busy()}
            onPress={() => showRollback.update((v) => !v)}
            style={[
              actionLayout.row,
              {
                ...row,
                gap: 3,
                paddingHorizontal: 5,
                backgroundColor: showRollback() ? t().faint : undefined,
                borderRadius: radii.tag,
              },
            ]}
          >
            <Icon name="rotate_ccw" size={11.5} color={showRollback() ? t().primary : t().muted} />
            <Text style={showRollback() ? text(11.5, 520, t().primary) : muted(11.5, 480)}>
              {tr("回滚", "Rollback")}
            </Text>
          </ActionButton>
          <If when={notice()}>
            <Text style={{ ...text(11.5, 500, t().success), marginLeft: 4 }}>{notice()}</Text>
          </If>
        </View>

        <If when={showRollback()}>
          <View
            testID={"rollback-options-" + p.turn.turn}
            style={{
              ...row,
              gap: 6,
              flexWrap: "wrap",
              paddingHorizontal: 10,
              paddingVertical: 7,
              borderRadius: radii.field,
              backgroundColor: t().fill,
            }}
          >
            <ActionButton
              variant="ghost"
              size="xs"
              testID={"rollback-code-chat-" + p.turn.turn}
              disabled={busy()}
              onPress={() => void doRollback("code_and_chat")}
              style={[actionLayout.row, { paddingHorizontal: 8, backgroundColor: t().raised, borderRadius: radii.tag }]}
            >
              <Text style={text(11.5, 500, t().ink)}>
                {tr("回滚代码与对话", "Rollback Code & Chat")}
              </Text>
            </ActionButton>
            <ActionButton
              variant="ghost"
              size="xs"
              testID={"rollback-code-only-" + p.turn.turn}
              disabled={busy()}
              onPress={() => void doRollback("code_only_keep_memory")}
              style={[actionLayout.row, { paddingHorizontal: 8, backgroundColor: t().raised, borderRadius: radii.tag }]}
            >
              <Text style={text(11.5, 500, t().ink)}>
                {tr("只回滚代码（保留踩坑记忆）", "Code Only (Keep Lesson)")}
              </Text>
            </ActionButton>
            <ActionButton
              variant="ghost"
              size="xs"
              testID={"rollback-fork-" + p.turn.turn}
              disabled={busy()}
              onPress={() => void doRollback("fork_thread")}
              style={[actionLayout.row, { paddingHorizontal: 8 }]}
            >
              <Text style={muted(11.5, 500)}>
                {tr("从此节点开分支", "Fork Thread")}
              </Text>
            </ActionButton>
          </View>
        </If>
      </View>
    </If>
  );
}

/**
 * D14 Quiet 1-Line Auto-Memory Undo Strip — sits flush inside `ComposerAttachedTray`.
 */
export function AutoMemoryToast(p: { c: Client }) {
  const { c } = p;
  const undoing = signal("");

  const latest = computed<MemoryItem | null>(() => {
    c.flowRevision();
    c.data();
    const list = v2AutoSavedMemories();
    return list.length > 0 ? list[0] : null;
  });

  async function undoMemory(item: MemoryItem) {
    if (undoing()) return;
    undoing.set(item.id);
    try {
      await v2MemoryDelete(item.id);
      v2DismissAutoSavedMemory(item.id);
      c.flowRevision.update((n) => n + 1);
    } finally {
      undoing.set("");
    }
  }

  return (
    <If when={latest()}>
      {(mem) => (
        <View
          testID="auto-memory-toast"
          style={{
            ...row,
            gap: 8,
            paddingHorizontal: 12,
            paddingVertical: 5,
            minHeight: 30,
            alignItems: "center",
          }}
        >
          <Icon name="layers" size={12} color={t().primary} />
          <Text style={{ ...text(12, 460, t().copy), flex: 1, numberOfLines: 1 }}>
            {tr(`已记住：${mem().content_md}`, `Remembered: ${mem().content_md}`)}
          </Text>
          <ActionButton
            variant="ghost"
            size="xs"
            testID="auto-memory-undo"
            disabled={undoing() === mem().id}
            onPress={() => void undoMemory(mem())}
            style={[actionLayout.row, { paddingHorizontal: 6 }]}
          >
            <Text style={text(11.5, 540, t().primary)}>{tr("撤销", "Undo")}</Text>
          </ActionButton>
          <ActionButton
            variant="ghost"
            size="xs"
            testID="auto-memory-inspect"
            onPress={() => {
              c.memoryFocusId.set(mem().id);
              c.openSettings("记忆");
              v2DismissAutoSavedMemory(mem().id);
            }}
            style={[actionLayout.row, { paddingHorizontal: 6 }]}
          >
            <Text style={muted(11.5)}>{tr("查看", "View")}</Text>
          </ActionButton>
          <IconButton
            id="auto-memory-dismiss"
            icon="x"
            size={11}
            label={tr("关闭", "Dismiss")}
            action={() => {
              v2DismissAutoSavedMemory(mem().id);
              c.flowRevision.update((n) => n + 1);
            }}
          />
        </View>
      )}
    </If>
  );
}

let activeIntentAcceptor: (() => void) | null = null;
const activeIntentPresent = signal(false);

/**
 * Triggered by pressing `Tab` in `ComposerField` when no mention popup is active.
 * Returns true if an active inline shape suggestion was accepted.
 */
export function tryAcceptActiveIntentSuggestion(): boolean {
  if (!activeIntentAcceptor) return false;
  activeIntentAcceptor();
  return true;
}

/**
 * D1 Ultra-Light Inline Shape Suggestion Strip — sits flush inside `ComposerAttachedTray`
 * (no bordered box wall, no modal, zero extra visual elevation, Tab-acceptable!).
 */
export function IntentShapeBar(p: { c: Client; analyze?: typeof v2IntentAnalyze }) {
  const { c } = p;
  const suggestion = signal<IntentSuggestion | null>(null);
  const dismissedPrompt = signal("");
  const running = signal(false);

  effect(() => {
    const sug = suggestion();
    if (sug) {
      activeIntentAcceptor = () => void acceptSuggestion(sug);
      queueMicrotask(() => {
        if (suggestion() === sug) activeIntentPresent.set(true);
      });
    } else {
      activeIntentAcceptor = null;
      queueMicrotask(() => {
        if (!suggestion()) activeIntentPresent.set(false);
      });
    }
  });
  cleanup(() => {
    activeIntentAcceptor = null;
    activeIntentPresent.set(false);
  });

  let timer: ReturnType<typeof setTimeout> | null = null;
  let reqSeq = 0;

  effect(() => {
    const draft = c.draft().trim();
    const tid = v2ThreadUuidForSession(c.sid()) || "";
    const busy = c.busy();
    const alreadySpecialized = c.planning() || c.choice().plan;
    // Even an empty or short replacement must invalidate an in-flight analysis.
    const mySeq = ++reqSeq;
    queueMicrotask(() => { if (mySeq === reqSeq) suggestion.set(null); });
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    if (
      busy ||
      alreadySpecialized ||
      draft.length < 6 ||
      draft.startsWith("&") ||
      draft.startsWith("/")
    ) {
      return;
    }
    if (dismissedPrompt() === draft) return;

    const lastTurn = c.current()?.turns.at(-1);
    const currentAgent = lastTurn?.harness || (c.target() !== "auto" ? c.target() : c.agents()[0]) || "claude";
    timer = setTimeout(() => {
      void (p.analyze ?? v2IntentAnalyze)({
        thread_id: tid,
        prompt: draft,
        current_agent_id: currentAgent,
      })
        .then((res) => {
          if (mySeq !== reqSeq) return;
          if (res.suggestion && dismissedPrompt() !== draft) {
            suggestion.set(res.suggestion);
          } else {
            suggestion.set(null);
          }
        })
        .catch(() => {
          if (mySeq === reqSeq) suggestion.set(null);
        });
    }, 350);
  });
  cleanup(() => {
    ++reqSeq;
    if (timer) clearTimeout(timer);
  });

  async function acceptSuggestion(sug: IntentSuggestion) {
    const draft = c.draft().trim();
    if (!draft || running() || sug !== suggestion()) return;
    const acceptedSeq = reqSeq;
    running.set(true);
    try {
      let tid = v2ThreadUuidForSession(c.sid()) || "";
      if (sug.suggested_shape === "dag") {
        const draftPlan =
          sug.plan_draft ??
          (await v2WorkflowPlanFromPrompt({
            thread_id: tid,
            prompt: draft,
          }));
        if (acceptedSeq !== reqSeq || draft !== c.draft().trim()) return;
        c.activeLivingPlan.set(draftPlan);
        c.draft.set("");
        suggestion.set(null);
        return;
      }
      if (!tid) {
        const created = await v2EnsureThread(c.cwd(), draft.slice(0, 60));
        tid = created.threadId;
        c.switchTo(created.sessionNum);
      }
      const started = await v2RunStart({
        thread_id: tid,
        prompt: draft,
        shape: sug.suggested_shape,
        agents: sug.agents,
        isolation_mode: sug.suggested_shape === "discuss" ? "read_only" : "worktree_cow",
        auto_verify: sug.suggested_shape === "compare",
      });
      c.draft.set("");
      suggestion.set(null);
      c.flowRevision.update((n) => n + 1);
      if (sug.suggested_shape === "compare" && started?.run?.id) {
        c.openComparePanel(started.run.id);
      }
      c.refresh(true);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      running.set(false);
    }
  }

  const shapeLabel = (shape: IntentSuggestion["suggested_shape"]) =>
    shape === "discuss"
      ? tr("多模型讨论", "Discuss")
      : shape === "compare"
        ? tr("并行对比", "Compare")
        : tr("多步工作流", "Workflow");

  return (
    <If when={suggestion()}>
      {(sug) => (
        <View
          testID="intent-shape-bar"
          style={{
            ...row,
            gap: 8,
            paddingHorizontal: 12,
            paddingVertical: 5,
            minHeight: 30,
            alignItems: "center",
          }}
        >
          <View
            style={{
              width: 6,
              height: 6,
              borderRadius: radii.round,
              backgroundColor: t().primary,
            }}
          />
          <Text style={text(11.5, 600, t().primary)}>{shapeLabel(sug().suggested_shape)}</Text>
          <Text style={{ ...muted(12), flex: 1, numberOfLines: 1 }}>{sug().reason}</Text>
          <ActionButton
            variant="ghost"
            size="xs"
            testID="intent-shape-accept"
            disabled={running()}
            onPress={() => void acceptSuggestion(sug())}
            style={[actionLayout.row, { ...row, gap: 5, paddingHorizontal: 6 }]}
          >
            <Text style={text(11.5, 560, t().primary)}>
              {tr("按此执行", "Switch")}
            </Text>
            <Kbd>Tab</Kbd>
          </ActionButton>
          <IconButton
            id="intent-shape-dismiss"
            icon="x"
            size={11.5}
            label={tr("保持单模型", "Stay Single")}
            action={() => {
              dismissedPrompt.set(c.draft().trim());
              suggestion.set(null);
            }}
          />
        </View>
      )}
    </If>
  );
}

/**
 * Unified Flush Tray docked directly inside the top edge of `composer-box` (no stacked boxes!).
 * Renders AutoMemoryToast, IntentShapeBar, and SilentQueueBar cleanly inside ONE continuous surface.
 */
export function ComposerAttachedTray(p: { c: Client }) {
  const { c } = p;
  const hasVisibleRows = computed(() => {
    c.flowRevision();
    c.data();
    const tid = v2ThreadUuidForSession(c.sid());
    const hasQueue = (tid ? v2QueuedMessagesForThread(tid).length > 0 : false) || !!c.steerBanner();
    const hasMem = v2AutoSavedMemories().length > 0;
    return hasQueue || hasMem || activeIntentPresent();
  });
  return (
    <View
      testID="composer-attached-tray"
      style={{
        gap: 1,
        backgroundColor: hasVisibleRows() ? t().fill : "transparent",
        borderBottomWidth: hasVisibleRows() ? 1 : 0,
        borderColor: t().line,
        paddingVertical: hasVisibleRows() ? 3 : 0,
      }}
    >
      <AutoMemoryToast c={c} />
      <IntentShapeBar c={c} />
      <SilentQueueBar c={c} docked />
    </View>
  );
}
