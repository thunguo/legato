import { Badge, Button as ActionButton, Spinner } from "nsh-longbridge";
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
  v2IntentAnalyze,
  v2MemoryDelete,
  v2QueuedMessagesForThread,
  v2RunActivitiesForRun,
  v2RunEscalateCompare,
  v2RunStart,
  v2ThreadQueueDelete,
  v2ThreadQueueUpdate,
  v2ThreadRollback,
  v2ThreadUuidForSession,
  v2WorkflowPlanFromPrompt,
} from "./v2Bridge";

/**
 * Grouped collapsible live `RunActivityEvent` stream (M2.1 + D11).
 * While running, displays active tool/file operations plus a transparent
 * `沙盒自动放行` pill (D11) that can be toggled back to strict Ask in 1 click.
 * When done, collapses cleanly to a crisp 1-line summary.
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
      <View
        testID={"live-activity-" + p.runId}
        style={{
          gap: 6,
          paddingHorizontal: 10,
          paddingVertical: 7,
          borderRadius: radii.field,
          borderWidth: 1,
          borderColor: t().line,
          backgroundColor: t().fill,
        }}
      >
        <View style={{ ...row, gap: 7, flexWrap: "wrap" }}>
          <If when={p.active} else={<Icon name="check" size={13} color={t().success} />}>
            <Spinner size="sm" />
          </If>
          <ActionButton
            variant="ghost"
            size="xs"
            testID={"live-activity-toggle-" + p.runId}
            onPress={() => open.update((v) => !v)}
            style={[actionLayout.row, { ...row, gap: 5, flex: 1, paddingHorizontal: 2 }]}
          >
            <Text style={{ ...muted(12, 520), flexShrink: 1, numberOfLines: 1 }}>
              {summaryLine()}
            </Text>
            <Icon name={open() ? "chevron_down" : "chevron_right"} size={12} />
          </ActionButton>
          <If when={hasSandboxAuto() || p.active}>
            <ActionButton
              variant="outline"
              size="xs"
              testID={"sandbox-auto-toggle-" + p.runId}
              onPress={() => c.sandboxAutoAllow.update((v) => !v)}
            >
              <Text style={muted(11)}>
                {c.sandboxAutoAllow()
                  ? tr("沙盒自动放行 · 切回逐次确认", "Sandbox auto-allow · Switch to Ask")
                  : tr("已切回逐次确认", "Strict Ask mode")}
              </Text>
            </ActionButton>
          </If>
        </View>
        <If when={open() || p.active}>
          <View
            style={{
              gap: 3,
              paddingLeft: 10,
              borderLeftWidth: 1,
              borderColor: t().border,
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
                    size={12}
                    color={t().muted}
                  />
                  <Text style={{ ...text(11.5, 480, t().copy), numberOfLines: 1, flex: 1 }}>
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
 * D7 Silent Queue Bar above the composer:
 * Shows messages silently queued via plain `Enter` while a run is active,
 * with 1-click "改为立即引导" (promote_to_steer) or delete.
 */
export function SilentQueueBar(p: { c: Client }) {
  const { c } = p;
  const busyId = signal("");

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

  async function removeQueued(id: string) {
    if (busyId()) return;
    busyId.set(id);
    try {
      await v2ThreadQueueDelete(id);
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busyId.set("");
    }
  }

  return (
    <If when={items().length > 0 || !!c.steerBanner()}>
      <View testID="silent-queue-bar" style={{ gap: 6 }}>
        <If when={c.steerBanner()}>
          <View
            testID="steer-feedback-pill"
            style={{
              ...row,
              gap: 6,
              paddingHorizontal: 10,
              paddingVertical: 5,
              borderRadius: radii.field,
              backgroundColor: t().faint,
              borderWidth: 1,
              borderColor: t().primary + "33",
            }}
          >
            <Icon name="activity" size={12} color={t().primary} />
            <Text style={text(11.5, 500, t().primary)}>{c.steerBanner()}</Text>
          </View>
        </If>
        <Each of={items()} key={(q) => q.id}>
          {(q) => (
            <View
              testID={"queued-msg-" + q().id}
              style={{
                ...row,
                gap: 8,
                paddingHorizontal: 12,
                paddingVertical: 6,
                borderRadius: radii.field,
                borderWidth: 1,
                borderColor: t().line,
                backgroundColor: t().fill,
              }}
            >
              <Badge variant="outline">{tr("已排队", "Queued")}</Badge>
              <Text style={{ ...text(12, 460, t().ink), flex: 1, numberOfLines: 1 }}>
                {q().prompt}
              </Text>
              <ActionButton
                variant="ghost"
                size="xs"
                testID={"queue-promote-" + q().id}
                disabled={busyId() === q().id}
                onPress={() => void promoteToSteer(q().id)}
              >
                <Text style={text(11.5, 540, t().primary)}>
                  {tr("改为立即引导", "Steer Now")}
                </Text>
              </ActionButton>
              <IconButton
                id={"queue-del-" + q().id}
                icon="x"
                size={12}
                label={tr("移除排队消息", "Remove queued message")}
                action={() => void removeQueued(q().id)}
              />
            </View>
          )}
        </Each>
      </View>
    </If>
  );
}

