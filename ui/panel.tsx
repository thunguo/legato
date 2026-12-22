import { radii, actionLayout, codeMetrics, diffStyles } from "./design";
import { Button as ActionButton, Checkbox } from "nsh-longbridge";

import { ExecutionLog } from "./executionView";
import { reveal } from "./surfaces";
import { Button, Icon, IconButton, Empty, row, theme as t, text, muted, tabular } from "./common";
import { barHeight, controlsInset } from "./windowBar";
import { DiscussionRoomPanel } from "./discussionRoom";
import { CompareDetailPanel } from "./compareView";
import { SessionPatchPreview } from "./mergeVerification";
import { v2PatchesForThread, v2RunsForThread, v2ThreadUuidForSession } from "./v2Bridge";
import { GraphCanvasV2 } from "./graphCanvasV2";
import { SessionOverviewPanel } from "./sessionOverview";
import { Inspector } from "./memory";
import { toolLabel, tools } from "./workbench";
import { locale, tr } from "./i18n/index.ts";
import { menuTrigger, NavigationMenu, type MenuRow } from "./navigationMenu";
import { View, Text, Scroll, signal, computed, PanResponder } from "nsh";
import { ComparisonPanel } from "./team";
import { Files } from "./editor";
import { Git } from "./repository";
import { DiffView } from "nsh/base";
import { Window } from "nsh/desktop";
import { type Client, type Activity, type Tab, nameOf, folderName } from "./client";
import type { IconName } from "./icons";

type Props = { c: Client };
const patchOf = (a: Activity) => a.data.body.slice(a.data.body.indexOf("\n") + 1);
const diffCounts = (s: string) => {
  const lines = s.split("\n").slice(2);
  let add = 0;
  let del = 0;
  for (const l of lines) {
    if (l.startsWith("+") && !l.startsWith("+++")) add++;
    else if (l.startsWith("-") && !l.startsWith("---")) del++;
  }
  return { add, del };
};

