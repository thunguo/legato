import { radii, actionLayout } from "./design";
import { Button as ActionButton, Input } from "nsh-longbridge";
import { View, Text, Scroll, signal, computed, type ViewRef } from "nsh";
import { type Client, folderName } from "./client";
import { Permission } from "./options";
import { Sheet, WhisperTip } from "./surfaces";
import { searchText } from "./formControls";
import { tr } from "./i18n/index.ts";
import { fadeOut, Icon, IconButton, motion, row, center, text, muted, theme as t } from "./common";

type GitMarkKind = "branch" | "open" | "merged" | "closed";

function GitBranchMark(p: { kind?: GitMarkKind; dirty?: boolean; size?: number }) {
  const kind = () => p.kind || "branch";
  const size = () => p.size ?? 14;
  const iconName = () =>
    kind() === "open" ? "octicon_git_pr" :
    kind() === "merged" ? "octicon_git_merge" :
    kind() === "closed" ? "octicon_git_pr_closed" : "octicon_git_branch";
  const color = () =>
    kind() === "open" ? t().gitOpen :
    kind() === "merged" ? t().gitMerged :
    kind() === "closed" ? t().gitClosed : t().muted;
  return <View style={{ ...center, width: size() + 2, height: size() + 2, flexShrink: 0 }}>
    <Icon name={iconName()} size={size()} color={color()}/>
    <If when={p.dirty}>
      <View testID="git-dirty-dot" style={{
        position: "absolute", top: 0, right: -1,
        width: 3, height: 3, borderRadius: radii.round,
        backgroundColor: t().dirty,
        boxShadow: `0 0 0 1.4px ${t().dirty}38, 0 0 4.5px ${t().dirty}66`
      }}/>
    </If>
  </View>;
}

const dockBtn = () => ({
  ...row, height: 26, paddingHorizontal: 8, gap: 6, borderRadius: radii.inner, ...motion(90)
});
const menuItem = () => ({
  ...row, height: 28, paddingHorizontal: 8, gap: 7, borderRadius: radii.inner, ...motion(80)
});
const menuLabel = () => ({
  ...muted(10.5, 500), paddingHorizontal: 8, paddingTop: 4, paddingBottom: 3
});

function ProjectControl(p: { c: Client; focus: () => void }) {
  const { c } = p;
  const open = signal(false);
  let anchor!: ViewRef;
  const close = () => { fadeOut(); open.set(false); p.focus(); };
  const label = () => c.cwd() ? folderName(c.cwd()!) : (c.sid() ? tr("独立会话","Standalone") : tr("选择项目","Select Project"));
  const paths = computed(() => [...new Set([...c.projects(), ...(c.cwd() ? [c.cwd()!] : [])])]);
  const toggle = () => {
    if (!c.sid() && !c.projects().length && !c.project()) {
      void c.pick();
      return;
    }
    if (open()) close();
    else open.set(true);
  };
  return <View ref={v => anchor = v} style={{ flexShrink: 1, minWidth: 0 }}>
    <ActionButton variant="ghost" size="sm" testID={c.sid() ? "dock-project" : "select-project"}
      accessibilityLabel={c.cwd() ? tr("项目 ", "Project ") + folderName(c.cwd()!) : tr("选择项目", "Select Project")}
      tooltip={c.cwd() || tr("选择项目文件夹，或直接独立对话", "Select a project folder or chat standalone")}
      expanded={open()} onPress={toggle}
      style={[actionLayout.row, { ...dockBtn(), maxWidth: 180, backgroundColor: open() ? t().hover : "transparent" }]}
      hoverStyle={{ backgroundColor: t().hover }}>
      <Icon name="folder" size={13.5} color={t().muted}/>
      <Text style={{ ...text(12.5, 450, c.cwd() ? t().copy : t().muted), numberOfLines: 1, flexShrink: 1 }}>{label()}</Text>
      <Icon name="chevron_down" size={11} color={t().muted}/>
    </ActionButton>
    <If when={open()}>
      <Sheet anchor={anchor} width={238} top={!!c.sid()} close={close}>
        <View style={{ padding: 2, gap: 1 }}>
          <Text style={menuLabel()}>{tr("项目", "Projects")}</Text>
          <ActionButton variant="ghost" size="sm" testID="project-independent"
            selected={!c.cwd()}
            onPress={() => { close(); c.chooseProject(null); }}
            style={[actionLayout.row, { ...menuItem(), backgroundColor: !c.cwd() ? t().hover : "transparent" }]}
            hoverStyle={{ backgroundColor: t().hover }}>
            <Icon name="square_pen" size={13.5} color={!c.cwd() ? t().primary : t().muted}/>
            <Text style={{ ...text(12.5, !c.cwd() ? 520 : 450), flex: 1, numberOfLines: 1 }}>{tr("独立会话", "Standalone Chat")}</Text>
            <If when={!c.cwd()}><Icon name="check" size={13} color={t().primary}/></If>
          </ActionButton>
          <Each of={paths()}>{(path, i) => {
            const active = () => path() === c.cwd();
            const name = () => folderName(path());
            const parent = () => paths().some(v => v !== path() && folderName(v) === name())
              ? folderName(path().slice(0, -name().length - 1)) : "";
            return <ActionButton variant="ghost" size="sm" testID={"project-option-" + i()}
              tooltip={path()} selected={active()}
              onPress={() => { close(); c.chooseProject(path()); }}
              style={[actionLayout.row, { ...menuItem(), backgroundColor: active() ? t().hover : "transparent" }]}
              hoverStyle={{ backgroundColor: t().hover }}>
              <Icon name="folder" size={13.5} color={active() ? t().primary : t().muted}/>
              <Text style={{ ...text(12.5, active() ? 520 : 450), flex: 1, numberOfLines: 1 }}>{name()}</Text>
              <If when={parent()}><Text style={muted(11)}>{parent()}</Text></If>
              <If when={active()}><Icon name="check" size={13} color={t().primary}/></If>
            </ActionButton>;
          }}</Each>
          <View style={{ height: 1, backgroundColor: t().line, marginVertical: 4, marginHorizontal: 6 }}/>
          <ActionButton variant="ghost" size="sm" testID="open-folder"
            onPress={() => { close(); void c.pick(); }}
            style={[actionLayout.row, menuItem()]}
            hoverStyle={{ backgroundColor: t().hover }}>
            <Icon name="folder_open" size={13.5} color={t().muted}/>
            <Text style={{ ...text(12.5, 450), flex: 1 }}>{tr("打开文件夹…", "Open Folder…")}</Text>
          </ActionButton>
        </View>
      </Sheet>
    </If>
  </View>;
}

