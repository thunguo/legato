import { Button as ActionButton, Spinner, Textarea } from "nsh-longbridge";
import { View, Text, Scroll, Canvas, signal, computed, effect } from "nsh";
import { TextView } from "nsh/base";
import type { DiscussionRoom, RoomMessage } from "./generated/protocol.ts";
import { actionLayout, markdownOptions, markdownStyles, radii } from "./design";
import { AgentMark } from "./agentMark";
import { Button, Empty, Icon, muted, row, text, theme as t } from "./common";
import { formField } from "./formControls";
import { tr } from "./i18n/index.ts";
import { nameOf, type Client } from "./client";
import {
  v2DiscussionAddParticipant,
  v2DiscussionById,
  v2DiscussionConverge,
  v2DiscussionDecideTradeoff,
  v2DiscussionGet,
  v2DiscussionInterject,
  v2RoomMessages,
  v2RunFuse,
  v2RunStart,
  v2ThreadUuidForSession,
  v2WorkflowPlanFromPrompt,
} from "./v2Bridge";

function alphaHex(hex: string, a: number): string {
  return (
    hex.slice(0, 7) +
    Math.round(Math.max(0, Math.min(1, a)) * 255)
      .toString(16)
      .padStart(2, "0")
  );
}

function statusLabel(status: DiscussionRoom["status"]): string {
  if (status === "running") return tr("讨论进行中", "Discussing");
  if (status === "awaiting_decision") return tr("待你拍板", "Needs Decision");
  if (status === "cancelled") return tr("已取消", "Cancelled");
  return tr("已达成结论", "Settled");
}

function reactionTag(kind: RoomMessage["reaction_kind"]): string {
  switch (kind) {
    case "open":
      return tr("立场", "Stance");
    case "interject":
      return tr("补充", "Interject");
    case "rebuttal":
      return tr("反驳", "Rebuttal");
    case "evidence":
      return tr("证据", "Evidence");
    case "converge":
      return tr("收束", "Converge");
    case "human_preempt":
      return tr("插话", "Interjection");
    default:
      return tr("无异议", "Pass");
  }
}

function openCodeAnchor(c: Client, rawRef: string): void {
  const root = c.cwd();
  if (!root) return;
  const parts = rawRef.split(":");
  const path = parts[0]?.trim();
  const line = parts[1] ? Number.parseInt(parts[1], 10) : 1;
  if (path) {
    c.locate(root, path, Number.isFinite(line) && line > 0 ? line : 1);
  }
}

/**
 * Editorial Discuss Turn embedded directly in the main chat timeline (D3).
 * Uses the unified four-shape Turn Header and calm borderless rhythm; highlights subtly
 * when this room is currently open in the right-hand inspector.
 */