function Changes(props: Props) {
  const { c } = props;
  const focus = c.focusEvent,
    checked = signal<number[]>([]),
    split = signal(false);
  const current = computed(() => c.changes().find((a) => a.id === focus()) ?? c.changes().at(-1));
  const patch = computed(() => {
    const key = current()?.data.key;
    const thread = v2ThreadUuidForSession(c.sid());
    if (!key || !thread) return;
    const selected = v2PatchesForThread(thread).find(pt => pt.id === key);
    const run = v2RunsForThread(thread).find(r => r.id === selected?.run_id);
    // Candidate adoption and workflow joins have their own approval and cleanup paths.
    if (run?.shape === "single" && run.isolation_mode === "worktree_cow" && run.status === "succeeded") return selected;
  });
  const chosen = computed(() => (checked().length ? c.changes().filter((a) => checked().includes(a.id)) : current() ? [current()!] : []));
  const other = computed(() => (c.stream().find((x) => x.turn === current()?.turn)?.harness === "codex" ? "claude" : "codex"));
  function review() {
    if (c.draft().trim() || c.materials().length) {
      c.error.set(tr("请先处理输入框中的草稿和附件", "Clear your draft and attachments first"));
      return;
    }
    if (chosen().reduce((sum, a) => sum + patchOf(a).length, 0) > 260000) {
      c.error.set(tr("补丁总长度超限，请减少选择", "Selected patches exceed size limit"));
      return;
    }
    c.select(other());
    c.permission("read");
    c.pin(chosen().map((a) => ({ kind: "diff", session: c.sid(), id: a.id })));
    c.draft.set(
      tr(
        "Review 刚才的实现，重点审查所选变更。请按严重程度列出问题、位置和修复建议。",
        "Review the selected changes. List issues by severity with file locations and suggested fixes.",
      ),
    );
    c.floating.set(false);
  }
  return (
    <If
      when={current()}
      else={
        <Empty
          icon="file_diff"
          title={tr("暂无会话变更", "No session changes yet")}
          detail={tr("这里会保留本会话每次工具写入的实际补丁。", "Patches written during this session will appear here.")}
        />
      }
    >
      {(file) => (
        <View style={{ flex: 1, minHeight: 0 }}>
          <View style={{ ...row, paddingHorizontal: 14, paddingVertical: 8 }}>
            <Text style={{ ...muted(12, 500), flex: 1 }}>
              {tr(`本会话 · ${c.changes().length} 次修改`, `Session · ${c.changes().length} edit(s)`)}
            </Text>
            <ActionButton variant="ghost" size="sm" onPress={() => split.update((v) => !v)} style={[actionLayout.stack, { padding: 4 }]}>
              <Text style={muted(12)}>{split() ? tr("切换到单栏", "Unified") : tr("并排查看", "Split")}</Text>
            </ActionButton>
          </View>
          <Scroll style={{ maxHeight: 142, flexShrink: 0 }} contentStyle={{ paddingHorizontal: 9, paddingBottom: 10 }}>
            <Each of={c.changes()} key={(a) => `${a.id}:${a.data.path}`}>
              {(a) => {
                const counts = () => diffCounts(patchOf(a()));
                return (
                  <View style={{ ...row, height: 34, gap: 6, borderRadius: radii.field, paddingHorizontal: 7, backgroundColor: a().id === file().id ? t().faint : "transparent" }}>
                    <Checkbox
                      checked={checked().includes(a().id)}
                      accessibilityLabel={tr("选择 ", "Select ") + a().data.path}
                      onChange={({ checked: on }) => checked.update((items) => (on ? [...items, a().id] : items.filter((x) => x !== a().id)))}
                    />
                    <ActionButton variant="ghost" size="sm" onPress={() => focus.set(a().id)} tooltip={a().data.path} style={[actionLayout.row, { ...row, gap: 6, flex: 1, height: 32 }]}>
                      <Text style={{ ...text(12, 500), fontFamily: "Menlo", flex: 1, numberOfLines: 1 }}>{a().data.path}</Text>
                      <Text style={{ ...muted(11), ...tabular }}>#{a().turn}</Text>
                      <If when={counts().add > 0}>
                        <Text style={{ ...text(11, 560, t().success), ...tabular }}>+{counts().add}</Text>
                      </If>
                      <If when={counts().del > 0}>
                        <Text style={{ ...text(11, 560, t().danger), ...tabular }}>−{counts().del}</Text>
                      </If>
                    </ActionButton>
                  </View>
                );
              }}
            </Each>
          </Scroll>
          <View style={{ height: 1, backgroundColor: t().line }} />
          <If when={patch()} else={
            <DiffView {...codeMetrics} styles={diffStyles()} testID="patch" patch={patchOf(file())} language={file().data.path} layout={split() ? "split" : "unified"} lineNumbers softWrap style={{ flex: 1 }} />
          }>
            <Each of={patch() ? [patch()!] : []} key={pt => `${pt.id}:${pt.diff_blob_hash}:${pt.apply_status}`}>
              {pt => <SessionPatchPreview c={c} patch={pt()} split={split()} />}
            </Each>
          </If>
          <View style={{ ...row, padding: 12, borderTopWidth: 1, borderColor: t().line, gap: 8 }}>
            <Text style={{ ...muted(12), flex: 1 }}>
              {patch() ? tr(`审查所选 ${chosen().length} 项`, `Review ${chosen().length} selected`) : tr(`${chosen().length} 份补丁 · 只读`, `${chosen().length} patch(es) · read-only`)}
            </Text>
            <IconButton label={tr("打开对应文件", "Open File")} icon="square_pen" action={() => c.locate(file().data.root || c.cwd()!, file().data.path)} />
            <Button icon={other()} label={tr("交给 " + nameOf(other()) + " 审查", "Review with " + nameOf(other()))} id="review" action={review} disabled={c.busy() || c.pending()} />
          </View>
        </View>
      )}
    </If>
  );
}

function Log(props: Props) {
  const { c } = props;
  return (
    <View style={{ flex: 1 }}>
      <View style={{ ...row, paddingHorizontal: 14, paddingVertical: 10, borderBottomWidth: 1, borderColor: t().line }}>
        <Text style={{ ...muted(12, 500), flex: 1 }}>
          {tr(`本会话 · ${c.events().length} 条执行记录`, `Session · ${c.events().length} event(s)`)}
        </Text>
        <If when={c.cwd()}>
          <Button
            icon="terminal"
            label={tr("打开终端", "Open Terminal")}
            action={() => {
              c.consoleOpen.set(true);
            }}
          />
        </If>
      </View>
      <ExecutionLog c={c} />
    </View>
  );
}

type SlotId = "overview" | "collab" | "files" | "changes" | "log";

