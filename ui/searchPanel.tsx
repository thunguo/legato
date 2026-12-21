import { radii, actionLayout } from "./design";
import { Button as ActionButton, Input, Kbd, type InputRef } from "nsh-longbridge";
import { batch, linkedSignal, View, Text, Scroll, signal, computed, effect, cleanup, keymap, windowSize, type ViewRef, type Signal } from "nsh";
import { Icon, IconButton, Button, Hint, theme as t, row, center, text, muted, motion, singleLine, tabular } from "./common";
import { AgentMark } from "./agentMark";
import { tr } from "./i18n/index.ts";
import type { IconName } from "./icons";
import { Selector } from "./navigationMenu";

export type SearchItem = {
  id: string;
  title: string;
  kind: string;
  run: () => void;
  path?: string;
  detail?: string;
  icon?: IconName;
  agentId?: string;
  shortcut?: string;
};

const symbols: Record<string, string> = {
  project: "folder",
  session: "clock_3",
  message: "corner_down_right",
  file: "files",
  collab: "workflow",
};

const structuralKinds = new Set(["project", "session", "message", "file", "collab"]);
const groupKey = (kind: string) => (structuralKinds.has(kind) ? kind : "command");

function scopeLabel(scope: string): string {
  switch (scope) {
    case "all":
      return tr("全部", "All");
    case "command":
      return tr("命令", "Commands");
    case "session":
      return tr("会话", "Chats");
    case "project":
      return tr("项目", "Projects");
    case "message":
      return tr("消息", "Messages");
    case "collab":
      return tr("协同", "Collab");
    case "file":
      return tr("文件", "Files");
    default:
      return scope;
  }
}

// Keep results through retries of the same query. Stale requests own neither results nor errors.
export function lookup<T>(query: () => string, load: (q: string) => Promise<T[]>, delay = 180) {
  const term = computed(() => query().trim()),
    attempt = signal(0);
  const values = linkedSignal<T[]>(() => {
    term();
    return [];
  });
  const busy = linkedSignal(() => {
    attempt();
    return !!term();
  });
  const failed = linkedSignal(() => {
    term();
    attempt();
    return false;
  });
  effect(() => {
    const q = term();
    attempt();
    if (!q) return;
    let live = true;
    const timer = setTimeout(async () => {
      try {
        const response = await load(q);
        if (live) values.set(response);
      } catch {
        if (live) failed.set(true);
      } finally {
        if (live) busy.set(false);
      }
    }, delay);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  });
  return { values, busy, failed, retry: () => attempt.update((n) => n + 1) };
}

type Props = {
  id: string;
  placeholder: string;
  query: Signal<string>;
  items: SearchItem[];
  close: () => void;
  nested?: (busy: boolean) => void;
  empty?: string;
  busy?: boolean;
  error?: string;
  retry?: () => void;
  scopes?: string[];
  maxHeight?: number;
};

