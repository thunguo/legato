import { actionLayout } from "./design";
import { Button as ActionButton, Dialog, DialogContent, Input } from "nsh-longbridge";
import { List, Text, View, computed, effect, keymap, signal, windowSize, type ListRef } from "nsh";
import { type Client, nameOf } from "./client";
import { tr } from "./i18n/index.ts";
import { Icon, muted, row, text, theme as t } from "./common";

export function Outline(p: { c: Client }) {
  const { c } = p;
  return (
    <ActionButton
      variant="ghost"
      size="sm"
      testID="outline"
      onPress={() => c.launcher.set("outline")}
      tooltip={tr("会话目录", "Thread Outline")}
      accessibilityLabel={tr("会话目录", "Thread Outline")}
      style={[actionLayout.row, { ...row, height: 26, gap: 4, paddingHorizontal: 6 }]}
    >
      <Text style={muted(12)}>{tr(`${c.stream().length} 轮`, `${c.stream().length} turns`)}</Text>
      <Icon name="chevron_down" size={11} />
    </ActionButton>
  );
}

/**
 * Native Dialog-backed Thread Outline with focus trap & Escape restore.
 */
export function OutlinePanel(p: { c: Client }) {
  const { c } = p,
    close = () => c.launcher.set("");
  let list: ListRef | undefined;
  const query = signal(""),
    choice = signal(0),
    composing = signal(false);
  const turns = computed(() =>
    c.stream().map((v, i) => ({
      index: i + 1,
      id: v.turn,
      label: (v.options.submitted || v.prompt)
        .split("\n\n[Legato 附件 · ")[0]
        .replace(/\s+/g, " ")
        .slice(0, 140),
      by: nameOf(v.harness),
    })),
  );
  const matches = computed(() => {
    const q = query().toLowerCase().trim();
    if (!q) return turns();
    return turns().filter((v) =>
      /^#?\d+$/.test(q)
        ? String(v.index) === q.replace("#", "")
        : (v.label + " " + v.by).toLowerCase().includes(q),
    );
  });
  function move(i: number) {
    const next = Math.max(0, Math.min(i, matches().length - 1));
    choice.set(next);
    if (matches().length) list?.scrollToIndex({ index: next, viewPosition: 0.45, animated: false });
  }
  function jump(i: number) {
    const item = matches()[i];
    if (!item || composing()) return;
    close();
    c.jumpTurn(c.sid(), item.id);
  }
  effect(() => {
    if (composing()) return;
    return keymap.bind({ escape: close, up: () => move(choice() - 1), down: () => move(choice() + 1) }, { when: "always", forFocus: true });
  });
  return (
    <Dialog
      accessibilityLabel={tr("会话目录", "Thread Outline")}
      closeOnEscape={!composing()}
      open
      onOpenChange={(e) => {
        if (!e.open) close();
      }}
    >
      <DialogContent placement="top" showCloseButton={false} style={{ width: Math.min(windowSize().width - 30, 520), padding: 6 }}>
        <View style={{ ...row, height: 38, gap: 7, paddingHorizontal: 9, borderBottomWidth: 1, borderColor: t().line }}>
          <Icon name="search" size={15} color={t().muted} />
          <Input
            accessibilityLabel={tr("筛选问题或输入轮次", "Filter turns or enter #")}
            cleanable={false}
            testID="outline-query"
            autoFocus
            autoCorrect={false}
            value={query()}
            placeholder={tr("筛选问题或输入轮次…", "Filter turns or enter #…")}
            onCompositionChange={(e) => composing.set(e.composing)}
            onChange={(e) => {
              query.set(e.value);
              move(0);
            }}
            onSubmit={() => jump(choice())}
            style={{ ...text(13.5), backgroundColor: "transparent", borderWidth: 0, padding: 0, flex: 1 }}
          />
          <Text style={muted(12)}>{tr(`${matches().length} 轮`, `${matches().length} turns`)}</Text>
        </View>
        <If when={matches().length} else={<Text style={{ ...muted(13), margin: 16 }}>{tr("没有匹配的轮次", "No matching turns")}</Text>}>
          <List
            ref={(v) => (list = v)}
            each={matches()}
            keyExtractor={(v) => String(v.id)}
            estimatedItemSize={38}
            style={{ height: Math.min(matches().length * 38, 380, windowSize().height - 186) }}
          >
            {(v, i) => (
              <ActionButton
                variant="ghost"
                size="sm"
                testID={"outline-turn-" + v().id}
                onPress={() => jump(i())}
                selected={choice() === i()}
                style={[actionLayout.row, { ...row, gap: 9, height: 38, paddingHorizontal: 9, backgroundColor: choice() === i() ? t().faint : "transparent" }]}
              >
                <Text style={{ fontFamily: "Menlo", fontSize: 11.5, color: t().muted }}>{v().index}</Text>
                <Text style={{ ...text(13), flex: 1, numberOfLines: 1 }}>{v().label}</Text>
                <Text style={muted(11.5)}>{v().by}</Text>
              </ActionButton>
            )}
          </List>
        </If>
      </DialogContent>
    </Dialog>
  );
}