function Contents(props: Props) {
  const { c } = props;
  const menu = menuTrigger(),
    appear = reveal(220);

  const activeSlot = computed<SlotId>(() => {
    const tab = c.tab();
    if (tab === "overview" || tab === "context") return "overview";
    if (tab === "room" || tab === "flow" || (tab === "diff" && !!c.activeCompareRunId())) return "collab";
    if (tab === "files") return "files";
    if (tab === "diff" || tab === "git") return "changes";
    return "log";
  });

  const collabTarget = computed<"room" | "compare" | "flow">(() => {
    if (c.tab() === "room") return "room";
    if (c.activeCompareRunId()) return "compare";
    if (c.activeWorkflowRunId() || c.activeLivingPlan()) return "flow";
    if (c.activeRoomId()) return "room";
    return "flow";
  });

  const collabLabel = computed(() => {
    const tgt = collabTarget();
    if (tgt === "room") return tr("讨论", "Room");
    if (tgt === "compare") return tr("对比", "Compare");
    if (c.activeWorkflowRunId() || c.activeLivingPlan()) return tr("画布", "Canvas");
    return tr("协同", "Collab");
  });

  function openCollab() {
    const tgt = collabTarget();
    if (tgt === "room" && c.activeRoomId()) c.show("room");
    else if (tgt === "compare" && c.activeCompareRunId()) c.openComparePanel(c.activeCompareRunId());
    else c.show("flow");
  }

  function openSessionDiff() {
    c.show("diff");
    c.activeCompareRunId.set("");
  }

  function openSlot(slot: SlotId) {
    if (slot === "overview") c.show("overview");
    else if (slot === "collab") openCollab();
    else if (slot === "files") {
      if (c.cwd()) c.show("files");
    } else if (slot === "changes") {
      if (c.tab() === "git") c.show("git");
      else if (c.changes().length > 0 || !c.cwd()) openSessionDiff();
      else c.show("git");
    } else c.show("log");
  }

  const slotDefs = computed<{ id: SlotId; icon: IconName; label: string; count?: number; disabled?: boolean }[]>(() => {
    const changesCount = c.changes().length;
    const list: { id: SlotId; icon: IconName; label: string; count?: number; disabled?: boolean }[] = [
      { id: "overview", icon: "compass", label: tr("脉络", "Overview") },
      { id: "collab", icon: "workflow", label: collabLabel() },
      { id: "files", icon: "files", label: tr("文件", "Files"), disabled: !c.cwd() },
      { id: "changes", icon: "file_diff", label: tr("审查", "Review"), count: changesCount || undefined },
      { id: "log", icon: "activity", label: tr("日志", "Log") },
    ];
    return list;
  });

  function toolsMenu(): MenuRow[] {
    const items: MenuRow[] = [
      { id: "tab-overview", label: toolLabel("overview"), icon: tools.overview.icon, selected: c.tab() === "overview", action: () => c.show("overview") },
      { id: "tab-room", label: toolLabel("room"), icon: tools.room.icon, selected: c.tab() === "room", action: () => c.show("room") },
      { id: "tab-flow", label: toolLabel("flow"), icon: tools.flow.icon, selected: c.tab() === "flow", action: () => c.show("flow") },
      { id: "tab-files", label: toolLabel("files"), icon: tools.files.icon, selected: c.tab() === "files", disabled: !c.cwd(), hint: !c.cwd() ? tr("先关联项目", "Link a project first") : undefined, action: () => c.show("files") },
      { id: "tab-diff", label: toolLabel("diff"), icon: tools.diff.icon, selected: c.tab() === "diff" && !c.activeCompareRunId(), action: openSessionDiff },
      { id: "tab-git", label: toolLabel("git"), icon: tools.git.icon, selected: c.tab() === "git", disabled: !c.cwd(), hint: !c.cwd() ? tr("先关联项目", "Link a project first") : undefined, action: () => c.show("git") },
      { id: "tab-context", label: toolLabel("context"), icon: tools.context.icon, selected: c.tab() === "context", action: () => c.show("context") },
      { id: "tab-log", label: toolLabel("log"), icon: tools.log.icon, selected: c.tab() === "log", action: () => c.show("log") },
    ];
    if (!c.floating()) {
      items.push({
        id: "move-panel",
        label: c.dockLeft() ? tr("停靠到右侧", "Dock Right") : tr("停靠到左侧", "Dock Left"),
        divider: true,
        icon: "panel_left",
        action: () => c.dockLeft.update((v) => !v),
      });
    }
    items.push({
      id: "detach",
      label: c.floating() ? tr("放回主窗口", "Dock to Window") : tr("移至独立窗口", "Pop Out Window"),
      icon: "external_link",
      divider: c.floating(),
      action: () => {
        c.maximized.set(false);
        c.floating.update((v) => !v);
      },
    });
    return items;
  }

  const last = computed(() => c.trail().at(-1)?.tab);
  const previous = () => (last() ? toolLabel(last()!) : "");
  // Keep all 5 inspector slot labels readable without colliding with right controls in English when back button is visible.
  const tightEn = () => locale() === "en-US" && !c.floating() && c.paneSize() < (last() ? 510 : 460);
  const wideHeader = () => c.floating() || c.paneSize() >= 360;
  const showChangesSubSwitch = () => (c.tab() === "diff" && !c.activeCompareRunId()) || c.tab() === "git";

  return (
    <View style={{ ...appear(), flex: 1, minWidth: 0, backgroundColor: t().paper }}>
      {/* Explicit 5-Slot Horizontal Inspector Tab Bar */}
      <View
        desktop={{ windowDrag: true }}
        style={{
          ...row,
          height: c.floating() ? 44 : barHeight,
          paddingLeft: !c.floating() && !c.visibleSide() && (c.compactPanel() || c.dockLeft()) ? controlsInset(88) : 8,
          paddingRight: 7,
          gap: 2,
          borderBottomWidth: 1,
          borderColor: t().line,
        }}
      >
        <If when={last()}>
          <IconButton
            id="tool-back"
            icon="chevron_left"
            size={14}
            label={tr("返回 ", "Back to ") + previous()}
            action={c.returnTool}
          />
        </If>
        <View style={{ ...row, gap: 2, flexShrink: 1 }}>
          <Each of={slotDefs()} key={(s) => s.id}>
            {(slot) => {
              const selected = () => activeSlot() === slot().id;
              return (
                <ActionButton
                  variant="ghost"
                  size="sm"
                  testID={"inspector-tab-" + slot().id}
                  accessibilityLabel={slot().label}
                  tooltip={slot().disabled ? tr("先关联项目文件夹", "Link a project folder first") : slot().label}
                  disabled={slot().disabled}
                  selected={selected()}
                  onPress={() => openSlot(slot().id)}
                    style={[
                      actionLayout.row,
                      {
                        ...row,
                        height: 27,
                        gap: tightEn() ? 2 : 3,
                        paddingHorizontal: tightEn() ? 4 : 5,
                        borderRadius: radii.inner,
                        opacity: slot().disabled ? 0.45 : 1,
                        backgroundColor: selected() ? t().faint : "transparent",
                      },
                    ]}
                    hoverStyle={{ backgroundColor: selected() ? t().faint : t().hover }}
                  >
                    <If when={selected() || !tightEn()}>
                      <Icon name={slot().icon} size={12.5} color={selected() ? t().primary : t().muted} />
                    </If>
                    <If when={selected() || wideHeader()}>
                      <Text style={selected() ? text(11.5, 600, t().primary) : muted(11.5, 500)}>
                        {slot().label}
                      </Text>
                    </If>
                    <If when={slot().count}>
                      <Text style={text(10.5, 600, selected() ? t().primary : t().muted)}>
                        {slot().count}
                      </Text>
                    </If>
                  </ActionButton>
              );
            }}
          </Each>
        </View>
        <View style={{ flex: 1 }} />
        <View ref={menu.ref}>
          <IconButton
            id="tool-switch"
            icon="ellipsis"
            size={14}
            label={tr("面板选项与停靠", "Panel Options & Dock")}
            action={menu.toggle}
          />
        </View>
        <If when={menu.open()}>
          <NavigationMenu trigger={menu} items={toolsMenu()} width={224} align="end" />
        </If>
        <If when={!c.floating()}>
          <IconButton
            id="expand-panel"
            icon={c.maximized() ? "shrink" : "expand"}
            label={c.maximized() ? tr("还原工作面板", "Restore Panel") : tr("放大工作面板", "Maximize Panel")}
            action={() => c.maximized.update((v) => !v)}
          />
        </If>
        <IconButton id="close-panel" icon="x" label={tr("收起工作面板", "Close Panel")} action={c.closePanel} />
      </View>

      {/* Unified Changes / Git Worktree Sub-Switcher */}
      <If when={showChangesSubSwitch() && !!c.cwd()}>
        <View
          style={{
            ...row,
            gap: 4,
            paddingHorizontal: 12,
            paddingVertical: 7,
            borderBottomWidth: 1,
            borderColor: t().line,
            backgroundColor: t().fill,
          }}
        >
          <ActionButton
            variant="ghost"
            size="xs"
            testID="changes-sub-diff"
            selected={c.tab() === "diff"}
            onPress={openSessionDiff}
            style={[
              actionLayout.row,
              {
                ...row,
                gap: 5,
                paddingHorizontal: 9,
                height: 24,
                borderRadius: radii.tag,
                backgroundColor: c.tab() === "diff" ? t().raised : "transparent",
              },
            ]}
          >
            <Icon name="file_diff" size={12} color={c.tab() === "diff" ? t().primary : t().muted} />
            <Text style={c.tab() === "diff" ? text(12, 600) : muted(12, 500)}>
              {tr("本会话差异", "Session Diffs")}
              {c.changes().length > 0 ? ` · ${c.changes().length}` : ""}
            </Text>
          </ActionButton>
          <ActionButton
            variant="ghost"
            size="xs"
            testID="changes-sub-git"
            selected={c.tab() === "git"}
            onPress={() => c.show("git")}
            style={[
              actionLayout.row,
              {
                ...row,
                gap: 5,
                paddingHorizontal: 9,
                height: 24,
                borderRadius: radii.tag,
                backgroundColor: c.tab() === "git" ? t().raised : "transparent",
              },
            ]}
          >
            <Icon name="git_branch" size={12} color={c.tab() === "git" ? t().primary : t().muted} />
            <Text style={c.tab() === "git" ? text(12, 600) : muted(12, 500)}>
              {tr("Git 工作树", "Git Worktree")}
            </Text>
          </ActionButton>
        </View>
      </If>

      {/* Active Tab Content */}
      <If when={c.tab() === "overview"}>
        <SessionOverviewPanel c={c} />
      </If>
      <If when={c.tab() === "room"}>
        <DiscussionRoomPanel c={c} />
      </If>
      <If when={c.tab() === "flow"}>
        <GraphCanvasV2 c={c} />
      </If>
      <If when={c.tab() === "context"}>
        <Inspector c={c} />
      </If>
      <If when={c.tab() === "diff"}>
        <If
          when={c.activeCompareRunId()}
          else={
            <If
              when={c.nodeChange()}
              else={
                <If when={c.compareGroup()} else={<Changes c={c} />}>
                  {(g) => <ComparisonPanel c={c} g={g()} />}
                </If>
              }
            >
              <If
                when={c.nodePatch()}
                else={
                  <Empty
                    title={tr("无法读取这份差异", "Cannot read this diff")}
                    icon="file_diff"
                    detail={tr("请返回步骤产物列表核对运行记录。", "Return to step artifacts to inspect this run.")}
                  />
                }
              >
                {(change) => (
                  <View style={{ flex: 1 }}>
                    <View style={{ ...row, gap: 9, padding: 12 }}>
                      <Text style={{ ...text(13, 540), flex: 1, numberOfLines: 1 }}>
                        {change().title} · {change().path}
                      </Text>
                      <If when={change().path && change().root}>
                        <Button id="patch-file" label={tr("打开文件", "Open File")} action={() => c.locate(change().root!, change().path)} />
                      </If>
                    </View>
                    <DiffView {...codeMetrics} styles={diffStyles()} testID="node-patch" patch={change().patch} language={change().path} layout="unified" lineNumbers softWrap style={{ flex: 1 }} />
                  </View>
                )}
              </If>
            </If>
          }
        >
          {(rid) => <CompareDetailPanel c={c} runId={rid()} />}
        </If>
      </If>
      <If when={c.tab() === "log"}>
        <Log c={c} />
      </If>
      <If when={c.tab() === "files"}>
        <Files c={c} />
      </If>
      <If when={c.tab() === "git"}>
        <Git c={c} />
      </If>
    </View>
  );
}

