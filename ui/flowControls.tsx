import { Button as ActionButton, Kbd } from "nsh-longbridge";
import { View, Text, Scroll, Clipboard, signal, computed, effect, cleanup } from "nsh";
import type {
  IntentSuggestion,
  MemoryItem,
  QueuedThreadMessage,
  RollbackMode,
  RunActivityEvent,
} from "./generated/protocol.ts";
import { actionLayout, radii } from "./design";
import { Icon, IconButton, mono, muted, row, tabular, text, theme as t } from "./common";
import { PulseDots } from "./parallelFloatSwitch";
import { visibleToolActivities } from "./parallelFloatLogic";
import {
  classifyV2Activity,
  extractThinkingTrace,
  formatV2BurstHeadline,
  splitOutputErrorLines,
  type TimelineToolRow,
} from "./executionLogic";
import { locale, tr } from "./i18n/index.ts";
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

function TimelineRowItem(p: { row: TimelineToolRow }) {
  const open = signal(false);
  const copied = signal(false);
  let copyTimer = 0;
  cleanup(() => clearTimeout(copyTimer));

  const commandText = computed(() => {
    const r = p.row;
    return r.command ? `$ ${r.command}` : "";
  });
  const detailText = computed(() => {
    const r = p.row;
    if (r.detail && r.detail !== r.target && r.detail.toLowerCase() !== "subagent") {
      return r.detail;
    }
    if (!r.command && r.fullPath && r.fullPath !== r.target) {
      return r.fullPath;
    }
    return "";
  });
  const canExpand = computed(
    () =>
      Boolean(detailText()) ||
      Boolean(p.row.command && (p.row.command !== p.row.target || p.row.command.includes("\n"))),
  );
  const outputLines = computed(() =>
    detailText() ? splitOutputErrorLines(detailText()) : [],
  );

  const iconName = () => {
    if (p.row.failed) return "circle_alert";
    switch (p.row.kind) {
      case "mcp":
        return "plug";
      case "skill":
        return "sparkles";
      case "git":
        return "octicon_git_branch";
      case "edited":
        return "file_diff";
      case "analyzed":
        return "files";
      case "ran":
        return "terminal";
      case "subagent":
        return "layers";
      default:
        return "check";
    }
  };

  const iconColor = () => {
    if (p.row.failed) return t().danger;
    if (p.row.kind === "mcp") return t().mcp;
    if (p.row.kind === "skill") return t().skill;
    if (p.row.kind === "git") return t().gitOpen;
    return t().muted;
  };

  const verbColor = () => {
    if (p.row.failed) return t().danger;
    if (p.row.kind === "mcp") return t().mcp;
    if (p.row.kind === "skill") return t().skill;
    return t().muted;
  };

  async function copyOut() {
    const val =
      [commandText(), detailText()].filter(Boolean).join("\n") ||
      p.row.command ||
      p.row.fullPath ||
      p.row.target;
    try {
      if ((await Clipboard.writeText(val)) !== "failed") {
        copied.set(true);
        clearTimeout(copyTimer);
        copyTimer = setTimeout(() => copied.set(false), 1400);
      }
    } catch {}
  }

  return (
    <View style={{ width: "100%" }}>
      <ActionButton
        variant="ghost"
        size="sm"
        disabled={!canExpand()}
        expandable={canExpand()}
        onPress={() => {
          if (canExpand()) open.update((v) => !v);
        }}
        expanded={canExpand() ? open() : undefined}
        style={[
          actionLayout.row,
          {
            ...row,
            gap: 8,
            paddingHorizontal: 8,
            minHeight: 27,
            width: "100%",
            backgroundColor: "transparent",
            opacity: 1,
            scale: 1,
            transitionProperty: "backgroundColor",
            transitionDuration: 75,
          },
        ]}
        hoverStyle={canExpand() ? { backgroundColor: t().hover, scale: 1 } : { scale: 1 }}
        activeStyle={canExpand() ? { backgroundColor: t().hover, scale: 1 } : { scale: 1 }}
        focusStyle={{ outlineWidth: 0 }}
        focusVisibleStyle={{ outlineWidth: 0 }}
      >
        <View style={{ width: 15, alignItems: "center", justifyContent: "center", flexShrink: 0 }}>
          <If when={p.row.active} else={<Icon name={iconName()} size={13} color={iconColor()} />}>
            <PulseDots color={t().muted} size={2.6} />
          </If>
        </View>
        <Text style={text(12, p.row.failed ? 540 : 480, verbColor())}>{p.row.verb}</Text>
        <Text
          style={{
            ...mono(11.5, 400, open() ? t().ink : t().copy),
            numberOfLines: 1,
            flex: 1,
          }}
        >
          {p.row.target}
        </Text>
        <If when={p.row.add > 0 || p.row.del > 0}>
          <View style={{ ...row, gap: 4, flexShrink: 0 }}>
            <Text style={{ ...mono(11, 560, t().success), ...tabular }}>+{p.row.add}</Text>
            <Text style={{ ...mono(11, 560, t().danger), ...tabular }}>−{p.row.del}</Text>
          </View>
        </If>
        <If when={p.row.failed && p.row.exitCode !== null}>
          <Text style={{ ...mono(11, 580, t().danger), ...tabular }}>
            Exited {p.row.exitCode}
          </Text>
        </If>
        <If when={p.row.sandboxed}>
          <Icon name="shield_check" size={11.5} color={t().muted} />
        </If>
        <If when={Boolean(p.row.durationLabel)}>
          <Text style={{ ...mono(11, 400, t().muted), ...tabular }}>{p.row.durationLabel}</Text>
        </If>
      </ActionButton>
      <If when={open() && canExpand()}>
        {() => {
          const isLong = () =>
            outputLines().length + (commandText() ? 1 : 0) > 8 ||
            detailText().length > 480;
          const content = () => (
            <View selectable style={{ flex: 1, gap: 2 }}>
              <If when={Boolean(commandText())}>
                <Text style={{ ...mono(11.3, 400, t().muted), lineHeight: 18 }}>
                  {commandText()}
                </Text>
              </If>
              <Each of={outputLines()} key={(_, i) => i}>
                {(line) => (
                  <Text
                    style={{
                      ...mono(
                        11.3,
                        line().isError ? 520 : 400,
                        line().isError ? t().danger : t().muted,
                      ),
                      lineHeight: 18,
                    }}
                  >
                    {line().text || " "}
                  </Text>
                )}
              </Each>
            </View>
          );
          return (
            <View
              style={{
                ...row,
                alignItems: "flex-start",
                gap: 6,
                marginLeft: 15,
                marginRight: 8,
                marginTop: 2,
                marginBottom: 5,
                paddingLeft: 12,
                borderLeftWidth: 1.5,
                borderColor: t().border,
              }}
            >
              <If when={isLong()} else={content()}>
                <Scroll style={{ flex: 1, maxHeight: 152 }}>{content()}</Scroll>
              </If>
              <ActionButton
                variant="ghost"
                size="xs"
                iconOnly
                accessibilityLabel={copied() ? tr("已复制", "Copied") : tr("复制输出", "Copy output")}
                onPress={() => void copyOut()}
                style={[
                  actionLayout.square,
                  {
                    width: 18,
                    height: 18,
                    minHeight: 18,
                    paddingHorizontal: 0,
                    paddingVertical: 0,
                    backgroundColor: "transparent",
                    scale: 1,
                    flexShrink: 0,
                  },
                ]}
                hoverStyle={{ backgroundColor: t().hover, scale: 1 }}
                activeStyle={{ backgroundColor: t().hover, scale: 1 }}
                focusStyle={{ outlineWidth: 0 }}
                focusVisibleStyle={{ outlineWidth: 0 }}
              >
                <Icon
                  name={copied() ? "check" : "copy"}
                  size={11.5}
                  color={copied() ? t().success : t().muted}
                />
              </ActionButton>
            </View>
          );
        }}
      </If>
    </View>
  );
}