export function SearchPanel(p: Props) {
  const choosing = signal(false);
  const scope = signal("all"),
    composing = signal(false),
    narrow = signal(false);
  function nesting(ime: boolean, menu: boolean) {
    composing.set(ime);
    choosing.set(menu);
    p.nested?.(ime || menu);
  }
  const refs = new Map<string, ViewRef>();
  let input: InputRef | undefined,
    frame = 0;
  const rows = computed(() => {
    const groups = new Map<string, SearchItem[]>();
    for (const v of p.items) {
      const name = groupKey(v.kind);
      if (scope() !== "all" && scope() !== name) continue;
      if (!groups.has(name)) groups.set(name, []);
      groups.get(name)!.push(v);
    }
    return [...groups].flatMap(([name, items]) => items.map((v, i) => ({ v, header: i === 0 ? scopeLabel(name) : "" })));
  });
  const chosen = linkedSignal(() => {
    scope();
    p.query();
    return "";
  });
  const index = computed(() => Math.max(0, rows().findIndex((item) => item.v.id === chosen())));
  const current = () => rows()[index()]?.v;
  const height = computed(() =>
    Math.min(
      p.maxHeight ?? Math.max(80, Math.min(400, windowSize().height - (p.error ? 295 : 250))),
      rows().reduce((sum, item) => sum + (item.header ? 25 : 0) + (item.v.detail ? 52 : 38), 0),
    ),
  );
  effect(() => {
    const match = current();
    cancelAnimationFrame(frame);
    if (match) frame = requestAnimationFrame(() => refs.get(match.id)?.reveal({ vertical: "nearest", animated: false }));
  });
  cleanup(() => cancelAnimationFrame(frame));
  function move(d: number) {
    const hit = rows()[Math.max(0, Math.min(rows().length - 1, index() + d))];
    if (hit) chosen.set(hit.v.id);
  }
  function run(item?: SearchItem) {
    if (!item || composing()) return;
    p.close();
    item.run();
  }
  function clear() {
    batch(() => {
      p.query.set("");
      scope.set("all");
      chosen.set("");
    });
    input?.focus();
  }
  effect(() => {
    if (composing() || choosing()) return;
    return keymap.bind({ escape: () => p.close(), up: () => move(-1), down: () => move(1) }, { when: "always", forFocus: true });
  });
  function Result(q: { item: SearchItem; i: number }) {
    const v = () => q.item;
    const selected = () => current()?.id === v().id;
    return (
      <View
        role="option"
        testID={"palette-" + q.i}
        focusable={false}
        ref={(node) => {
          const id = v().id;
          refs.set(id, node);
          cleanup(() => refs.delete(id));
        }}
        accessibilityLabel={[v().title, v().detail, v().kind].filter(Boolean).join(" · ")}
        accessibilityState={{ selected: selected() }}
        tooltip={<Hint label={v().path || v().title} />}
        onPress={() => run(v())}
        style={{
          ...row,
          height: v().detail ? 52 : 38,
          gap: 10,
          paddingHorizontal: 11,
          borderRadius: radii.field,
          overflow: "hidden",
          backgroundColor: selected() ? t().faint : "transparent",
          ...motion(90),
        }}
        hoverStyle={{ backgroundColor: selected() ? t().faint : t().hover }}
      >
        <If when={v().agentId} else={<Icon name={v().icon || symbols[v().kind] || "arrow_right"} size={15} color={selected() ? t().primary : t().muted} />}>
          <AgentMark id={v().agentId!} size={16} />
        </If>
        <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
          <Text style={{ ...text(13.5, selected() ? 560 : 440), numberOfLines: 1 }}>{singleLine(v().title)}</Text>
          <If when={v().detail}>
            <Text style={{ ...muted(12), numberOfLines: 1 }}>{singleLine(v().detail)}</Text>
          </If>
        </View>
        <If
          when={v().shortcut}
          else={
            <If when={groupKey(v().kind) === "command" || (v().path && v().kind === "session")}>
              <Text style={{ ...muted(11.5), maxWidth: narrow() ? 74 : 145, numberOfLines: 1 }}>
                {v().path?.split("/").filter(Boolean).at(-1) || v().kind}
              </Text>
            </If>
          }
        >
          <Kbd>{v().shortcut!}</Kbd>
        </If>
        <Text style={{ ...text(13, 500, t().primary), display: selected() ? "flex" : "none" }}>↵</Text>
      </View>
    );
  }
  return (
    <View
      testID="search-panel"
      role="region"
      accessibilityLabel={p.placeholder}
      onLayout={(e) => narrow.set(e.bounds.size.width < 414)}
      style={{ width: "100%", maxWidth: 568, padding: 4 }}
    >
      <View style={{ ...row, gap: 7, height: 48, paddingHorizontal: 9, borderBottomWidth: 1, borderColor: t().line, marginBottom: 4 }}>
        <Icon name="search" size={16} color={t().muted} />
        <Input
          cleanable={false}
          variant="unstyled"
          ref={(v) => (input = v)}
          testID={p.id}
          accessibilityLabel={p.placeholder}
          accessibilityActiveDescendant={refs.get(current()?.id || "")}
          autoFocus
          autoCorrect={false}
          value={p.query()}
          onCompositionChange={(e) => nesting(e.composing, choosing())}
          onChange={(e) => p.query.set(e.value)}
          onSubmit={() => run(current())}
          placeholder={narrow() ? tr("搜索", "Search") : p.placeholder}
          style={{ ...text(narrow() ? 14 : 15), height: 38, flex: 1, minWidth: 0, backgroundColor: "transparent", borderWidth: 0, padding: 0 }}
        />
        <If when={p.query()}>
          <IconButton id="clear-search" icon="x" size={14} label={tr("清空搜索", "Clear search")} action={clear} />
        </If>
        <If when={p.scopes?.length}>
          <Selector
            id="search-scope"
            onOpenChange={(v) => nesting(composing(), v)}
            plain
            title={tr("搜索范围", "Scope")}
            width={168}
            label={scopeLabel(scope())}
            options={() =>
              ["all", ...p.scopes!].map((name) => ({
                label: scopeLabel(name),
                checked: name === scope(),
                onSelect: () => {
                  scope.set(name);
                  input?.focus();
                },
              }))
            }
          />
        </If>
        <ActionButton
          variant="ghost"
          size="sm"
          testID="close-search"
          accessibilityLabel={tr("结束搜索", "Close search")}
          onPress={() => p.close()}
          style={[actionLayout.square, { ...center, paddingHorizontal: 7, height: 24, backgroundColor: t().fill }]}
        >
          <Text style={muted(11.5)}>Esc</Text>
        </ActionButton>
      </View>
      <View style={{ ...center, height: 106, gap: 10, display: rows().length ? "none" : "flex" }}>
        <Text style={muted(13)}>
          {p.busy
            ? tr("正在搜索…", "Searching…")
            : p.error
              ? tr("部分内容暂时不可用", "Some sources unavailable")
              : p.query() || scope() !== "all"
                ? tr("没有匹配结果", "No matching results")
                : p.empty || tr("暂无会话或项目", "No chats or projects yet")}
        </Text>
        <View style={{ display: !p.busy && (!!p.query() || scope() !== "all") ? "flex" : "none" }}>
          <Button id="reset-search" label={tr("清除搜索条件", "Clear Filters")} action={clear} />
        </View>
      </View>
      <Scroll role="listbox" style={{ height: height() }}>
        <Each of={rows()} key={(item) => item.v.id + "/" + scope()}>
          {(item, i) => (
            <View>
              <If when={item().header}>
                <View style={{ ...row, height: 25, paddingLeft: 11 }}>
                  <Text style={muted(11.5, 560)}>{item().header}</Text>
                </View>
              </If>
              <Result item={item().v} i={i()} />
            </View>
          )}
        </Each>
      </Scroll>
      <If when={p.error}>
        <View role="alert" style={{ ...row, gap: 8, paddingHorizontal: 10, paddingVertical: 6 }}>
          <Icon name="circle_alert" size={15} color={t().warning} />
          <Text style={{ ...text(13, 450, t().warning), flex: 1 }}>{p.error}</Text>
          <Button id="retry-search" label={tr("重试", "Retry")} action={() => p.retry?.()} />
        </View>
      </If>
      <View style={{ ...row, paddingHorizontal: 10, height: 34, gap: 10, borderTopWidth: 1, borderColor: t().line, marginTop: 5, alignItems: "center" }}>
        <If
          when={!p.busy}
          else={<Text style={{ ...muted(12), flex: 1 }}>{tr("正在搜索…", "Searching…")}</Text>}
        >
          <View style={{ ...row, gap: 10, flex: 1, alignItems: "center" }}>
            <View style={{ ...row, gap: 4, alignItems: "center" }}>
              <Kbd>↑</Kbd>
              <Kbd>↓</Kbd>
              <Text style={muted(11.5)}>{tr("选择", "Navigate")}</Text>
            </View>
            <View style={{ ...row, gap: 4, alignItems: "center" }}>
              <Kbd>↵</Kbd>
              <Text style={muted(11.5)}>{tr("打开", "Open")}</Text>
            </View>
          </View>
        </If>
        <Text testID="search-position" style={{ ...muted(11.5), ...tabular }}>
          {rows().length ? `${index() + 1} / ${rows().length}` : tr("0 项", "0 items")}
        </Text>
      </View>
    </View>
  );
}
