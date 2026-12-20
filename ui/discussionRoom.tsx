import { Badge, Button as ActionButton, Spinner, Textarea } from "nsh-longbridge";
import { View, Text, Scroll, signal, computed, effect } from "nsh";
import type { DiscussionRoom, RoomMessage } from "./generated/protocol.ts";
import { actionLayout, design, markdownOptions, markdownStyles, radii } from "./design";
import { AgentMark } from "./agentMark";
import { Button, Empty, Icon, IconButton, muted, row, text, theme as t } from "./common";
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
      return tr("你的插话", "Your Input");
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
 * Compact Discuss Room summary card embedded directly in the main chat timeline (D3).
 * Clicking "展开讨论室" opens the full 2A room in the right-hand work panel (`panel.tsx`).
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

  return (
    <View
      testID={"discuss-card-" + room().id}
      style={{
        gap: 10,
        paddingHorizontal: 14,
        paddingVertical: 12,
        borderRadius: radii.sheet,
        borderWidth: 1,
        borderColor:
          room().status === "running" || room().status === "awaiting_decision"
            ? t().primary + "44"
            : t().line,
        backgroundColor: t().fill,
      }}
    >
      <View style={{ ...row, gap: 8, flexWrap: "wrap" }}>
        <If
          when={room().status === "running"}
          else={
            <Icon
              name={room().status === "awaiting_decision" ? "circle_help" : "check"}
              size={14}
              color={room().status === "awaiting_decision" ? t().warning : t().success}
            />
          }
        >
          <Spinner size="sm" />
        </If>
        <Text style={{ ...text(13, 600), flex: 1, minWidth: 120, numberOfLines: 1 }}>
          {statusLabel(room().status)} ·{" "}
          {room()
            .participants.map((id) => nameOf(id))
            .join(" / ")}
        </Text>
        <Badge variant="outline">
          {tr(`${effectiveMessages().length} 条发言`, `${effectiveMessages().length} msgs`)}
        </Badge>
        <ActionButton
          variant="ghost"
          size="xs"
          testID={"open-room-" + room().id}
          onPress={() => c.openDiscussionRoom(room().id)}
          style={[actionLayout.row, { ...row, gap: 4, paddingHorizontal: 6 }]}
        >
          <Text style={text(12, 550, t().primary)}>
            {tr("展开讨论室", "Open Room")}
          </Text>
          <Icon name="external_link" size={12} color={t().primary} />
        </ActionButton>
      </View>

      <If when={packet()?.summary_md}>
        <Text style={{ ...text(13, 430, t().copy), lineHeight: 20, numberOfLines: 3 }}>
          {packet()?.summary_md}
        </Text>
      </If>

      <If when={(packet()?.evidence_anchors?.length ?? 0) > 0}>
        <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
          <Each of={(packet()?.evidence_anchors ?? []).slice(0, 4)} key={(a) => a}>
            {(anchor) => (
              <ActionButton
                variant="outline"
                size="xs"
                onPress={() => openCodeAnchor(c, anchor())}
              >
                <Text style={{ fontFamily: "Menlo", fontSize: 11 }}>{anchor()}</Text>
              </ActionButton>
            )}
          </Each>
        </View>
      </If>

      <If when={openTradeoffs().length > 0}>
        <View
          style={{
            gap: 8,
            paddingTop: 8,
            borderTopWidth: 1,
            borderColor: t().line,
          }}
        >
          <Each of={openTradeoffs()} key={(item) => item.id}>
            {(tradeoff) => (
              <View style={{ gap: 6 }}>
                <Text style={text(12.5, 560, t().ink)}>
                  {tr("待拍板权衡：", "Decision needed: ")}
                  {tradeoff().question}
                </Text>
                <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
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

      <If when={room().status === "settled" && openTradeoffs().length === 0}>
        <View
          style={{
            ...row,
            gap: 8,
            flexWrap: "wrap",
            paddingTop: 6,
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
  );
}

/**
 * Full 2A Discussion Room inside the right-hand work panel (`ui/panel.tsx` `room` tab, D3 + D4).
 * - All AI members (host + participants) on the LEFT with avatar, role badge, and clickable `file:line` anchors.
 * - Human interjections ALWAYS on the RIGHT with highest preempt priority.
 */
export function DiscussionRoomPanel(p: { c: Client }) {
  const { c } = p;
  const note = signal("");
  const sending = signal(false);
  const showBoard = signal(true);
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
            {/* Top Member & Control Strip */}
            <View
              style={{
                paddingHorizontal: 14,
                paddingVertical: 10,
                gap: 8,
                borderBottomWidth: 1,
                borderColor: t().line,
              }}
            >
              <View style={{ ...row, gap: 8, flexWrap: "wrap" }}>
                <Text style={{ ...text(13, 600), flex: 1, numberOfLines: 1 }}>
                  {activeRoom().topic}
                </Text>
                <Badge
                  variant={
                    activeRoom().status === "running"
                      ? "default"
                      : activeRoom().status === "awaiting_decision"
                        ? "outline"
                        : "secondary"
                  }
                >
                  {statusLabel(activeRoom().status)}
                </Badge>
              </View>

              <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
                <Each of={activeRoom().participants} key={(id) => id}>
                  {(aid) => (
                    <View
                      style={{
                        ...row,
                        gap: 5,
                        paddingHorizontal: 8,
                        paddingVertical: 3,
                        borderRadius: radii.round,
                        backgroundColor: t().fill,
                        borderWidth: 1,
                        borderColor:
                          aid() === activeRoom().moderator_agent_id ? t().primary + "55" : t().line,
                      }}
                    >
                      <AgentMark id={aid()} size={13} />
                      <Text style={text(11.5, 520)}>{nameOf(aid())}</Text>
                      <If when={aid() === activeRoom().moderator_agent_id}>
                        <Text style={text(10.5, 540, t().primary)}>
                          {tr("主持", "Host")}
                        </Text>
                      </If>
                    </View>
                  )}
                </Each>
                <View style={{ flex: 1 }} />
                <If when={activeRoom().status === "running"}>
                  <ActionButton
                    variant="outline"
                    size="xs"
                    testID="room-converge"
                    disabled={sending()}
                    onPress={() => void converge()}
                  >
                    {tr("立即收束", "Converge Now")}
                  </ActionButton>
                </If>
                <If when={activeRoom().status !== "running"}>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID="room-extend"
                    disabled={sending()}
                    onPress={() => void converge(3)}
                  >
                    {tr("再辩 3 轮", "+3 Rounds")}
                  </ActionButton>
                </If>
                <If when={invitable().length > 0}>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID="room-invite-toggle"
                    onPress={() => showInvite.update((v) => !v)}
                  >
                    {tr("+ 拉入", "+ Invite")}
                  </ActionButton>
                </If>
              </View>

              <If when={showInvite()}>
                <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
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

            {/* Collapsible Claims Board */}
            <If when={claims().length > 0}>
              <View
                style={{
                  borderBottomWidth: 1,
                  borderColor: t().line,
                  backgroundColor: t().fill,
                  paddingHorizontal: 14,
                  paddingVertical: 8,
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
                  <Icon name="layers" size={13} color={t().primary} />
                  <Text style={{ ...text(12, 560), flex: 1 }}>
                    {tr(
                      `争议黑板（${claims().length} 项）`,
                      `Claims Board (${claims().length})`,
                    )}
                  </Text>
                  <Icon name={showBoard() ? "chevron_down" : "chevron_right"} size={12} />
                </ActionButton>
                <If when={showBoard()}>
                  <View style={{ gap: 5 }}>
                    <Each of={claims()} key={(cl) => cl.id}>
                      {(cl) => (
                        <View style={{ ...row, gap: 6, alignItems: "flex-start" }}>
                          <Badge
                            variant={
                              cl().status === "consensus"
                                ? "secondary"
                                : cl().status === "refuted"
                                  ? "destructive"
                                  : "outline"
                            }
                          >
                            {cl().status === "consensus"
                              ? tr("共识", "Consensus")
                              : cl().status === "refuted"
                                ? tr("已证伪", "Refuted")
                                : tr("争议", "Dispute")}
                          </Badge>
                          <Text style={{ ...text(12, 440, t().copy), flex: 1, lineHeight: 17 }}>
                            {cl().text}
                          </Text>
                        </View>
                      )}
                    </Each>
                  </View>
                </If>
              </View>
            </If>

            {/* 2A Room Transcript: All AI LEFT, Human ALWAYS RIGHT (D4) */}
            <Scroll
              style={{ flex: 1, minHeight: 0 }}
              contentStyle={{ paddingHorizontal: 14, paddingVertical: 14, gap: 12 }}
            >
              <Each of={messages()} key={(m) => m.id}>
                {(msg) => {
                  const isHuman = () => msg().sender_kind === "human";
                  const isPass = () => msg().reaction_kind === "pass_badge";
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
                      <View
                        testID={"room-msg-" + msg().seq}
                        style={{
                          alignSelf: isHuman() ? "flex-end" : "flex-start",
                          maxWidth: isHuman() ? "84%" : "94%",
                          gap: 6,
                          paddingHorizontal: 12,
                          paddingVertical: 10,
                          borderRadius: radii.sheet,
                          borderWidth: 1,
                          borderColor: isHuman() ? t().primary + "44" : t().line,
                          backgroundColor: isHuman() ? t().faint : t().raised,
                        }}
                      >
                        <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
                          <If when={!isHuman() && msg().agent_id}>
                            <AgentMark id={msg().agent_id!} size={14} />
                          </If>
                          <Text style={text(12, 600)}>
                            {isHuman()
                              ? tr("你", "You")
                              : msg().agent_id
                                ? nameOf(msg().agent_id!)
                                : tr("系统", "System")}
                          </Text>
                          <If
                            when={
                              !isHuman() &&
                              msg().agent_id === activeRoom().moderator_agent_id
                            }
                          >
                            <Badge variant="secondary">{tr("主持", "Host")}</Badge>
                          </If>
                          <Badge variant="outline">{reactionTag(msg().reaction_kind)}</Badge>
                        </View>

                        <Text style={{ ...text(13, 420, t().ink), lineHeight: 20 }}>
                          {msg().content_md}
                        </Text>

                        <If when={msg().evidence_refs.length > 0}>
                          <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
                            <Each of={msg().evidence_refs} key={(r) => r}>
                              {(refStr) => (
                                <ActionButton
                                  variant="ghost"
                                  size="xs"
                                  onPress={() => openCodeAnchor(c, refStr())}
                                  style={[
                                    actionLayout.row,
                                    {
                                      paddingHorizontal: 7,
                                      paddingVertical: 2,
                                      gap: 4,
                                      borderRadius: radii.tag,
                                      backgroundColor: t().fill,
                                      borderWidth: 1,
                                      borderColor: t().line,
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
                    </If>
                  );
                }}
              </Each>

              {/* Inline 1-Click Trade-off Decision inside Room */}
              <If when={openTradeoffs().length > 0}>
                <View
                  style={{
                    gap: 8,
                    padding: 12,
                    borderRadius: radii.sheet,
                    borderWidth: 1,
                    borderColor: t().warning + "55",
                    backgroundColor: t().fill,
                  }}
                >
                  <Text style={text(12.5, 600, t().ink)}>
                    {tr("请拍板以下分歧项", "Resolve open trade-offs")}
                  </Text>
                  <Each of={openTradeoffs()} key={(trItem) => trItem.id}>
                    {(trItem) => (
                      <View style={{ gap: 6 }}>
                        <Text style={text(12.5, 480, t().copy)}>{trItem().question}</Text>
                        <View style={{ ...row, gap: 6, flexWrap: "wrap" }}>
                          <Each of={trItem().options} key={(o) => o.id}>
                            {(opt) => (
                              <ActionButton
                                variant="default"
                                size="sm"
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
            </Scroll>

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
                style={formField(54, true)}
              />
              <View style={{ ...row, justifyContent: "space-between", gap: 8 }}>
                <Text style={muted(11.5)}>
                  {tr(
                    "AI 观点居左 · 你的插话居右并拥有最高优先级",
                    "AI left · Your interjection right with top priority",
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