export function Panel(props: Props) {
  const { c } = props;
  const width = c.panelWidth;
  const actual = c.paneSize;
  let start = 412;
  const pan = PanResponder.create({
    onStartShouldSetPanResponder: () => true,
    onPanResponderGrant: () => {
      start = actual();
    },
    onPanResponderMove: (_, s) => {
      const { minPanel, maxPanel } = c.splitRoom();
      width.set(Math.min(maxPanel, Math.max(minPanel, start + (c.dockLeft() ? s.dx : -s.dx))));
    },
  });
  return (
    <View style={{ display: c.visiblePanel() ? "flex" : "none", width: actual(), flexDirection: c.dockLeft() ? "row-reverse" : "row" }}>
      <If when={c.visiblePanel()}>
        <If when={!c.compactPanel()}>
          <View {...pan.panHandlers} style={{ width: 6, cursor: "col-resize", alignItems: "center", backgroundColor: t().paper }} hoverStyle={{ backgroundColor: t().faint }}>
            <View style={{ width: 1, flex: 1, backgroundColor: t().border }} />
          </View>
        </If>
        <Contents c={c} />
      </If>
      <If when={c.floating()}>
        <Window
          id="workspace"
          title={"Legato · " + folderName(c.cwd() || "")}
          defaultSize={{ width: 720, height: 690 }}
          minSize={{ width: 412, height: 450 }}
          onClosePress={() => c.floating.set(false)}
        >
          {() => <Contents c={c} />}
        </Window>
      </If>
    </View>
  );
}