function BranchControl(p: { c: Client; focus: () => void }) {
  const { c } = p;
  const open = signal(false);
  const query = signal("");
  let anchor!: ViewRef;
  const brief = () => c.repoBrief();
  const current = () => brief()?.branch || brief()?.head?.slice(0, 7) || "HEAD";
  const dirty = () => !!brief()?.dirty;
  const wtSet = computed(() => new Set(brief()?.worktreeBranches || []));
  const allBranches = computed(() => brief()?.branches || []);
  const needle = computed(() => query().trim());
  const filtered = computed(() => {
    const q = needle().toLowerCase();
    return q ? allBranches().filter(b => b.toLowerCase().includes(q)) : allBranches();
  });
  const canCreate = computed(() => {
    const q = needle();
    return !!q && !allBranches().some(b => b.toLowerCase() === q.toLowerCase());
  });
  const close = () => { fadeOut(); open.set(false); query.set(""); p.focus(); };
  const toggle = () => {
    if (open()) { close(); return; }
    open.set(true);
    void c.loadRepoBrief();
  };
  async function pickBranch(name: string, create = false) {
    if (!create && name === brief()?.branch) { close(); return; }
    const ok = await c.switchBranch(name, create);
    if (ok) close();
  }
  return <View ref={v => anchor = v} style={{ flexShrink: 1, minWidth: 0 }}>
    <WhisperTip title={dirty() ? tr("本地分支 · 有未提交更改", "Local Branch · Uncommitted changes") : tr("本地分支", "Local Branch")} detail={current()} disabled={open()}>
      <ActionButton variant="ghost" size="sm" testID="dock-branch"
        accessibilityLabel={tr("分支 ", "Branch ") + current()}
        expanded={open()} disabled={c.repoBusy()} onPress={toggle}
        style={[actionLayout.row, { ...dockBtn(), maxWidth: c.chatWidth() < 560 ? 132 : 216, backgroundColor: open() ? t().hover : "transparent" }]}
        hoverStyle={{ backgroundColor: t().hover }}>
        <GitBranchMark kind="branch" dirty={dirty()} size={14}/>
        <Text style={{ ...text(12.5, 450, t().copy), numberOfLines: 1, flexShrink: 1 }}>{current()}</Text>
        <Icon name="chevron_down" size={11} color={t().muted}/>
      </ActionButton>
    </WhisperTip>
    <If when={open()}>
      <Sheet anchor={anchor} width={258} top={!!c.sid()} close={close}>
        <View style={{ padding: 2, gap: 1 }}>
          <View style={{ ...row, gap: 6, height: 28, marginHorizontal: 4, marginBottom: 4, paddingLeft: 8, paddingRight: 4, borderRadius: radii.inner, backgroundColor: t().fill }}>
            <Icon name="search" size={12} color={t().muted}/>
            <Input cleanable={false} variant="unstyled" testID="branch-search"
              accessibilityLabel={tr("搜索或新建分支", "Search or create branch")} placeholder={tr("搜索或新建分支…", "Search or create branch…")}
              autoFocus autoCorrect={false} value={query()}
              onChange={e => query.set(e.value)}
              onSubmit={() => {
                if (canCreate()) void pickBranch(needle(), true);
                else if (filtered().length) void pickBranch(filtered()[0]!, false);
              }}
              style={searchText(24, 12)}/>
            <If when={query()}><IconButton label={tr("清空", "Clear")} icon="x" size={11} action={() => query.set("")}/></If>
          </View>
          <Text style={menuLabel()}>{tr("本地分支", "Local Branches")}</Text>
          <If when={filtered().length}>
            <Scroll style={{ maxHeight: 224 }}>
              <Each of={filtered()}>{(b, i) => {
                const active = () => b() === brief()?.branch;
                const inWt = () => wtSet().has(b());
                return <ActionButton variant="ghost" size="sm" testID={"branch-option-" + i()}
                  disabled={c.repoBusy() || inWt()}
                  tooltip={inWt() ? tr("该分支已在另一工作树检出", "Checked out in another worktree") : b()}
                  selected={active()}
                  onPress={() => void pickBranch(b(), false)}
                  style={[actionLayout.row, { ...menuItem(), opacity: inWt() ? 0.55 : 1, backgroundColor: active() ? t().hover : "transparent" }]}
                  hoverStyle={{ backgroundColor: t().hover }}>
                  <GitBranchMark kind="branch" dirty={active() && dirty()} size={13.5}/>
                  <Text style={{ ...text(12.5, active() ? 520 : 450), flex: 1, numberOfLines: 1 }}>{b()}</Text>
                  <If when={inWt()}><Text style={muted(10.5)}>{tr("工作树", "Worktree")}</Text></If>
                  <If when={active()}><Icon name="check" size={13} color={t().primary}/></If>
                </ActionButton>;
              }}</Each>
            </Scroll>
          </If>
          <If when={!filtered().length && !canCreate()}>
            <Text style={{ ...muted(12), paddingHorizontal: 9, paddingVertical: 8 }}>{tr("暂无本地分支", "No local branches")}</Text>
          </If>
          <If when={canCreate()}>
            <View style={{ height: 1, backgroundColor: t().line, marginVertical: 4, marginHorizontal: 6 }}/>
            <ActionButton variant="ghost" size="sm" testID="branch-create"
              disabled={c.repoBusy()}
              onPress={() => void pickBranch(needle(), true)}
              style={[actionLayout.row, menuItem()]}
              hoverStyle={{ backgroundColor: t().hover }}>
              <Icon name="plus" size={13.5} color={t().primary}/>
              <Text style={{ ...text(12.5, 500, t().primary), flex: 1, numberOfLines: 1 }}>{tr("创建并切换到 ", "Create & switch to ")}{needle()}</Text>
            </ActionButton>
          </If>
        </View>
      </Sheet>
    </If>
  </View>;
}