export function DiscussionCompactCard(p: { c: Client; room: DiscussionRoom }) {
  const { c } = p;
  const busy = signal(false);
  const room = computed(() => {
    c.flowRevision();
    return v2DiscussionById(p.room.id) ?? p.room;
  });
  const messages = computed(() => {
    c.flowRevision();
    return v2RoomMessages(p.room.id);
  });

  // Hydrate room messages on mount so compact message count is accurate immediately.
  effect(() => {
    const rid = p.room.id;
    if (!rid || v2RoomMessages(rid).length > 0) return;
    void v2DiscussionGet(rid)
      .then(() => c.flowRevision.update((n) => n + 1))
      .catch(() => {});
  });

  const packet = computed(() => room().decision_packet ?? null);
  const openTradeoffs = computed(() =>
    (packet()?.open_tradeoffs ?? []).filter((trItem) => !trItem.chosen_option_id),
  );
  const effectiveMessages = computed(() =>
    messages().filter((m) => m.reaction_kind !== "pass_badge"),
  );
  const isFocusedInPanel = computed(
    () => c.visiblePanel() && c.tab() === "room" && c.activeRoomId() === room().id,
  );

  async function pickTradeoff(tradeoffId: string, optionId: string) {
    if (busy()) return;
    busy.set(true);
    try {
      await v2DiscussionDecideTradeoff({
        room_id: room().id,
        tradeoff_id: tradeoffId,
        option_id: optionId,
      });
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function implementConclusion() {
    const threadUuid = v2ThreadUuidForSession(c.sid());
    if (!threadUuid || busy()) return;
    busy.set(true);
    try {
      const summary = packet()?.summary_md || room().topic;
      await v2RunStart({
        thread_id: threadUuid,
        prompt: tr(
          `按讨论结论实现：${summary}`,
          `Implement the settled discussion conclusion: ${summary}`,
        ),
        shape: "single",
        agents: [
          {
            agent_id: room().moderator_agent_id || c.target() || "claude",
            model: c.config().model || undefined,
            reasoning_effort: c.config().effort || undefined,
          },
        ],
        isolation_mode: "direct_snapshot",
      });
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function planFromConclusion() {
    const threadUuid = v2ThreadUuidForSession(c.sid());
    if (!threadUuid || busy()) return;
    busy.set(true);
    try {
      const summary = packet()?.summary_md || room().topic;
      const draft = await v2WorkflowPlanFromPrompt({
        thread_id: threadUuid,
        prompt: summary,
      });
      c.activeLivingPlan.set(draft);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function fuseParkedCompare() {
    const compareRunId = room().parked_compare_run_id;
    if (!compareRunId || busy()) return;
    busy.set(true);
    try {
      await v2RunFuse({
        source_run_id: compareRunId,
        strategy: "agent_synthesize",
        instructions: packet()?.summary_md || room().topic,
        verify_before_apply: true,
        apply_immediately: false,
      });
      c.openComparePanel(compareRunId);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  const statusColor = () =>
    room().status === "awaiting_decision"
      ? t().warning
      : room().status === "running"
        ? t().primary
        : t().success;

  return (
    <View testID={"discuss-card-" + room().id} style={{ gap: 10 }}>
      {/* Unified Four-Shape Turn Header */}
      <View style={{ ...row, gap: 8, alignItems: "center" }}>
        <View style={{ ...row, gap: 3 }}>
          <Each of={room().participants.slice(0, 3)} key={(id) => id}>
            {(aid) => <AgentMark id={aid()} size={16} />}
          </Each>
        </View>
        <Text style={text(13, 600)}>{tr("多模型讨论", "Discussion")}</Text>
        <Text style={{ ...muted(12), flex: 1, numberOfLines: 1 }}>
          {room()
            .participants.map((id) => nameOf(id))
            .join(" · ")}
          {" · "}
          {tr(`${effectiveMessages().length} 条发言`, `${effectiveMessages().length} msgs`)}
        </Text>
        <View style={{ ...row, gap: 5, alignItems: "center" }}>
          <If
            when={room().status === "running"}
            else={
              <View
                style={{
                  width: 6,
                  height: 6,
                  borderRadius: radii.round,
                  backgroundColor: statusColor(),
                }}
              />
            }
          >
            <Spinner size="sm" />
          </If>
          <Text style={text(12, 500, room().status === "awaiting_decision" ? t().warning : t().muted)}>
            {statusLabel(room().status)}
          </Text>
        </View>
        <ActionButton
          variant="ghost"
          size="xs"
          testID={"open-room-" + room().id}
          onPress={() => c.openDiscussionRoom(room().id)}
          style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6 }]}
        >
          <Text style={text(12, 540, t().primary)}>
            {isFocusedInPanel()
              ? tr("右侧查看中", "Viewing")
              : tr("展开讨论室", "Open Room")}
          </Text>
          <Icon name="external_link" size={11.5} color={t().primary} />
        </ActionButton>
      </View>

      {/* Calm Editorial Summary & Focused Decision Surface (Yields to right-pane room when open) */}
      <View
        style={{
          gap: isFocusedInPanel() ? 6 : 10,
          paddingHorizontal: 14,
          paddingVertical: isFocusedInPanel() ? 10 : 12,
          borderRadius: radii.sheet,
          borderWidth: 1,
          borderColor: isFocusedInPanel() ? t().primary + "55" : t().line,
          backgroundColor: isFocusedInPanel() ? t().faint : t().raised,
        }}
      >
        <If when={packet()?.summary_md}>
          <If
            when={isFocusedInPanel()}
            else={
              <TextView
                markdown={packet()!.summary_md}
                selectable
                links="report"
                options={markdownOptions()}
                styles={markdownStyles(true)}
              />
            }
          >
            <Text
              style={{
                ...text(13, 400, t().copy),
                lineHeight: 20,
                numberOfLines: 2,
              }}
            >
              {packet()!.summary_md.replace(/[*`_#]/g, "")}
            </Text>
          </If>
        </If>

        <If when={isFocusedInPanel()}>
          <View style={{ ...row, gap: 6, alignItems: "center" }}>
            <Icon name="corner_down_right" size={12} color={t().primary} />
            <Text style={text(12, 500, t().primary)}>
              {openTradeoffs().length > 0
                ? tr(
                    "正在右侧讨论室展开 · 可在右侧插话或直接拍板",
                    "Open in right room · interject or decide on the right",
                  )
                : tr(
                    "正在右侧讨论室查看完整发言与证据锚点",
                    "Viewing full debate transcript & code anchors on the right",
                  )}
            </Text>
          </View>
        </If>

        <If when={!isFocusedInPanel() && (packet()?.evidence_anchors?.length ?? 0) > 0}>
          <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
            <Each of={(packet()?.evidence_anchors ?? []).slice(0, 4)} key={(a) => a}>
              {(anchor) => (
                <ActionButton
                  variant="ghost"
                  size="xs"
                  onPress={() => openCodeAnchor(c, anchor())}
                  style={[
                    actionLayout.row,
                    {
                      ...row,
                      gap: 4,
                      paddingHorizontal: 7,
                      paddingVertical: 2,
                      borderRadius: radii.tag,
                      backgroundColor: t().fill,
                    },
                  ]}
                >
                  <Icon name="files" size={11} color={t().muted} />
                  <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().copy }}>
                    {anchor()}
                  </Text>
                </ActionButton>
              )}
            </Each>
          </View>
        </If>

        <If when={!isFocusedInPanel() && openTradeoffs().length > 0}>
          <View
            style={{
              gap: 8,
              paddingTop: 10,
              borderTopWidth: 1,
              borderColor: t().line,
            }}
          >
            <Each of={openTradeoffs()} key={(item) => item.id}>
              {(tradeoff) => (
                <View style={{ gap: 8 }}>
                  <Text style={text(12.5, 560, t().ink)}>
                    {tradeoff().question}
                  </Text>
                  <View style={{ ...row, gap: 8, flexWrap: "wrap" }}>
                    <Each of={tradeoff().options} key={(o) => o.id}>
                      {(opt) => (
                        <ActionButton
                          variant="outline"
                          size="sm"
                          disabled={busy()}
                          testID={"tradeoff-" + tradeoff().id + "-" + opt().id}
                          onPress={() => void pickTradeoff(tradeoff().id, opt().id)}
                        >
                          {opt().label}
                        </ActionButton>
                      )}
                    </Each>
                  </View>
                </View>
              )}
            </Each>
          </View>
        </If>

        <If when={!isFocusedInPanel() && room().status === "settled" && openTradeoffs().length === 0}>
          <View
            style={{
              ...row,
              gap: 8,
              flexWrap: "wrap",
              paddingTop: 8,
              borderTopWidth: 1,
              borderColor: t().line,
            }}
          >
            <If when={room().parked_compare_run_id}>
              <ActionButton
                variant="default"
                size="sm"
                disabled={busy()}
                testID={"room-fuse-parked-" + room().id}
                onPress={() => void fuseParkedCompare()}
              >
                {tr("按结论融合原对比方案", "Fuse Parked Candidates")}
              </ActionButton>
            </If>
            <ActionButton
              variant={room().parked_compare_run_id ? "outline" : "default"}
              size="sm"
              disabled={busy()}
              testID={"room-implement-" + room().id}
              onPress={() => void implementConclusion()}
            >
              {tr("按此结论实现", "Implement Conclusion")}
            </ActionButton>
            <ActionButton
              variant="ghost"
              size="sm"
              disabled={busy()}
              testID={"room-plan-" + room().id}
              onPress={() => void planFromConclusion()}
            >
              {tr("拆步执行", "Break into Workflow")}
            </ActionButton>
          </View>
        </If>
      </View>
    </View>
  );
}

/**
 * De-boxed 2A Discussion Room inside the right-hand inspector (`ui/panel.tsx` `room` tab, D3 + D4).
 * - All AI turns flow as borderless editorial entries on the left (typographic metadata, zero card-in-card).
 * - Human interjections stand out cleanly on the right with a gentle tinted bubble and highest priority.
 * - Claims Board collapses to a 1-line summary by default so the debate gets maximum vertical room.
 */
export function DiscussionRoomPanel(p: { c: Client }) {
  const { c } = p;
  const note = signal("");
  const sending = signal(false);
  const showBoard = signal(false);
  const showInvite = signal(false);

  const roomId = computed(() => c.activeRoomId());
  const room = computed<DiscussionRoom | undefined>(() => {
    c.flowRevision();
    const id = roomId();
    return id ? v2DiscussionById(id) : undefined;
  });
  const messages = computed<RoomMessage[]>(() => {
    c.flowRevision();
    const id = roomId();
    return id ? v2RoomMessages(id) : [];
  });

  effect(() => {
    const id = roomId();
    if (!id) return;
    void v2DiscussionGet(id)
      .then(() => c.flowRevision.update((n) => n + 1))
      .catch(() => {});
  });

  async function sendInterjection() {
    const id = roomId();
    const body = note().trim();
    if (!id || !body || sending()) return;
    sending.set(true);
    try {
      await v2DiscussionInterject({ room_id: id, content: body });
      note.set("");
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      sending.set(false);
    }
  }

  async function converge(extraRounds?: number) {
    const id = roomId();
    if (!id || sending()) return;
    sending.set(true);
    try {
      await v2DiscussionConverge({
        room_id: id,
        extra_rounds: extraRounds ?? null,
      });
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      sending.set(false);
    }
  }

  async function inviteAgent(agentId: string) {
    const id = roomId();
    if (!id || sending()) return;
    sending.set(true);
    try {
      await v2DiscussionAddParticipant({
        room_id: id,
        agent: {
          agent_id: agentId,
        },
      });
      showInvite.set(false);
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      sending.set(false);
    }
  }

  async function decideTradeoff(tradeoffId: string, optionId: string) {
    const id = roomId();
    if (!id || sending()) return;
    sending.set(true);
    try {
      await v2DiscussionDecideTradeoff({
        room_id: id,
        tradeoff_id: tradeoffId,
        option_id: optionId,
      });
      c.flowRevision.update((n) => n + 1);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      sending.set(false);
    }
  }

  return (
    <If
      when={room()}
      else={
        <Empty
          icon="corner_down_right"
          title={tr("暂无打开的讨论室", "No active discussion room")}
          detail={tr(
            "在任意回合底部点击「找人挑刺」，即可展开多模型结构化讨论室。",
            "Click 'Critique' below any turn to launch a multi-agent discussion room.",
          )}
        />
      }
    >
      {(activeRoom) => {
        const claims = () => activeRoom().claims_board?.entries ?? [];
        const consensusCount = () =>
          claims().filter((cl) => cl.status === "consensus").length;
        const disputeCount = () =>
          claims().filter((cl) => cl.status !== "consensus").length;
        const openTradeoffs = () =>
          (activeRoom().decision_packet?.open_tradeoffs ?? []).filter(
            (item) => !item.chosen_option_id,
          );
        const invitable = () =>
          c
            .agents()
            .filter(
              (a) => !activeRoom().participants.includes(a) && !c.unavailable(a),
            );

        return (
          <View testID="discussion-room-panel" style={{ flex: 1, minHeight: 0 }}>
            {/* Calm Flat Header (Zero pill-in-pill clutter) */}
            <View
              style={{
                paddingHorizontal: 16,
                paddingVertical: 11,
                gap: 7,
                borderBottomWidth: 1,
                borderColor: t().line,
              }}
            >
              <View style={{ ...row, gap: 8, alignItems: "center" }}>
                <Text style={{ ...text(13.5, 600), flex: 1, numberOfLines: 1 }}>
                  {activeRoom().topic}
                </Text>
                <View style={{ ...row, gap: 5, alignItems: "center" }}>
                  <View
                    style={{
                      width: 6,
                      height: 6,
                      borderRadius: radii.round,
                      backgroundColor:
                        activeRoom().status === "awaiting_decision"
                          ? t().warning
                          : activeRoom().status === "running"
                            ? t().primary
                            : t().success,
                    }}
                  />
                  <Text
                    style={text(
                      11.5,
                      520,
                      activeRoom().status === "awaiting_decision" ? t().warning : t().muted,
                    )}
                  >
                    {statusLabel(activeRoom().status)}
                  </Text>
                </View>
              </View>

              <View style={{ ...row, gap: 10, alignItems: "center", flexWrap: "wrap" }}>
                <Each of={activeRoom().participants} key={(id) => id}>
                  {(aid) => (
                    <View style={{ ...row, gap: 5, alignItems: "center" }}>
                      <AgentMark id={aid()} size={13} />
                      <Text style={text(12, 500, t().copy)}>
                        {nameOf(aid())}
                        {aid() === activeRoom().moderator_agent_id
                          ? tr("（主持）", " (Host)")
                          : ""}
                      </Text>
                    </View>
                  )}
                </Each>
                <View style={{ flex: 1 }} />
                <If when={activeRoom().status === "running"}>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID="room-converge"
                    disabled={sending()}
                    onPress={() => void converge()}
                    style={[actionLayout.row, { paddingHorizontal: 6 }]}
                  >
                    <Text style={text(12, 520, t().primary)}>
                      {tr("立即收束", "Converge")}
                    </Text>
                  </ActionButton>
                </If>
                <If when={activeRoom().status !== "running"}>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID="room-extend"
                    disabled={sending()}
                    onPress={() => void converge(3)}
                    style={[actionLayout.row, { paddingHorizontal: 6 }]}
                  >
                    <Text style={muted(12, 500)}>{tr("再辩 3 轮", "+3 Rounds")}</Text>
                  </ActionButton>
                </If>
                <If when={invitable().length > 0}>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID="room-invite-toggle"
                    onPress={() => showInvite.update((v) => !v)}
                    style={[actionLayout.row, { paddingHorizontal: 6 }]}
                  >
                    <Text style={muted(12, 500)}>{tr("+ 拉入", "+ Invite")}</Text>
                  </ActionButton>
                </If>
              </View>

              <If when={showInvite()}>
                <View style={{ ...row, gap: 6, flexWrap: "wrap", paddingTop: 2 }}>
                  <Each of={invitable()} key={(a) => a}>
                    {(aid) => (
                      <Button
                        icon={aid()}
                        label={nameOf(aid())}
                        action={() => void inviteAgent(aid())}
                      />
                    )}
                  </Each>
                </View>
              </If>
            </View>

            {/* Collapsed-by-default 1-Line Claims Board */}
            <If when={claims().length > 0}>
              <View
                style={{
                  borderBottomWidth: 1,
                  borderColor: t().line,
                  backgroundColor: t().fill,
                  paddingHorizontal: 16,
                  paddingVertical: 7,
                  gap: 6,
                }}
              >
                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID="room-claims-toggle"
                  onPress={() => showBoard.update((v) => !v)}
                  style={[actionLayout.row, { ...row, gap: 6, paddingHorizontal: 0 }]}
                >
                  <Icon name="layers" size={12.5} color={t().muted} />
                  <Text style={text(12, 540, t().copy)}>
                    {tr("争议黑板", "Claims Board")}
                  </Text>
                  <Text style={{ ...muted(11.5), flex: 1 }}>
                    {tr(
                      `${consensusCount()} 项共识 · ${disputeCount()} 项争议`,
                      `${consensusCount()} consensus · ${disputeCount()} open`,
                    )}
                  </Text>
                  <Icon name={showBoard() ? "chevron_down" : "chevron_right"} size={12} color={t().muted} />
                </ActionButton>
                <If when={showBoard()}>
                  <View style={{ gap: 6, paddingTop: 2 }}>
                    <Each of={claims()} key={(cl) => cl.id}>
                      {(cl) => (
                        <View style={{ ...row, gap: 8, alignItems: "flex-start" }}>
                          <View
                            style={{
                              width: 6,
                              height: 6,
                              marginTop: 6,
                              borderRadius: radii.round,
                              backgroundColor:
                                cl().status === "consensus"
                                  ? t().success
                                  : cl().status === "refuted"
                                    ? t().danger
                                    : t().warning,
                            }}
                          />
                          <Text style={{ ...text(12, 440, t().copy), flex: 1, lineHeight: 18 }}>
                            {cl().text}
                          </Text>
                        </View>
                      )}
                    </Each>
                  </View>
                </If>
              </View>
            </If>

            {/* 2A Transcript: Flat Borderless AI Stream LEFT · Warm Tinted Human Bubble RIGHT + Soft Bottom Fade */}
            <View style={{ flex: 1, minHeight: 0, position: "relative" }}>
            <Scroll
              style={{ flex: 1, minHeight: 0 }}
              contentStyle={{ paddingHorizontal: 16, paddingTop: 12, paddingBottom: 32, gap: 12 }}
            >
              <Each of={messages()} key={(m) => m.id}>
                {(msg) => {
                  const isHuman = () => msg().sender_kind === "human";
                  const isPass = () => msg().reaction_kind === "pass_badge";
                  const isHost = () =>
                    !isHuman() && msg().agent_id === activeRoom().moderator_agent_id;
                  return (
                    <If
                      when={!isPass()}
                      else={
                        <View
                          style={{
                            ...row,
                            gap: 6,
                            paddingVertical: 2,
                            alignSelf: "flex-start",
                          }}
                        >
                          <Icon name="check" size={12} color={t().muted} />
                          <Text style={muted(11.5)}>
                            {msg().agent_id ? nameOf(msg().agent_id!) : "Agent"} ·{" "}
                            {msg().content_md}
                          </Text>
                        </View>
                      }
                    >
                      <If
                        when={isHuman()}
                        else={
                          <View
                            testID={"room-msg-" + msg().seq}
                            style={{
                              alignSelf: "stretch",
                              gap: 4,
                              paddingBottom: 10,
                              borderBottomWidth: 1,
                              borderColor: t().line,
                            }}
                          >
                            <View style={{ ...row, gap: 6, alignItems: "center" }}>
                              <If when={msg().agent_id}>
                                <AgentMark id={msg().agent_id!} size={15} />
                              </If>
                              <Text style={text(12.5, 600)}>
                                {msg().agent_id
                                  ? nameOf(msg().agent_id!)
                                  : tr("系统", "System")}
                              </Text>
                              <Text style={muted(11.5)}>
                                {[
                                  isHost() ? tr("主持", "Host") : "",
                                  reactionTag(msg().reaction_kind),
                                ]
                                  .filter(Boolean)
                                  .join(" · ")}
                              </Text>
                            </View>

                            <View style={{ paddingLeft: 21 }}>
                              <TextView
                                markdown={msg().content_md}
                                selectable
                                links="report"
                                options={markdownOptions()}
                                styles={markdownStyles(true)}
                              />
                            </View>

                            <If when={msg().evidence_refs.length > 0}>
                              <View style={{ ...row, gap: 6, flexWrap: "wrap", paddingLeft: 21, paddingTop: 2 }}>
                                <Each of={msg().evidence_refs} key={(r) => r}>
                                  {(refStr) => (
                                    <ActionButton
                                      variant="ghost"
                                      size="xs"
                                      onPress={() => openCodeAnchor(c, refStr())}
                                      style={[
                                        actionLayout.row,
                                        {
                                          ...row,
                                          gap: 4,
                                          paddingHorizontal: 6,
                                          paddingVertical: 1,
                                          borderRadius: radii.tag,
                                          backgroundColor: t().fill,
                                        },
                                      ]}
                                    >
                                      <Icon name="files" size={11} color={t().primary} />
                                      <Text
                                        style={{
                                          fontFamily: "Menlo",
                                          fontSize: 11,
                                          color: t().primary,
                                        }}
                                      >
                                        {refStr()}
                                      </Text>
                                    </ActionButton>
                                  )}
                                </Each>
                              </View>
                            </If>
                          </View>
                        }
                      >
                        <View
                          testID={"room-msg-" + msg().seq}
                          style={{
                            alignSelf: "flex-end",
                            maxWidth: "84%",
                            gap: 4,
                            paddingHorizontal: 13,
                            paddingVertical: 9,
                            borderRadius: radii.composer,
                            backgroundColor: t().faint,
                          }}
                        >
                          <Text style={{ ...text(11, 560, t().primary), textAlign: "right" }}>
                            {tr("你的插话", "Your Input")}
                          </Text>
                          <Text style={{ ...text(13, 440, t().ink), lineHeight: 20 }}>
                            {msg().content_md}
                          </Text>
                        </View>
                      </If>
                    </If>
                  );
                }}
              </Each>
            </Scroll>
            <Canvas
              style={{
                position: "absolute",
                bottom: 0,
                left: 0,
                right: 0,
                height: 24,
                pointerEvents: "none",
              }}
              draw={(g, { width: w, height: ch }) => {
                if (w <= 0 || ch <= 0) return;
                const base = t().paper.slice(0, 7);
                const grad = g.createLinearGradient(0, 0, 0, ch);
                grad.addColorStop(0, alphaHex(base, 0));
                grad.addColorStop(0.55, alphaHex(base, 0.72));
                grad.addColorStop(1, alphaHex(base, 1));
                g.fillStyle = grad;
                g.fillRect(0, 0, w, ch);
              }}
            />
            </View>

            {/* Sticky Actionable Trade-off Strip docked right above interjection input */}
            <If when={openTradeoffs().length > 0}>
              <View
                style={{
                  gap: 7,
                  paddingHorizontal: 14,
                  paddingVertical: 10,
                  borderTopWidth: 1,
                  borderColor: t().line,
                  backgroundColor: t().faint,
                }}
              >
                <View style={{ ...row, gap: 6, alignItems: "center" }}>
                  <View
                    style={{
                      width: 6,
                      height: 6,
                      borderRadius: radii.round,
                      backgroundColor: t().warning,
                    }}
                  />
                  <Text style={text(12, 600, t().ink)}>
                    {tr("待拍板权衡", "Open trade-off")}
                  </Text>
                </View>
                <Each of={openTradeoffs()} key={(trItem) => trItem.id}>
                  {(trItem) => (
                    <View style={{ gap: 7 }}>
                      <Text style={{ ...text(12.5, 440, t().copy), lineHeight: 18 }}>
                        {trItem().question}
                      </Text>
                      <View style={{ ...row, gap: 8, flexWrap: "wrap" }}>
                        <Each of={trItem().options} key={(o) => o.id}>
                          {(opt) => (
                            <ActionButton
                              variant="outline"
                              size="sm"
                              testID={"tradeoff-" + trItem().id + "-" + opt().id}
                              disabled={sending()}
                              onPress={() => void decideTradeoff(trItem().id, opt().id)}
                            >
                              {opt().label}
                            </ActionButton>
                          )}
                        </Each>
                      </View>
                    </View>
                  )}
                </Each>
              </View>
            </If>

            {/* Bottom Dedicated Room Interjection Composer (Preempt <500ms) */}
            <View
              style={{
                paddingHorizontal: 14,
                paddingVertical: 10,
                gap: 8,
                borderTopWidth: 1,
                borderColor: t().line,
                backgroundColor: t().paper,
              }}
            >
              <Textarea
                testID="room-interject-input"
                accessibilityLabel={tr("在讨论室插话", "Interject in discussion room")}
                value={note()}
                onChange={({ value }) => note.set(value)}
                submitBehavior="newline"
                placeholder={tr(
                  "输入新约束、裁决或追问（立即抢占发言权）…",
                  "Add a constraint, tie-breaker, or question (preempts immediately)…",
                )}
                style={formField(48, true)}
              />
              <View style={{ ...row, justifyContent: "space-between", gap: 8 }}>
                <Text style={muted(11.5)}>
                  {tr(
                    "你的插话居右并拥有最高优先级",
                    "Your interjection appears right with top priority",
                  )}
                </Text>
                <ActionButton
                  variant="default"
                  size="sm"
                  testID="room-interject-send"
                  disabled={!note().trim() || sending()}
                  loading={sending()}
                  onPress={() => void sendInterjection()}
                >
                  {tr("插话", "Interject")}
                </ActionButton>
              </View>
            </View>
          </View>
        );
      }}
    </If>
  );
}
