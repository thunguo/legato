import { Button as ActionButton, Popover } from "nsh-longbridge";
import { Scroll, View, Text } from "nsh";
import { actionLayout, radii } from "./design";
import { type Client, nameOf } from "./client";
import { AgentMark } from "./agentMark";
import { tr } from "./i18n/index.ts";
import { levelName, modelFor, modelSummary, seatAlias } from "./workbench";
import { Icon, motion, muted, row, singleLine, text, theme as t } from "./common";

const rowStyle = {
  ...row,
  height: 28,
  paddingHorizontal: 8,
  gap: 6,
  borderRadius: radii.inner,
} as const;

export function SeatChips(p: { c: Client }) {
  const { c } = p;
  const seats = () => c.called();
  function rewrite(seat: { harness: string; label: string; start: number; end: number }, n: number) {
    const token = "@" + seatAlias(seat.harness, seat.label) + (n > 1 ? " " + n : "");
    const value = c.draft();
    c.draft.set(value.slice(0, seat.start) + token + value.slice(seat.end));
  }
  return (
    <View style={{ ...row, gap: 6, flexWrap: "wrap", paddingHorizontal: 4, paddingBottom: 4 }}>
      <Each of={seats()}>
        {(seat) => {
          const title = () => seat().label + (seat().n > 1 ? " " + seat().n : "");
          const summary = () =>
            modelSummary(
              [{ harness: seat().harness, model: seat().model, effort: seat().effort, access: "read" }],
              c.catalog(),
              " · ",
            );
          const caption = () =>
            seat().ambiguous
              ? tr("选择是哪一位", "Choose instance")
              : [summary(), seat().once ? tr("仅本轮", "This turn") : ""].filter(Boolean).join(" · ");
          const models = () => [
            { id: "", title: tr("跟随本机配置", "Local Default"), levels: [] as string[] },
            ...(c.catalog()[seat().harness] || []),
          ];
          const known = () => {
            const members = c.multi()
              ? c.team().filter((item) => item.harness === seat().harness).length
              : c.target() === seat().harness
                ? 1
                : 0;
            return Math.max(members, 2);
          };
          const current = () => modelFor({ harness: seat().harness, model: seat().model }, c.catalog());
          const effortChoices = () => {
            const lvls = current()?.levels || [];
            return lvls.length ? ["", ...lvls] : [];
          };
          return (
            <Popover
              placement="top"
              align="start"
              trigger={
                <ActionButton
                  variant="ghost"
                  size="xs"
                  testID={"seat-" + seat().harness + "-" + (seat().n || 0)}
                  accessibilityLabel={title() + " " + caption()}
                  style={[
                    actionLayout.row,
                    {
                      ...row,
                      height: 26,
                      paddingHorizontal: 8,
                      gap: 5,
                      borderRadius: radii.button,
                      backgroundColor: t().fill,
                      borderWidth: 1,
                      borderColor: seat().ambiguous ? t().warningBorder : t().line,
                      ...motion(90),
                    },
                  ]}
                  hoverStyle={{ backgroundColor: t().hover, borderColor: t().border }}
                >
                  <AgentMark id={seat().harness} size={13} />
                  <Text style={text(12, 560, t().ink)}>{title()}</Text>
                  <If when={caption()}>
                    <Text style={seat().ambiguous ? text(11.5, 500, t().warning) : muted(11.5)}>
                      {caption()}
                    </Text>
                  </If>
                  <Icon name="chevron_down" size={10.5} color={t().muted} />
                </ActionButton>
              }
            >
              <View style={{ width: 272 }}>
                <View
                  style={{
                    ...row,
                    gap: 7,
                    paddingHorizontal: 10,
                    paddingVertical: 8,
                    borderBottomWidth: 1,
                    borderColor: t().line,
                  }}
                >
                  <AgentMark id={seat().harness} size={14} />
                  <Text style={{ ...text(12.5, 600, t().ink), flex: 1, numberOfLines: 1 }}>{title()}</Text>
                  <If when={!seat().ambiguous}>
                    <Text style={muted(11)}>
                      {seat().once ? tr("仅本轮", "This turn") : tr("记住偏好", "Saved")}
                    </Text>
                  </If>
                </View>

                <If
                  when={seat().ambiguous}
                  else={
                    <View>
                      <View style={{ paddingHorizontal: 10, paddingTop: 7, paddingBottom: 3 }}>
                        <Text style={muted(11, 520)}>{tr("模型", "Model")}</Text>
                      </View>
                      <Scroll
                        style={{ maxHeight: 196 }}
                        contentStyle={{ paddingHorizontal: 4, paddingBottom: 5, gap: 1 }}
                      >
                        <Each of={models()}>
                          {(model) => {
                            const isSelected = () => (seat().model || "") === model().id;
                            const label = () =>
                              model().id === "default" && /^Default/i.test(model().title)
                                ? tr("执行者推荐", "Recommended")
                                : singleLine(model().title);
                            return (
                              <ActionButton
                                variant="ghost"
                                size="sm"
                                testID={"seat-model-" + seat().harness + "-" + (model().id || "default")}
                                accessibilityLabel={label()}
                                selected={isSelected()}
                                onPress={() => c.tuneSeat(seat().harness, seat().n || 1, { model: model().id })}
                                style={[
                                  actionLayout.row,
                                  {
                                    ...rowStyle,
                                    backgroundColor: isSelected() ? t().hover : "transparent",
                                  },
                                ]}
                                hoverStyle={{ backgroundColor: t().hover }}
                              >
                                <Text
                                  style={{
                                    ...text(12, isSelected() ? 560 : 450, t().ink),
                                    flex: 1,
                                    numberOfLines: 1,
                                  }}
                                >
                                  {label()}
                                </Text>
                                <If when={isSelected()}>
                                  <Icon name="check" size={13} color={t().primary} />
                                </If>
                              </ActionButton>
                            );
                          }}
                        </Each>
                      </Scroll>

                      <If when={effortChoices().length > 0}>
                        <View
                          style={{
                            gap: 6,
                            paddingHorizontal: 10,
                            paddingVertical: 8,
                            borderTopWidth: 1,
                            borderColor: t().line,
                          }}
                        >
                          <Text style={muted(11, 520)}>{tr("推理强度", "Reasoning Effort")}</Text>
                          <View style={{ ...row, gap: 5, flexWrap: "wrap" }}>
                            <Each of={effortChoices()}>
                              {(level) => {
                                const isSelected = () => (seat().effort || "") === level();
                                const label = () => levelName(level());
                                return (
                                  <ActionButton
                                    variant="ghost"
                                    size="xs"
                                    testID={"seat-effort-" + (level() || "default")}
                                    accessibilityLabel={label()}
                                    selected={isSelected()}
                                    onPress={() =>
                                      c.tuneSeat(seat().harness, seat().n || 1, { effort: level() })
                                    }
                                    style={[
                                      actionLayout.row,
                                      {
                                        height: 24,
                                        paddingHorizontal: 9,
                                        borderRadius: radii.round,
                                        borderWidth: 1,
                                        borderColor: isSelected() ? t().primaryBorder : t().line,
                                        backgroundColor: isSelected() ? t().faint : t().fill,
                                      },
                                    ]}
                                    hoverStyle={{
                                      backgroundColor: isSelected() ? t().faint : t().hover,
                                      borderColor: isSelected() ? t().primaryBorder : t().border,
                                    }}
                                  >
                                    <Text
                                      style={text(
                                        11.5,
                                        isSelected() ? 600 : 460,
                                        isSelected() ? t().primary : t().copy,
                                      )}
                                    >
                                      {label()}
                                    </Text>
                                  </ActionButton>
                                );
                              }}
                            </Each>
                          </View>
                        </View>
                      </If>

                      <View
                        style={{
                          ...row,
                          gap: 8,
                          paddingHorizontal: 10,
                          paddingVertical: 8,
                          borderTopWidth: 1,
                          borderColor: t().line,
                        }}
                      >
                        <Text style={{ ...muted(11.5), flex: 1, numberOfLines: 1 }}>
                          {seat().once
                            ? tr("仅对本轮生效", "Applies to this turn only")
                            : tr("记住为默认配置", "Saved as default")}
                        </Text>
                        <ActionButton
                          variant="ghost"
                          size="xs"
                          testID={"seat-once-" + seat().harness}
                          onPress={() =>
                            c.tuneSeat(seat().harness, seat().n || 1, { once: !seat().once })
                          }
                          style={[
                            actionLayout.row,
                            {
                              height: 24,
                              paddingHorizontal: 8,
                              borderRadius: radii.button,
                              borderWidth: 1,
                              borderColor: seat().once ? t().primaryBorder : t().line,
                              backgroundColor: seat().once ? t().faint : t().fill,
                            },
                          ]}
                          hoverStyle={{ backgroundColor: seat().once ? t().faint : t().hover }}
                        >
                          <Text
                            style={text(
                              11.5,
                              540,
                              seat().once ? t().primary : t().copy,
                            )}
                          >
                            {seat().once ? tr("改为记住", "Remember") : tr("只这一轮", "This turn only")}
                          </Text>
                        </ActionButton>
                      </View>
                    </View>
                  }
                >
                  <View style={{ padding: 4, gap: 1 }}>
                    <Text style={{ ...muted(11, 520), paddingHorizontal: 8, paddingVertical: 4 }}>
                      {tr("会话中存在多位同名执行者", "Multiple matching agents in chat")}
                    </Text>
                    <Each of={Array.from({ length: known() }, (_, i) => i + 1)}>
                      {(n) => (
                        <ActionButton
                          variant="ghost"
                          size="sm"
                          testID={"seat-pick-" + n()}
                          accessibilityLabel={nameOf(seat().harness) + " " + n()}
                          onPress={() => rewrite(seat(), n())}
                          style={[actionLayout.row, rowStyle]}
                          hoverStyle={{ backgroundColor: t().hover }}
                        >
                          <AgentMark id={seat().harness} size={13} />
                          <Text style={{ ...text(12, 460, t().ink), flex: 1 }}>
                            {nameOf(seat().harness) + " " + n()}
                          </Text>
                        </ActionButton>
                      )}
                    </Each>
                    <View style={{ height: 1, backgroundColor: t().line, marginVertical: 4, marginHorizontal: 6 }} />
                    <ActionButton
                      variant="ghost"
                      size="sm"
                      testID="seat-new"
                      onPress={() => rewrite(seat(), known() + 1)}
                      style={[actionLayout.row, rowStyle]}
                      hoverStyle={{ backgroundColor: t().hover }}
                    >
                      <Icon name="plus" size={13} color={t().primary} />
                      <Text style={text(12, 520, t().primary)}>{tr("再开一个", "Open another")}</Text>
                    </ActionButton>
                  </View>
                </If>
              </View>
            </Popover>
          );
        }}
      </Each>
    </View>
  );
}