/**
 * D2 Post-Turn Seamless Escalation (3 primary buttons) + D13 3-State Rollback secondary menu.
 * Placed cleanly below every completed Single turn in `ui/chat.tsx`.
 */
export function TurnEscalationBar(p: { c: Client; turn: Turn; runId: string }) {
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
      c.refresh(true);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  return (
    <If when={p.turn.state === "done" && !!p.runId}>
      <View testID={"turn-escalate-" + p.turn.turn} style={{ gap: 6, paddingTop: 2 }}>
        <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
          <ActionButton
            variant="ghost"
            size="xs"
            testID={"escalate-discuss-" + p.turn.turn}
            disabled={busy()}
            onPress={() => void escalateToDiscuss()}
            style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 7 }]}
          >
            <Icon name="corner_down_right" size={12} color={t().muted} />
            <Text style={muted(12, 520)}>{tr("找人挑刺", "Critique")}</Text>
          </ActionButton>
          <ActionButton
            variant="ghost"
            size="xs"
            testID={"escalate-compare-" + p.turn.turn}
            disabled={busy()}
            onPress={() => void escalateToCompare()}
            style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 7 }]}
          >
            <Icon name="file_diff" size={12} color={t().muted} />
            <Text style={muted(12, 520)}>{tr("另写一版", "Alt Version")}</Text>
          </ActionButton>
          <ActionButton
            variant="ghost"
            size="xs"
            testID={"escalate-workflow-" + p.turn.turn}
            disabled={busy()}
            onPress={() => void escalateToWorkflow()}
            style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 7 }]}
          >
            <Icon name="workflow" size={12} color={t().muted} />
            <Text style={muted(12, 520)}>{tr("拆步执行", "Break Steps")}</Text>
          </ActionButton>
          <ActionButton
            variant="ghost"
            size="xs"
            testID={"rollback-menu-" + p.turn.turn}
            disabled={busy()}
            onPress={() => showRollback.update((v) => !v)}
            style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 7 }]}
          >
            <Icon name="rotate_ccw" size={12} color={t().muted} />
            <Text style={muted(12, 500)}>{tr("回滚", "Rollback")}</Text>
          </ActionButton>
          <If when={notice()}>
            <Text style={text(11.5, 500, t().success)}>{notice()}</Text>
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
              paddingVertical: 8,
              borderRadius: radii.field,
              borderWidth: 1,
              borderColor: t().line,
              backgroundColor: t().fill,
            }}
          >
            <ActionButton
              variant="outline"
              size="xs"
              testID={"rollback-code-chat-" + p.turn.turn}
              disabled={busy()}
              onPress={() => void doRollback("code_and_chat")}
            >
              {tr("回滚代码与对话", "Rollback Code & Chat")}
            </ActionButton>
            <ActionButton
              variant="outline"
              size="xs"
              testID={"rollback-code-only-" + p.turn.turn}
              disabled={busy()}
              onPress={() => void doRollback("code_only_keep_memory")}
            >
              {tr("只回滚代码（保留踩坑记忆）", "Code Only (Keep Lesson)")}
            </ActionButton>
            <ActionButton
              variant="ghost"
              size="xs"
              testID={"rollback-fork-" + p.turn.turn}
              disabled={busy()}
              onPress={() => void doRollback("fork_thread")}
            >
              {tr("从此节点开分支", "Fork Thread")}
            </ActionButton>
          </View>
        </If>
      </View>
    </If>
  );
}

