import { Segments } from "./controls";
import { radii, actionLayout, codeMetrics, diffStyles } from "./design";
import {
  Button as ActionButton,
  Field,
  FieldLabel,
  Input,
  Select,
} from "nsh-longbridge";
import { FormEntry } from "./formControls";
import { PageHeading, StateLine } from "./surfaces";
import { View, Scroll, Text, signal, computed } from "nsh";
import { DiffView } from "nsh/base";
import { Selector } from "./navigationMenu";
import { type Client, folderName, request } from "./client";
import { Button, Icon, IconButton, center, muted, row, tabular, text, theme as t } from "./common";
import { tr } from "./i18n/index.ts";
import { v2Workspaces } from "./v2Bridge";
import type { IsolationMode, Workspace } from "./generated/protocol.ts";

type Props = { c: Client };
type Change = { root: string; path: string; diff: string; conflict: boolean; kind: string };
const wrap = { ...row, flexWrap: "wrap", gap: 8 } as const;
const line = () => ({ gap: 8, borderBottomWidth: 1, borderColor: t().line, paddingVertical: 13 });
const time = (s: number) => {
  const d = new Date(s * 1000);
  return `${d.getMonth() + 1} 月 ${d.getDate()} 日   ${d.getHours()}:${String(d.getMinutes()).padStart(2, "0")}`;
};
const tabs = ["项目", "分支", "检查点", "搜索", "空间"];
const kinds: Record<string, string> = { dialog: "对话分支", work: "工作分支", history: "历史分支" };

function normalizePath(path: string): string {
  const trimmed = path.trim();
  if (!trimmed || trimmed === "." || trimmed === "/") return trimmed;
  return trimmed.replace(/\/+$/, "");
}

function prettyPath(path: string): string {
  const clean = normalizePath(path);
  return clean.replace(/^\/Users\/[^/]+/, "~");
}

function isolationLabel(mode?: IsolationMode): string {
  if (mode === "worktree_cow") return tr("Worktree 隔离", "Worktree Isolation");
  if (mode === "read_only") return tr("只读分析", "Read-Only");
  return tr("直写快照", "Direct Snapshot");
}