function WorktreeControl(p: { c: Client; focus: () => void }) {
  const { c } = p;
  const open = signal(false);
  let anchor!: ViewRef;
  const brief = () => c.repoBrief();
  const isWt = () => !!brief()?.isWorktree;
  const trees = computed(() => brief()?.worktrees || []);
  const close = () => { fadeOut(); open.set(false); p.focus(); };
  const toggle = () => {
    if (open()) { close(); return; }
    open.set(true);
    void c.loadRepoBrief();
  };
  return <View ref={v => anchor = v} style={{ flexShrink: 0 }}>
    <WhisperTip
      title={isWt() ? tr("工作树", "Worktree") : tr("本地", "Local")}
      detail={
        isWt()
          ? tr("当前运行于隔离工作树", "Running in an isolated git worktree")
          : tr("当前运行于本地目录", "Running in the local workspace directory")
      }
      disabled={open()}
    >
      <ActionButton variant="ghost" size="sm" testID="dock-worktree"
        accessibilityLabel={isWt() ? tr("工作树", "Worktree") : tr("本地", "Local")}
        expanded={open()} disabled={c.repoBusy()} onPress={toggle}
        style={[actionLayout.row, { ...dockBtn(), paddingHorizontal: c.chatWidth() < 480 ? 6 : 8, backgroundColor: open() ? t().hover : "transparent" }]}
        hoverStyle={{ backgroundColor: t().hover }}>
        <Icon name={isWt() ? "octicon_git_branch" : "laptop"} size={13.5} color={t().muted}/>
        <If when={c.chatWidth() >= 480}><Text style={muted(12.5, 450)}>{isWt() ? tr("工作树", "Worktree") : tr("本地", "Local")}</Text></If>
        <Icon name="chevron_down" size={11} color={t().muted}/>
      </ActionButton>
    </WhisperTip>
    <If when={open()}>
      <Sheet anchor={anchor} width={236} top={!!c.sid()} close={close}>
        <View style={{ padding: 2, gap: 1 }}>
          <Text style={menuLabel()}>{tr("工作区", "Workspace")}</Text>
          <If when={trees().length > 1} else={
            <ActionButton variant="ghost" size="sm" testID="wt-local" selected={!isWt()}
              onPress={close}
              style={[actionLayout.row, { ...menuItem(), backgroundColor: !isWt() ? t().hover : "transparent" }]}
              hoverStyle={{ backgroundColor: t().hover }}>
              <Icon name="laptop" size={13.5} color={!isWt() ? t().primary : t().muted}/>
              <Text style={{ ...text(12.5, !isWt() ? 520 : 450), flex: 1 }}>{tr("本地", "Local")}</Text>
              <If when={!isWt()}><Icon name="check" size={13} color={t().primary}/></If>
            </ActionButton>
          }>
            <Each of={trees()}>{(w, i) => {
              const name = () => w().branch || folderName(w().path);
              return <ActionButton variant="ghost" size="sm" testID={"wt-item-" + i()}
                selected={w().current} tooltip={w().path}
                onPress={() => { close(); if (!w().current) c.chooseProject(w().path); }}
                style={[actionLayout.row, { ...menuItem(), backgroundColor: w().current ? t().hover : "transparent" }]}
                hoverStyle={{ backgroundColor: t().hover }}>
                <Icon name={i() === 0 ? "laptop" : "octicon_git_branch"} size={13.5} color={w().current ? t().primary : t().muted}/>
                <Text style={{ ...text(12.5, w().current ? 520 : 450), flex: 1, numberOfLines: 1 }}>{i() === 0 ? tr("本地 · ", "Local · ") + name() : name()}</Text>
                <If when={w().current}><Icon name="check" size={13} color={t().primary}/></If>
              </ActionButton>;
            }}</Each>
          </If>
          <View style={{ height: 1, backgroundColor: t().line, marginVertical: 4, marginHorizontal: 6 }}/>
          <ActionButton variant="ghost" size="sm" testID="wt-create" disabled={c.repoBusy()}
            onPress={() => { close(); void c.createWorktreeSession(); }}
            style={[actionLayout.row, menuItem()]}
            hoverStyle={{ backgroundColor: t().hover }}>
            <Icon name="plus" size={13.5} color={t().muted}/>
            <Text style={{ ...text(12.5, 450), flex: 1 }}>{tr("新建隔离工作树…", "New Isolated Worktree…")}</Text>
          </ActionButton>
        </View>
      </Sheet>
    </If>
  </View>;
}

export function WorkspaceDock(p: { c: Client; focus: () => void }) {
  const { c, focus } = p;
  const isRepo = () => !!c.cwd() && !!c.repoBrief()?.isRepo;
  return <View testID="workspace-dock" style={{
    ...row, justifyContent: "space-between", gap: 6,
    paddingHorizontal: 6, paddingTop: 4, paddingBottom: 3, minHeight: 33
  }}>
    <View style={{ ...row, gap: 2, flexShrink: 1, minWidth: 0 }}>
      <ProjectControl c={c} focus={focus}/>
      <If when={isRepo()}>
        <BranchControl c={c} focus={focus}/>
        <WorktreeControl c={c} focus={focus}/>
      </If>
    </View>
    <View style={{ ...row, gap: 2, flexShrink: 0 }}>
      <If when={!c.planning() && !!c.cwd() && (!c.multi() || c.mode() !== "talk")}>
        <Permission c={c} compact/>
      </If>
    </View>
  </View>;
}