/**
 * D14 Quiet 1-Line Auto-Memory Micro-Toast:
 * Appears calmly above the composer whenever a low-risk memory was auto-remembered in the
 * background (`auto_active`), with 1-click Undo or Inspect in Rules & Memory.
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
            paddingVertical: 6,
            borderRadius: radii.field,
            borderWidth: 1,
            borderColor: t().line,
            backgroundColor: t().fill,
            alignItems: "center",
          }}
        >
          <Icon name="layers" size={12} color={t().primary} />
          <Text style={{ ...text(12, 480, t().ink), flex: 1, numberOfLines: 1 }}>
            {tr(`已记住：${mem().content_md}`, `Remembered: ${mem().content_md}`)}
          </Text>
          <ActionButton
            variant="ghost"
            size="xs"
            testID="auto-memory-undo"
            disabled={undoing() === mem().id}
            onPress={() => void undoMemory(mem())}
          >
            <Text style={text(11.5, 520, t().primary)}>{tr("撤销", "Undo")}</Text>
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

/**
 * D1 Ultra-Light 1-Line Inline Shape Suggestion Bar:
 * Powered by `intent.analyze` (natural language + personal `orchestration_pref` habits).
 * Zero modal popups and zero silent 3x token fan-out: user chooses with 1 click or stays Single.
 */
export function IntentShapeBar(p: { c: Client }) {
  const { c } = p;
  const suggestion = signal<IntentSuggestion | null>(null);
  const dismissedPrompt = signal("");
  const running = signal(false);

  let timer: ReturnType<typeof setTimeout> | null = null;
  let reqSeq = 0;

  effect(() => {
    const draft = c.draft().trim();
    const tid = v2ThreadUuidForSession(c.sid());
    const busy = c.busy();
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    if (!tid || busy || draft.length < 6 || draft.startsWith("#") || draft.startsWith("/")) {
      queueMicrotask(() => suggestion.set(null));
      return;
    }
    if (dismissedPrompt() === draft) return;

    const mySeq = ++reqSeq;
    const lastTurn = c.current()?.turns.at(-1);
    const currentAgent = lastTurn?.harness || c.agents()[0] || "claude";
    timer = setTimeout(() => {
      void v2IntentAnalyze({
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
    if (timer) clearTimeout(timer);
  });

  async function acceptSuggestion(sug: IntentSuggestion) {
    const tid = v2ThreadUuidForSession(c.sid());
    const draft = c.draft().trim();
    if (!tid || !draft || running()) return;
    running.set(true);
    try {
      if (sug.suggested_shape === "dag") {
        const draftPlan =
          sug.plan_draft ??
          (await v2WorkflowPlanFromPrompt({
            thread_id: tid,
            prompt: draft,
          }));
        c.activeLivingPlan.set(draftPlan);
        c.draft.set("");
        suggestion.set(null);
        return;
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

  const shapeBadge = (shape: IntentSuggestion["suggested_shape"]) =>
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
            paddingVertical: 6,
            borderRadius: radii.field,
            borderWidth: 1,
            borderColor: t().primary + "44",
            backgroundColor: t().fill,
            alignItems: "center",
          }}
        >
          <Badge variant="secondary">{shapeBadge(sug().suggested_shape)}</Badge>
          <Text style={{ ...text(12, 480, t().ink), flex: 1, numberOfLines: 1 }}>
            {sug().reason}
          </Text>
          <ActionButton
            variant="outline"
            size="xs"
            testID="intent-shape-accept"
            disabled={running()}
            onPress={() => void acceptSuggestion(sug())}
          >
            <Text style={text(11.5, 540, t().primary)}>
              {tr("按此形态执行", "Run this way")}
            </Text>
          </ActionButton>
          <ActionButton
            variant="ghost"
            size="xs"
            testID="intent-shape-dismiss"
            onPress={() => {
              dismissedPrompt.set(c.draft().trim());
              suggestion.set(null);
            }}
          >
            <Text style={muted(11.5)}>{tr("保持单模型", "Stay Single")}</Text>
          </ActionButton>
        </View>
      )}
    </If>
  );
}