/**
 * Unified v2 Message Timeline trace:
 * - Separate quiet Thinking disclosure (right-aligned chevron + Option 3 light left tick)
 * - Single-surface recessed quiet-gray Tool Call list (7 primitives, semantic phase headline,
 *   neutral gray failure dot, zero outer border, zero left vertical rail, zero nested cards).
 */
export function LiveActivityStrip(p: {
  c: Client;
  runId: string;
  active: boolean;
  hasStreamText?: boolean;
}) {
  const { c } = p;
  const thinkingOpen = signal(false);
  const toolsOpen = signal<boolean | null>(null);

  const events = computed<RunActivityEvent[]>(() => {
    c.flowRevision();
    return p.runId ? v2RunActivitiesForRun(p.runId) : [];
  });

  const thinking = computed(() =>
    extractThinkingTrace(events(), p.active && !p.hasStreamText),
  );

  const toolRows = computed<TimelineToolRow[]>(() => {
    const isActive = p.active && !p.hasStreamText;
    return visibleToolActivities(events()).map((ev) => classifyV2Activity(ev, !isActive));
  });

  const hasFailure = computed(() => toolRows().some((r) => r.failed));
  const hasSandboxAuto = computed(() =>
    events().some((e) => e.kind === "sandbox_auto_allowed"),
  );

  // Smooth Codex / Antigravity rhythm: expand while tools are actively running before answer text
  // starts; the moment answer streaming begins, fold cleanly into the 1-line summary (unless user
  // manually toggled it).
  const toolsExpanded = () => {
    const explicit = toolsOpen();
    if (explicit !== null) return explicit;
    if (p.hasStreamText) return false;
    return p.active || hasFailure();
  };

  const headline = computed(() =>
    formatV2BurstHeadline(toolRows(), p.active && !p.hasStreamText, locale() === "en-US"),
  );

  const thinkingLabel = () => {
    const th = thinking();
    if (th.thinkingNow) return tr("正在思考", "Thinking");
    if (th.seconds > 0) return tr(`已思考 ${th.seconds} 秒`, `Thought for ${th.seconds}s`);
    return tr("已思考", "Thought");
  };

  return (
    <If when={thinking().hasThinking || toolRows().length > 0}>
      <View testID={"live-activity-" + p.runId} style={{ gap: 4, width: "100%" }}>
        <If when={thinking().hasThinking}>
          <View style={{ gap: 3, width: "100%" }}>
            <ActionButton
              variant="ghost"
              size="xs"
              testID={"live-thinking-toggle-" + p.runId}
              disabled={!thinking().text}
              expandable={Boolean(thinking().text)}
              onPress={() => {
                if (thinking().text) thinkingOpen.update((v) => !v);
              }}
              expanded={thinkingOpen()}
              style={[
                actionLayout.row,
                {
                  ...row,
                  gap: 5,
                  paddingHorizontal: 0,
                  minHeight: 20,
                  alignSelf: "flex-start",
                  backgroundColor: "transparent",
                  scale: 1,
                },
              ]}
              hoverStyle={{ backgroundColor: "transparent", scale: 1 }}
              activeStyle={{ backgroundColor: "transparent", scale: 1 }}
              focusStyle={{ outlineWidth: 0 }}
              focusVisibleStyle={{ outlineWidth: 0 }}
            >
              <If when={thinking().thinkingNow}>
                <PulseDots color={t().muted} size={2.6} />
              </If>
              <Text style={muted(12, 460)}>{thinkingLabel()}</Text>
              <If when={Boolean(thinking().text)}>
                <Icon
                  name={thinkingOpen() ? "chevron_down" : "chevron_right"}
                  size={11}
                  color={t().muted}
                />
              </If>
            </ActionButton>
            <If when={thinkingOpen() && Boolean(thinking().text)}>
              <View
                style={{
                  marginLeft: 2,
                  marginTop: 1,
                  marginBottom: 4,
                  paddingLeft: 11,
                  paddingVertical: 1,
                  borderLeftWidth: 1.5,
                  borderColor: t().border,
                }}
              >
                <Scroll style={{ maxHeight: 168 }}>
                  <View selectable>
                    <Text style={{ ...muted(12, 400), lineHeight: 19 }}>
                      {thinking().text}
                    </Text>
                  </View>
                </Scroll>
              </View>
            </If>
          </View>
        </If>

        <If when={toolRows().length > 0}>
          <View style={{ gap: 5, width: "100%" }}>
            <View style={{ ...row, gap: 6, flexWrap: "wrap", alignItems: "center" }}>
              <ActionButton
                variant="ghost"
                size="xs"
                testID={"live-activity-toggle-" + p.runId}
                expandable
                onPress={() => toolsOpen.set(!toolsExpanded())}
                expanded={toolsExpanded()}
                style={[
                  actionLayout.row,
                  {
                    ...row,
                    gap: 6,
                    paddingHorizontal: 0,
                    minHeight: 24,
                    backgroundColor: "transparent",
                    scale: 1,
                  },
                ]}
                hoverStyle={{ backgroundColor: "transparent", scale: 1 }}
                activeStyle={{ backgroundColor: "transparent", scale: 1 }}
                focusStyle={{ outlineWidth: 0 }}
                focusVisibleStyle={{ outlineWidth: 0 }}
              >
                <If when={p.active && !p.hasStreamText}>
                  <PulseDots color={t().muted} size={2.6} />
                </If>
                <If when={(!p.active || p.hasStreamText) && hasFailure()}>
                  <View
                    style={{
                      width: 5.5,
                      height: 5.5,
                      borderRadius: radii.round,
                      backgroundColor: t().danger,
                      flexShrink: 0,
                    }}
                  />
                </If>
                <Text style={{ ...muted(12.5, 480), flexShrink: 1, numberOfLines: 1 }}>
                  {headline()}
                </Text>
                <If when={(!p.active || p.hasStreamText) && hasFailure()}>
                  <Text style={text(11.5, 480, t().danger)}>{tr("· 失败", "· Failed")}</Text>
                </If>
                <Icon
                  name={toolsExpanded() ? "chevron_down" : "chevron_right"}
                  size={12}
                  color={t().muted}
                />
              </ActionButton>
              <View style={{ flex: 1 }} />
              <If when={hasSandboxAuto()}>
                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID={"sandbox-auto-toggle-" + p.runId}
                  onPress={() => c.sandboxAutoAllow.update((v) => !v)}
                  style={[actionLayout.row, { paddingHorizontal: 6, backgroundColor: "transparent" }]}
                >
                  <Text style={muted(11.5)}>
                    {c.sandboxAutoAllow()
                      ? tr("沙盒放行 · 切回询问", "Sandbox auto · Ask")
                      : tr("已切回逐次询问", "Strict Ask")}
                  </Text>
                </ActionButton>
              </If>
            </View>
            <If when={toolsExpanded()}>
              <View
                style={{
                  width: "100%",
                  borderRadius: radii.sheet,
                  backgroundColor: t().fill,
                  paddingHorizontal: 6,
                  paddingVertical: 5,
                  gap: 1,
                }}
              >
                <Each of={toolRows()} key={(r) => r.id}>
                  {(r) => <TimelineRowItem row={r()} />}
                </Each>
              </View>
            </If>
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
          {(q) => (
            <View
              testID={"queued-msg-" + q().id}
              style={{
                ...row,
                gap: 8,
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
              <Text style={{ ...text(12, 440, t().copy), flex: 1, numberOfLines: 1 }}>
                {q().prompt}
              </Text>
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
      c.refresh(true);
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
export function IntentShapeBar(p: { c: Client }) {
  const { c } = p;
  const suggestion = signal<IntentSuggestion | null>(null);
  const dismissedPrompt = signal("");
  const running = signal(false);

  effect(() => {
    const sug = suggestion();
    if (sug) {
      activeIntentAcceptor = () => void acceptSuggestion(sug);
      activeIntentPresent.set(true);
    } else {
      activeIntentAcceptor = null;
      activeIntentPresent.set(false);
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