export function Spaces(p: Props & { embedded?: boolean }) {
  const c = p.c;
  const creating = signal(false);
  const name = signal("");
  const pickedPath = signal<string | null>(null);
  const isolation = signal<IsolationMode>("worktree_cow");
  const busy = signal(false);

  const items = computed(() => {
    const desk = c.desk();
    const sessions = c.data().sessions.filter((s) => !s.archived && !s.hidden);
    const byId = new Map<string, Workspace>(v2Workspaces().map((w) => [w.id, w]));
    return desk.places.map((place) => {
      const ws = byId.get(place.id);
      const rootPath = ws ? normalizePath(ws.root_path) : ".";
      const hasDir = !!rootPath && rootPath !== ".";
      const sessionCount = sessions.filter((s) =>
        hasDir ? (s.cwd ? normalizePath(s.cwd) === rootPath : false) : !s.cwd,
      ).length;
      return {
        id: place.id,
        name: place.name,
        waiting: place.waiting,
        active: place.id === desk.id,
        rootPath,
        hasDir,
        mode: ws?.mode ?? (hasDir ? "engineering" : "calm"),
        isolation: ws?.default_isolation ?? (hasDir ? "worktree_cow" : "direct_snapshot"),
        sessionCount,
      };
    });
  });

  function resetCreate() {
    creating.set(false);
    name.set("");
    pickedPath.set(null);
    isolation.set("worktree_cow");
  }

  async function openFolderWorkspace() {
    if (busy()) return;
    busy.set(true);
    try {
      const dir = await request<string | null>("pickFolder");
      if (!dir) return;
      await c.refresh(true);
    } catch (e) {
      c.error.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function browseForCustom() {
    try {
      const dir = await request<string | null>("pickFolder");
      if (!dir) return;
      const clean = normalizePath(dir);
      pickedPath.set(clean);
      if (!name().trim()) {
        name.set(folderName(clean));
      }
      isolation.set("worktree_cow");
    } catch (e) {
      c.error.set((e as Error).message);
    }
  }

  function save() {
    const title = name().trim();
    if (!title || busy()) return;
    busy.set(true);
    const dir = pickedPath();
    c.deskAction(
      "createSpace",
      {
        name: title,
        path: dir || ".",
        mode: dir ? "engineering" : "calm",
        default_isolation: dir ? isolation() : "direct_snapshot",
      },
      () => {
        busy.set(false);
        resetCreate();
      },
    );
  }

  async function revealInFinder(path: string) {
    try {
      await request("ide", { root: path, app: "finder", open: true });
    } catch (e) {
      c.error.set((e as Error).message);
    }
  }

  function startChatHere(item: { hasDir: boolean; rootPath: string }) {
    c.switchTo(0, item.hasDir ? item.rootPath : null);
  }

  return (
    <View style={{ gap: 22 }}>
      {/* Golden Gate Header Bar */}
      <View style={{ ...row, alignItems: "flex-start", justifyContent: "space-between", gap: 16 }}>
        <View style={{ flex: 1, minWidth: 0, gap: 5 }}>
          <Text style={text(22, 620, t().ink)}>{tr("工作空间", "Workspaces")}</Text>
          <Text style={{ ...muted(13), lineHeight: 19.5 }}>
            {tr(
              "管理本地项目目录与独立工作室，每个工作空间保留各自的会话、项目规则与代码隔离策略。",
              "Manage local project folders and standalone studios. Each workspace keeps its own chats, rules, and isolation policy.",
            )}
          </Text>
        </View>
        <View style={{ ...row, gap: 8, flexShrink: 0, paddingTop: 2 }}>
          <ActionButton
            variant="outline"
            size="sm"
            testID="space-custom-toggle"
            onPress={() => (creating() ? resetCreate() : creating.set(true))}
          >
            {creating() ? tr("收起", "Close") : tr("自定义新建", "Custom")}
          </ActionButton>
          <ActionButton
            variant="default"
            size="sm"
            testID="space-open-folder"
            disabled={busy()}
            onPress={() => void openFolderWorkspace()}
          >
            <Icon name="plus" size={14} color={t().contrast} />
            {tr("打开目录…", "Open Folder…")}
          </ActionButton>
        </View>
      </View>

      {/* Collapsible Custom Workspace Sheet */}
      <If when={creating()}>
        <View
          testID="space-create-panel"
          style={{
            borderRadius: radii.sheet,
            backgroundColor: t().fill,
            borderWidth: 1,
            borderColor: t().line,
            padding: 16,
            gap: 14,
          }}
        >
          <View style={{ ...row, justifyContent: "space-between", alignItems: "center" }}>
            <Text style={text(13.5, 580, t().ink)}>{tr("新建工作空间", "New Workspace")}</Text>
            <IconButton icon="x" size={13} label={tr("关闭", "Close")} action={resetCreate} />
          </View>

          <Field>
            <FieldLabel>
              <Text>{tr("名称", "Name")}</Text>
            </FieldLabel>
            <Input
              size="md"
              testID="space-name"
              accessibilityLabel={tr("工作空间名称", "Workspace name")}
              value={name()}
              placeholder={tr("例如：Legato 前端、设计评审", "e.g. Legato Frontend, Design Review")}
              onChange={({ value }) => name.set(value)}
              onSubmit={save}
            />
          </Field>

          <Field>
            <FieldLabel>
              <Text>{tr("本地目录（可选）", "Local Folder (Optional)")}</Text>
            </FieldLabel>
            <View
              style={{
                ...row,
                height: 36,
                borderRadius: radii.field,
                borderWidth: 1,
                borderColor: t().border,
                backgroundColor: t().raised,
                paddingLeft: 10,
                paddingRight: 6,
                gap: 8,
              }}
            >
              <Icon name={pickedPath() ? "folder_open" : "layers"} size={14} color={t().muted} />
              <Text
                style={{
                  ...text(12.5, 440, pickedPath() ? t().ink : t().muted),
                  fontFamily: pickedPath() ? "Menlo" : undefined,
                  flex: 1,
                  numberOfLines: 1,
                }}
              >
                {pickedPath()
                  ? prettyPath(pickedPath()!)
                  : tr("不绑定目录（作为独立工作室）", "No folder bound (Standalone studio)")}
              </Text>
              <If when={pickedPath()}>
                <IconButton
                  icon="x"
                  size={12}
                  label={tr("清除目录", "Clear folder")}
                  action={() => pickedPath.set(null)}
                />
              </If>
              <ActionButton
                variant="ghost"
                size="xs"
                testID="space-pick-folder"
                onPress={() => void browseForCustom()}
              >
                {tr("选择目录…", "Browse…")}
              </ActionButton>
            </View>
          </Field>

          <If when={pickedPath()}>
            <Field>
              <FieldLabel>
                <Text>{tr("默认代码隔离策略", "Default Isolation Policy")}</Text>
              </FieldLabel>
              <Select
                size="md"
                accessibilityLabel={tr("默认代码隔离策略", "Default Isolation Policy")}
                style={{ width: "100%" }}
                value={isolation()}
                onChange={({ value }) => isolation.set(value as IsolationMode)}
                items={[
                  { value: "worktree_cow", title: tr("Worktree 隔离（推荐）", "Worktree Isolation (Recommended)") },
                  { value: "direct_snapshot", title: tr("直写快照", "Direct Snapshot") },
                  { value: "read_only", title: tr("只读分析", "Read-Only Analysis") },
                ]}
              />
            </Field>
          </If>

          <View style={{ ...row, justifyContent: "flex-end", gap: 8, paddingTop: 2 }}>
            <ActionButton variant="ghost" size="sm" onPress={resetCreate}>
              {tr("取消", "Cancel")}
            </ActionButton>
            <ActionButton
              variant="default"
              size="sm"
              testID="space-create"
              disabled={!name().trim() || busy()}
              onPress={save}
            >
              {tr("创建工作空间", "Create Workspace")}
            </ActionButton>
          </View>
        </View>
      </If>

      {/* Inset Grouped Hairline List */}
      <View style={{ gap: 10 }}>
        <View style={{ ...row, justifyContent: "space-between", alignItems: "center", paddingHorizontal: 2 }}>
          <Text style={muted(12, 560)}>
            {tr(`全部工作空间 (${items().length})`, `All Workspaces (${items().length})`)}
          </Text>
          <Text style={muted(11.5)}>
            {tr("切换空间不会中断后台运行中的任务", "Background runs keep executing when switching")}
          </Text>
        </View>

        <View
          style={{
            borderRadius: radii.sheet,
            backgroundColor: t().fill,
            borderWidth: 1,
            borderColor: t().line,
            overflow: "hidden",
          }}
        >
          <Each of={items()} key={(item) => item.id}>
            {(item, i) => (
              <View
                testID={"space-row-" + item().id}
                style={{
                  ...row,
                  gap: 12,
                  paddingHorizontal: 16,
                  paddingVertical: 14,
                  alignItems: "center",
                  borderTopWidth: i() === 0 ? 0 : 1,
                  borderColor: t().line,
                }}
                hoverStyle={{ backgroundColor: t().hover }}
              >
                {/* Leading Icon Container */}
                <View
                  style={{
                    ...center,
                    width: 34,
                    height: 34,
                    borderRadius: 8,
                    flexShrink: 0,
                    backgroundColor: item().active ? t().primarySubtle : t().raised,
                    borderWidth: 1,
                    borderColor: item().active ? t().primaryBorder : t().line,
                  }}
                >
                  <Icon
                    name={item().hasDir ? "folder_open" : "layers"}
                    size={15}
                    color={item().active ? t().primary : t().copy}
                  />
                </View>

                {/* Metadata Stack */}
                <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
                  <View style={{ ...row, gap: 8, alignItems: "center" }}>
                    <Text style={{ ...text(14, 580, t().ink), numberOfLines: 1 }}>{item().name}</Text>
                    <If when={item().active}>
                      <View
                        style={{
                          ...row,
                          gap: 5,
                          paddingHorizontal: 7,
                          paddingVertical: 2,
                          borderRadius: radii.round,
                          backgroundColor: t().primarySubtle,
                          borderWidth: 1,
                          borderColor: t().primaryBorder,
                          flexShrink: 0,
                        }}
                      >
                        <View style={{ width: 5, height: 5, borderRadius: radii.round, backgroundColor: t().primary }} />
                        <Text style={text(11, 560, t().primary)}>{tr("当前", "Active")}</Text>
                      </View>
                    </If>
                    <If when={item().waiting > 0}>
                      <View
                        style={{
                          paddingHorizontal: 7,
                          paddingVertical: 2,
                          borderRadius: radii.round,
                          backgroundColor: t().warningSubtle,
                          borderWidth: 1,
                          borderColor: t().warningBorder,
                          flexShrink: 0,
                        }}
                      >
                        <Text style={{ ...text(11, 560, t().warning), ...tabular }}>
                          {tr(`${item().waiting} 项待处理`, `${item().waiting} pending`)}
                        </Text>
                      </View>
                    </If>
                  </View>

                  <Text
                    tooltip={item().hasDir ? item().rootPath : undefined}
                    style={{
                      ...muted(12),
                      fontFamily: item().hasDir ? "Menlo" : undefined,
                      numberOfLines: 1,
                    }}
                  >
                    {item().hasDir
                      ? prettyPath(item().rootPath)
                      : tr("独立工作室 · 无绑定本地目录", "Standalone studio · No local folder")}
                  </Text>

                  <View style={{ ...row, gap: 8, alignItems: "center", marginTop: 1 }}>
                    <Text style={{ ...muted(11.5), ...tabular }}>
                      {tr(
                        `${item().sessionCount} 个会话`,
                        `${item().sessionCount} ${item().sessionCount === 1 ? "chat" : "chats"}`,
                      )}
                    </Text>
                    <Text style={muted(11.5)}>·</Text>
                    <View style={{ ...row, gap: 4, alignItems: "center" }}>
                      <Icon name="shield_check" size={11.5} color={t().muted} />
                      <Text style={muted(11.5)}>{isolationLabel(item().isolation)}</Text>
                    </View>
                  </View>
                </View>

                {/* Row Actions */}
                <View style={{ ...row, gap: 6, flexShrink: 0, alignItems: "center" }}>
                  <If when={item().hasDir}>
                    <IconButton
                      icon="external_link"
                      size={13.5}
                      label={tr("在访达中显示", "Reveal in Finder")}
                      action={() => void revealInFinder(item().rootPath)}
                    />
                  </If>
                  <ActionButton
                    variant="ghost"
                    size="sm"
                    testID={"space-chat-" + item().id}
                    onPress={() => startChatHere(item())}
                  >
                    <Icon name="square_pen" size={14} color={t().copy} />
                    {tr("新会话", "New Chat")}
                  </ActionButton>
                  <If when={!item().active}>
                    <ActionButton
                      variant="outline"
                      size="sm"
                      testID={"enter-" + item().id}
                      onPress={() => void c.switchSpace(item().id)}
                    >
                      {tr("切换", "Switch")}
                    </ActionButton>
                  </If>
                </View>
              </View>
            )}
          </Each>
        </View>
      </View>
    </View>
  );
}

function Projects(p: Props) {
  const c = p.c;
  async function link(path?: string) {
    try {
      const dir = path || (await request<string | null>("pickFolder"));
      if (!dir) return;
      if (c.sid()) c.deskAction("link", { path: dir });
      else
        c.deskAction("newSession", { name: folderName(dir), path: c.project() || dir }, (r: { session: number }) => {
          const open = () => {
            const draft = c.draft();
            c.switchTo(r.session);
            c.draft.set(draft);
            c.manage();
          };
          if (c.project() && c.project() !== dir) c.deskAction("link", { session: r.session, path: dir }, open);
          else open();
        });
    } catch (e) {
      c.error.set((e as Error).message);
    }
  }
  const branch = computed(() => c.desk().branches.find((b) => b.session === c.sid()));
  const available = computed(() => c.projects().filter((p) => !c.desk().projects.includes(p)));
  return (
    <View style={{ gap: 20 }}>
      <View style={{ ...row, alignItems: "flex-start", justifyContent: "space-between", gap: 16 }}>
        <View style={{ flex: 1, minWidth: 0, gap: 5 }}>
          <Text style={text(22, 620, t().ink)}>{tr("关联项目", "Linked Projects")}</Text>
          <Text style={{ ...muted(13), lineHeight: 19.5 }}>
            {tr(
              "主会话可参考所有关联项目。直接对话在主要项目中执行，工作流按节点选择目录。",
              "Main chat can reference all linked projects. Direct runs execute in the primary project.",
            )}
          </Text>
        </View>
        <ActionButton variant="default" size="sm" testID="link-project" onPress={() => void link()}>
          <Icon name="plus" size={14} color={t().contrast} />
          {tr("添加目录", "Add Folder")}
        </ActionButton>
      </View>

      <If when={branch()}>
        {(b) => (
          <View
            style={{
              ...row,
              gap: 10,
              paddingHorizontal: 14,
              paddingVertical: 10,
              borderRadius: radii.field,
              backgroundColor: t().primarySubtle,
              borderWidth: 1,
              borderColor: t().primaryBorder,
            }}
          >
            <Icon name="git_branch" color={t().primary} />
            <Text style={{ ...text(13, 540, t().primary), flex: 1 }}>
              {kinds[b().kind]} ·{" "}
              {b().kind === "dialog"
                ? tr("共享原目录", "Shares original folder")
                : tr("分支起点使用独立副本", "Isolated copy from branch point")}
            </Text>
            <ActionButton variant="outline" size="xs" onPress={() => c.switchTo(b().parent)}>
              {tr("返回原会话", "Back to Origin")}
            </ActionButton>
          </View>
        )}
      </If>

      <View
        style={{
          borderRadius: radii.sheet,
          backgroundColor: t().fill,
          borderWidth: 1,
          borderColor: t().line,
          overflow: "hidden",
        }}
      >
        <Each of={c.desk().projects} key={(x) => x}>
          {(path, i) => (
            <View
              style={{
                ...row,
                gap: 12,
                paddingHorizontal: 16,
                paddingVertical: 14,
                alignItems: "center",
                borderTopWidth: i() === 0 ? 0 : 1,
                borderColor: t().line,
              }}
              hoverStyle={{ backgroundColor: t().hover }}
            >
              <View
                style={{
                  ...center,
                  width: 32,
                  height: 32,
                  borderRadius: 8,
                  backgroundColor: i() === 0 ? t().primarySubtle : t().raised,
                  borderWidth: 1,
                  borderColor: i() === 0 ? t().primaryBorder : t().line,
                }}
              >
                <Icon name="folder_open" color={i() === 0 ? t().primary : t().copy} size={15} />
              </View>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <View style={{ ...row, gap: 8, alignItems: "center" }}>
                  <Text style={{ ...text(14, 560, t().ink), numberOfLines: 1 }}>{folderName(path())}</Text>
                  <If when={i() === 0}>
                    <Text style={text(11.5, 560, t().primary)}>{tr("主要项目", "Primary")}</Text>
                  </If>
                </View>
                <Text tooltip={path()} style={{ ...muted(12), fontFamily: "Menlo", numberOfLines: 1 }}>
                  {prettyPath(path())}
                </Text>
              </View>
              <View style={{ ...row, gap: 6, flexShrink: 0 }}>
                <ActionButton variant="ghost" size="sm" onPress={() => c.switchTo(0, path())}>
                  <Icon name="square_pen" size={14} color={t().copy} />
                  {tr("新会话", "New Chat")}
                </ActionButton>
                <ActionButton variant="outline" size="sm" onPress={() => c.openProject(path())}>
                  {tr("项目主页", "Overview")}
                </ActionButton>
              </View>
            </View>
          )}
        </Each>
      </View>

      <If when={available().length > 0}>
        <View style={{ gap: 8 }}>
          <Text style={muted(12, 560)}>{tr("从当前空间关联", "Link from Workspace")}</Text>
          <View
            style={{
              borderRadius: radii.sheet,
              backgroundColor: t().fill,
              borderWidth: 1,
              borderColor: t().line,
              overflow: "hidden",
            }}
          >
            <Each of={available()} key={(x) => x}>
              {(path, i) => (
                <ActionButton
                  variant="ghost"
                  size="sm"
                  accessibilityLabel={path()}
                  onPress={() => void link(path())}
                  style={[
                    actionLayout.row,
                    {
                      ...row,
                      gap: 10,
                      paddingHorizontal: 14,
                      height: 40,
                      borderRadius: 0,
                      borderTopWidth: i() === 0 ? 0 : 1,
                      borderColor: t().line,
                    },
                  ]}
                >
                  <Icon name="plus" size={14} color={t().muted} />
                  <Text style={{ ...text(13, 460), fontFamily: "Menlo", flex: 1, numberOfLines: 1 }}>
                    {prettyPath(path())}
                  </Text>
                </ActionButton>
              )}
            </Each>
          </View>
        </View>
      </If>
    </View>
  );
}

function Branch(p: Props) {
  const c = p.c;
  const name = signal("");
  const messages = computed(() => (c.current()?.messages || []).filter((m) => m.role === "assistant" || m.role === "user"));
  const seq = () => (c.point() ? c.cut() : c.cut() || messages().at(-1)?.seq || 0);
  const points = computed(() => c.desk().points.filter((x) => x.seq === seq()));
  const chosen = computed(() => points().find((x) => x.id === c.point()) || points()[0]);
  const recommendation = () =>
    c.point() || (points().length && seq() !== messages().at(-1)?.seq)
      ? "history"
      : c.cwd() && (c.changes().length || c.access() !== "read")
        ? "work"
        : "dialog";
  const manual = signal("");
  const mode = () => manual() || recommendation();
  const missing = () => c.desk().projects.filter((path) => !chosen()?.roots.includes(path));
  const disabled = () =>
    !c.sid() ||
    (mode() !== "dialog" && !c.cwd()) ||
    (mode() === "history" && (!chosen() || !!missing().length || chosen()?.roots.length !== c.desk().projects.length));
  function create() {
    if (!disabled()) c.deskAction("branch", { kind: mode(), name: name(), seq: seq(), point: chosen()?.id }, (r) => c.switchTo(r.session));
  }
  const branch = computed(() => c.desk().branches.find((x) => x.session === c.sid()));
  const related = computed(() => c.desk().branches.filter((x) => x.parent === c.sid()));
  return (
    <View style={{ gap: 10 }}>
      <View style={wrap}>
        <View style={{ flex: 1, minWidth: 115 }}>
          <PageHeading title={tr("从这里继续", "Branch From Here")} />
        </View>
        <Selector
          id="branch-cut"
          label={seq() ? tr("消息 #", "Message #") + seq() : tr("会话起点", "Start of Chat")}
          width={320}
          options={() =>
            messages().map((m) => ({
              label: "#" + m.seq + "   " + m.body.slice(0, 46),
              checked: m.seq === seq(),
              onSelect: () => {
                c.cut.set(m.seq);
                c.point.set(0);
                manual.set("");
              },
            }))
          }
        />
      </View>
      <Text style={{ ...muted(13), lineHeight: 20, numberOfLines: 3 }}>
        {messages().find((m) => m.seq === seq())?.body ||
          tr("仅带入当前项目，不重放任务和审批。", "Carries over the active project without replaying tasks or approvals.")}
      </Text>
      <Each of={Object.keys(kinds)}>
        {(k) => (
          <ActionButton
            variant="ghost"
            size="sm"
            testID={"kind-" + k()}
            onPress={() => manual.set(k())}
            style={[
              actionLayout.row,
              { ...row, gap: 12, padding: 14, backgroundColor: k() === mode() ? t().faint : t().fill },
            ]}
          >
            <Icon
              name={k() === "dialog" ? "square_pen" : k() === "work" ? "git_branch" : "rotate_ccw"}
              color={k() === mode() ? t().primary : t().muted}
            />
            <View style={{ flex: 1, gap: 4 }}>
              <Text style={text(14, 570)}>
                {kinds[k()]}
                {k() === recommendation() ? tr("  ·  推荐", "  ·  Recommended") : ""}
              </Text>
              <Text style={muted(12)}>
                {k() === "dialog"
                  ? tr("继承对话，共享当前目录。", "Inherit chat and share the current folder.")
                  : k() === "work"
                    ? tr("复制当前项目，包含可复制的未提交文件，跳过隐藏项和依赖。", "Copy project with uncommitted files, skipping hidden items and dependencies.")
                    : tr("从同一时点的检查点还原受管文本，原目录保持不变。", "Restore managed files from this checkpoint without changing the original folder.")}
              </Text>
            </View>
            <If when={k() === mode()}>
              <Icon name="check" color={t().primary} />
            </If>
          </ActionButton>
        )}
      </Each>
      <If when={mode() === "history"}>
        <If
          when={chosen()}
          else={
            <Text style={text(13, 500, t().warning)}>
              {tr("此处没有对应的检查点。可从「检查点」选择其他时刻。", "No matching checkpoint here. Pick another moment in Checkpoints.")}
            </Text>
          }
        >
          {(pt) => (
            <View style={{ gap: 6 }}>
              <Selector
                id="branch-snapshot"
                label={pt().title + " · " + time(pt().at)}
                options={() =>
                  points().map((x) => ({
                    label: x.title + " · " + time(x.at),
                    checked: x.id === pt().id,
                    onSelect: () => c.point.set(x.id),
                  }))
                }
              />
              <Text style={muted(12)}>
                记录 {pt().files} 个文本文件，跳过 {pt().skipped} 项 · {pt().roots.map(folderName).join("、")}
              </Text>
              <If when={disabled()}>
                <Text style={text(12, 500, t().warning)}>
                  项目不一致，缺少 {missing().join("、") || "对应的关联目录"}。未引入当前文件。
                </Text>
              </If>
            </View>
          )}
        </If>
      </If>
      <View style={{ ...row, gap: 9, marginTop: 4 }}>
        <FormEntry inline id="branch-name" placeholder={tr("分支名称（可选）", "Branch name (optional)")} value={name()} change={name.set} submit={create} />
        <Button primary id="branch-create" label={tr("创建分支", "Create Branch")} disabled={disabled() || c.pending()} action={create} />
      </View>
      <If when={branch()}>
        {(b) => (
          <Button label={tr("返回原会话  ·  ", "Back to Origin  ·  ") + kinds[b().kind] + "  #" + b().seq} action={() => c.switchTo(b().parent)} />
        )}
      </If>
      <Each of={related()} key={(x) => x.session}>
        {(b) => (
          <Button
            label={kinds[b().kind] + "   ·   " + (c.data().sessions.find((x) => x.session === b().session)?.title || tr("打开", "Open"))}
            action={() => c.switchTo(b().session)}
          />
        )}
      </Each>
    </View>
  );
}

function History(p: Props) {
  const c = p.c;
  const name = signal("");
  const preview = signal<Change[]>([]);
  const opened = signal(0);
  const notice = signal("");
  const safe = computed(() => preview().filter((x) => !x.conflict));
  function create() {
    if (name().trim())
      c.deskAction("checkpoint", { name: name() }, () => {
        name.set("");
        opened.set(0);
        notice.set(tr("已保存检查点", "Checkpoint saved"));
      });
  }
  function restore(changes: Change[]) {
    if (c.pending() || !opened() || !changes.length || changes.some((x) => x.conflict || !preview().includes(x))) return;
    c.deskAction("restore", { point: opened(), changes }, (r) => {
      notice.set(tr(`已恢复 ${r.restored} 个文件，恢复前的版本已保留。`, `Restored ${r.restored} files; previous versions kept.`));
      opened.set(0);
      preview.set([]);
    });
  }
  return (
    <View style={{ gap: 12 }}>
      <PageHeading title={tr("检查点", "Checkpoints")} />
      <Text style={{ ...muted(13), lineHeight: 20 }}>
        {tr(
          "自动记录受管写入前和关键节点完成时的文件。手动记录覆盖所有关联项目的 UTF-8 文本，每份不超过 192 KiB。",
          "Automatically captures files before managed writes and at key milestones.",
        )}
      </Text>
      <View style={{ ...row, gap: 8 }}>
        <FormEntry inline id="point-name" placeholder={tr("例如：接口定稿", "e.g. API finalized")} value={name()} change={name.set} submit={create} />
        <Button primary id="point-create" label={tr("创建检查点", "Create Checkpoint")} disabled={!name().trim() || !c.cwd()} action={create} />
      </View>
      <If when={notice()}>
        <Text style={text(13, 500, t().success)}>{notice()}</Text>
      </If>
      <Each of={c.desk().points} key={(x) => x.id}>
        {(pt) => (
          <View style={line()}>
            <View style={wrap}>
              <View style={{ flex: 1, gap: 5 }}>
                <Text style={text(14, 570)}>{pt().title}</Text>
                <Text style={muted(12)}>
                  {time(pt().at)} · {pt().files} 个文件 · 跳过 {pt().skipped} 项
                </Text>
              </View>
              <Button id={"point-branch-" + pt().id} icon="git_branch" label={tr("历史分支", "Branch")} action={() => c.manage("分支", pt().seq, pt().id)} />
              <Button
                id={"preview-" + pt().id}
                label={opened() === pt().id ? tr("收起", "Hide") : tr("预览恢复", "Preview Restore")}
                action={() => {
                  if (opened() === pt().id) {
                    opened.set(0);
                    return;
                  }
                  c.deskAction("preview", { point: pt().id }, (v) => {
                    notice.set("");
                    preview.set(v);
                    opened.set(pt().id);
                  });
                }}
              />
            </View>
            <If when={opened() === pt().id}>
              <Text style={muted(12)}>{pt().roots.map(folderName).join("、")}</Text>
              <If when={!preview().length}>
                <Text style={muted()}>{tr("受管文件与检查点一致。", "Managed files match this checkpoint.")}</Text>
              </If>
              <If when={preview().length > safe().length}>
                <StateLine
                  tone="waiting"
                  icon="circle_alert"
                  title={tr(`${preview().length - safe().length} 个文件有后续修改，已排除`, `${preview().length - safe().length} files modified later (excluded)`)}
                  detail={tr("可以恢复其余文件，或从检查点创建历史分支进行对照。", "Restore the remaining files or branch from this checkpoint to compare.")}
                />
              </If>
              <Each of={preview()} key={(x) => x.root + "/" + x.path}>
                {(x) => (
                  <View style={{ gap: 6, paddingVertical: 7 }}>
                    <Text style={text(13, 550)}>
                      {x().kind} {folderName(x().root)} / {x().path}
                    </Text>
                    <Text style={muted(11)}>{x().root}</Text>
                    <If when={x().diff.startsWith("---")} else={<Text style={muted()}>{x().diff}</Text>}>
                      <DiffView
                        {...codeMetrics}
                        styles={diffStyles()}
                        patch={x().diff}
                        lineNumbers
                        layout="unified"
                        softWrap
                        style={{ height: Math.max(110, Math.min(330, x().diff.split("\n").length * 21)), borderRadius: radii.field }}
                      />
                    </If>
                    <View style={wrap}>
                      <If when={x().conflict} else={<Button label={tr("仅恢复此文件", "Restore File")} action={() => restore([x()])} />}>
                        <Text style={text(12, 550, t().warning)}>
                          {tr("有未记录的修改，保留当前内容。可在历史分支中对照。", "Unrecorded changes detected; current file preserved.")}
                        </Text>
                      </If>
                    </View>
                  </View>
                )}
              </Each>
              <If when={safe().length > 0}>
                <View style={{ ...row, justifyContent: "flex-end", gap: 8 }}>
                  <Button label={tr("取消", "Cancel")} action={() => opened.set(0)} />
                  <Button
                    primary
                    id="restore-safe"
                    label={
                      safe().length === preview().length
                        ? tr("确认恢复全部", "Restore All")
                        : tr(`保留冲突，恢复其余 ${safe().length} 个`, `Keep conflicts, restore ${safe().length}`)
                    }
                    action={() => restore(safe())}
                  />
                </View>
              </If>
            </If>
          </View>
        )}
      </Each>
    </View>
  );
}

function Search(p: Props) {
  const c = p.c;
  const query = signal("");
  const hits = signal<{ title: string; session: number; text: string; turn?: number; matches: number[] }[]>([]);
  const searched = signal(false);
  function find() {
    c.deskAction("search", { query: query() }, (r) => {
      hits.set(r);
      searched.set(true);
    });
  }
  return (
    <View style={{ gap: 20 }}>
      <View style={{ gap: 5 }}>
        <Text style={text(22, 620, t().ink)}>{tr(`搜索「${c.here()}」`, `Search "${c.here()}"`)}</Text>
        <Text style={muted(13)}>
          {tr("按会话标题、项目路径或消息内容快速检索并跳转。", "Search across chat titles, project paths, and message history.")}
        </Text>
      </View>

      <View style={{ ...row, gap: 8 }}>
        <View style={{ flex: 1 }}>
          <Input
            size="md"
            testID="desk-query"
            accessibilityLabel={tr("搜索会话与消息", "Search chats and messages")}
            placeholder={tr("输入关键词搜索会话标题、路径或消息内容…", "Search chat titles, paths, or message content…")}
            value={query()}
            onChange={({ value }) => query.set(value)}
            onSubmit={find}
          />
        </View>
        <ActionButton variant="default" size="md" onPress={find}>
          <Icon name="search" size={14} color={t().contrast} />
          {tr("搜索", "Search")}
        </ActionButton>
      </View>

      <If when={searched() && !hits().length}>
        <View
          style={{
            paddingVertical: 32,
            alignItems: "center",
            gap: 6,
            borderRadius: radii.sheet,
            backgroundColor: t().fill,
            borderWidth: 1,
            borderColor: t().line,
          }}
        >
          <Icon name="search" size={18} color={t().muted} />
          <Text style={text(13.5, 520, t().copy)}>{tr("没有匹配的会话", "No matching chats")}</Text>
          <Text style={muted(12)}>{tr("尝试更换关键词，或按 ⌘K 呼出全局命令面板。", "Try different keywords, or press ⌘K for the command palette.")}</Text>
        </View>
      </If>

      <If when={hits().length > 0}>
        <View
          style={{
            borderRadius: radii.sheet,
            backgroundColor: t().fill,
            borderWidth: 1,
            borderColor: t().line,
            overflow: "hidden",
          }}
        >
          <Each of={hits()} key={(x) => x.session}>
            {(h, i) => (
              <ActionButton
                variant="ghost"
                size="sm"
                onPress={() => (h().turn ? c.jumpTurn(h().session, h().turn!, h().matches, query()) : c.switchTo(h().session))}
                style={[
                  actionLayout.stack,
                  {
                    paddingHorizontal: 16,
                    paddingVertical: 13,
                    gap: 4,
                    borderRadius: 0,
                    borderTopWidth: i() === 0 ? 0 : 1,
                    borderColor: t().line,
                  },
                ]}
              >
                <Text style={{ ...text(14, 560, t().ink), numberOfLines: 1 }}>{h().title}</Text>
                <Text style={{ ...muted(12.5), lineHeight: 18, numberOfLines: 2 }}>{h().text}</Text>
              </ActionButton>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

export function Desk(p: Props) {
  const c = p.c;
  const tab = c.deskTab;
  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ paddingHorizontal: 32, paddingVertical: 28 }}>
      <View style={{ alignSelf: "center", width: "100%", maxWidth: 680, gap: 24 }}>
        <If when={tab() !== "空间" && tab() !== "搜索"}>
          <View style={{ width: "100%", maxWidth: 295 }}>
            <Segments
              tabs
              compact
              id="desk"
              label={tr("会话工作区", "Workspace Sections")}
              options={tabs.slice(0, 3)}
              selected={tabs.indexOf(tab())}
              change={(i) => c.manage(tabs[i])}
            />
          </View>
        </If>
        <If when={tab() === "空间"}>
          <Spaces c={c} />
        </If>
        <If when={tab() === "项目"}>
          <Projects c={c} />
        </If>
        <If when={tab() === "搜索"}>
          <Search c={c} />
        </If>
        <If when={tab() === "分支" || tab() === "检查点"}>
          <If
            when={!!c.sid()}
            else={
              <ActionButton
                variant="default"
                size="sm"
                onPress={() => c.deskAction("newSession", { path: c.project() }, (r) => c.switchTo(r.session))}
              >
                {tr("先创建会话", "Start a Chat First")}
              </ActionButton>
            }
          >
            <If when={tab() === "分支"}>
              <Branch c={c} />
            </If>
            <If when={tab() === "检查点"}>
              <History c={c} />
            </If>
          </If>
        </If>
      </View>
    </Scroll>
  );
}
