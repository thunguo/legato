import { actionLayout, codeMetrics, diffStyles, radii } from "./design";
import { Button as ActionButton, Input, Spinner } from "nsh-longbridge";
import { View, Text, Scroll, signal, computed, untracked, type ScrollRef } from "nsh";
import { DiffView } from "nsh/base";
import { Selector, projectOptions } from "./navigationMenu";
import { type Client, request, folderName } from "./client";
import { tr } from "./i18n/index.ts";
import { IconButton, Button, Icon, Empty, row, text, muted, tabular, theme as t } from "./common";
import { InsetGroup, MetricPill } from "./surfaces";
import { Option, field, Note } from "./deliveryControls";
import { Segments } from "./controls";
import type { GitTurnDiffResult, TurnDiffScope } from "./generated/protocol.ts";
import {
  v2ActiveWorkspaceId,
  v2GitTurnDiff,
  v2RunsForThread,
  v2ThreadUuidForSession,
  v2WorkspaceForPath,
} from "./v2Bridge";

type File = { state: string; staged?: boolean; path: string };
type Repo = { head: string; branch: string; files: File[]; trees: string };
type Plan = { stamp: string; title: string; detail: string; args: object; label: string; patch: string };
type WorktreeRow = { branch: string; path: string; current: boolean };

function parseWorktrees(raw: string, currentRoot: string): WorktreeRow[] {
  const norm = (s: string) => s.replace(/^\/private(?=\/(?:tmp|var)\b)/, "").replace(/\/+$/, "");
  const cur = norm(currentRoot);
  return raw
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean)
    .map((line) => {
      const sp = line.indexOf(" ");
      const branch = sp > 0 ? line.slice(0, sp) : "detached";
      const path = sp > 0 ? line.slice(sp + 1).trim() : line;
      return { branch, path, current: norm(path) === cur };
    });
}

function shortTreePath(path: string): string {
  const parts = path.split("/").filter(Boolean);
  return parts.length <= 2 ? path : "…/" + parts.slice(-2).join("/");
}

export function Git(p: { c: Client }) {
  const c = p.c,
    chosen = signal("");
  const roots = computed(() => (c.sid() ? c.desk().projects : [c.cwd() || ""]));
  const root = computed(() => (roots().includes(chosen()) ? chosen() : c.cwd() || ""));
  return (
    <View style={{ flex: 1, minWidth: 0 }}>
      <If when={roots().length > 1}>
        <View style={{ paddingHorizontal: 10, paddingTop: 6 }}>
          <Selector
            id="git-project"
            plain
            title={tr("选择项目", "Select Project")}
            label={folderName(root())}
            options={() => projectOptions(roots(), root(), chosen.set)}
          />
        </View>
      </If>
      <Each of={[root()]} key={(r) => r}>
        {(r) => <Repository c={c} root={r()} />}
      </Each>
    </View>
  );
}

/**
 * Clean 100%-live Working Tree Git panel backed directly by daemon RPCs:
 * `git.status`, `git.stage`, `git.commit`, `git.generate_commit`, `git.push`.
 * Zero hollow v1 History/Branch/Forge/Permissions tabs.
 */
function Repository(p: { c: Client; root: string }) {
  const { c, root } = p,
    sid = c.sid(),
    space = c.desk().id;
  const showLog = signal(false);
  const data = signal<Repo | null>(null),
    problem = signal(""),
    note = signal(""),
    busy = signal(false);
  const active = signal<File | null>(null),
    staged = signal(false),
    activePatch = signal(""),
    diffLoading = signal(false),
    splitDiff = signal(false),
    diffScope = signal<"working" | TurnDiffScope>("working"),
    turnDiffData = signal<GitTurnDiffResult | null>(null),
    turnDiffBusy = signal(false);
  const msg = signal(""),
    plan = signal<Plan | null>(null);

  async function loadTurnScopeDiff(scope: TurnDiffScope) {
    const wsId = v2WorkspaceForPath(root)?.id ?? v2ActiveWorkspaceId();
    const tid = v2ThreadUuidForSession(c.sid());
    if (!wsId) return;
    turnDiffBusy.set(true);
    try {
      const runs = tid ? v2RunsForThread(tid) : [];
      const latestRunId = runs[runs.length - 1]?.id ?? null;
      const res = await v2GitTurnDiff({
        workspace_id: wsId,
        run_id: scope === "turn" ? latestRunId : null,
        scope,
      });
      turnDiffData.set(res);
    } catch (e) {
      problem.set((e as Error).message);
      turnDiffData.set(null);
    } finally {
      turnDiffBusy.set(false);
    }
  }
  let scroll: ScrollRef | undefined,
    offset = 0,
    beforePlan = 0,
    diffSeq = 0;

  function cancelPlan() {
    plan.set(null);
    requestAnimationFrame(() => scroll?.scrollTo({ y: beforePlan, animated: false }));
  }

  const ask = <T,>(args: object) => request<T>("git", { session: sid, root, cwd: root, _space: space, ...args });

  async function inspectFile(file: File, isStaged: boolean) {
    if (active()?.path === file.path && staged() === isStaged) {
      active.set(null);
      activePatch.set("");
      return;
    }
    const seq = ++diffSeq;
    active.set(file);
    staged.set(isStaged);
    activePatch.set("");
    diffLoading.set(true);
    try {
      const res = await ask<{ patch?: string }>({ action: "diff", path: file.path, staged: isStaged });
      if (seq === diffSeq) activePatch.set(res?.patch || "");
    } catch {
      if (seq === diffSeq) activePatch.set("");
    } finally {
      if (seq === diffSeq) diffLoading.set(false);
    }
  }

  async function go(run: () => Promise<void>) {
    if (busy()) return;
    busy.set(true);
    problem.set("");
    note.set("");
    try {
      await run();
    } catch (e) {
      problem.set((e as Error).message);
    } finally {
      busy.set(false);
    }
  }

  async function load() {
    const r = await ask<Repo>({ action: "view" });
    data.set(r);
    const prev = active();
    if (prev && !r.files.some((f) => f.path === prev.path && Boolean(f.staged) === staged())) {
      active.set(null);
      activePatch.set("");
    }
  }

  untracked(() => void go(load));

  async function toggleStage(file: File, isStaged: boolean) {
    await go(async () => {
      await ask({ action: isStaged ? "unstage" : "stage", path: file.path, confirm: true });
      note.set(
        isStaged
          ? tr(`已取消暂存 ${file.path}`, `Unstaged ${file.path}`)
          : tr(`已暂存 ${file.path}`, `Staged ${file.path}`),
      );
      await load();
    });
  }

  async function toggleStageAll(list: File[], isStaged: boolean) {
    if (!list.length) return;
    await go(async () => {
      await ask({
        action: isStaged ? "unstage" : "stage",
        paths: list.map((f) => f.path),
        confirm: true,
      });
      note.set(
        isStaged
          ? tr(`已取消暂存全部 ${list.length} 个文件`, `Unstaged all ${list.length} file(s)`)
          : tr(`已暂存全部 ${list.length} 个文件`, `Staged all ${list.length} file(s)`),
      );
      await load();
    });
  }

  function preview(action: "commit" | "push") {
    const args = { action, message: msg().trim() };
    void go(async () => {
      const result = await ask<Pick<Plan, "stamp" | "title" | "detail">>(args);
      const label = action === "commit" ? tr("确认提交", "Confirm Commit") : tr("确认推送", "Confirm Push");
      beforePlan = offset;
      plan.set({ ...result, args, label, patch: "" });
      requestAnimationFrame(() => scroll?.scrollTo({ y: 0, animated: false }));
    });
  }

  function confirm() {
    const prev = plan();
    if (!prev) return;
    void go(async () => {
      plan.set(null);
      await ask({ ...prev.args, confirm: true, stamp: prev.stamp });
      note.set(tr("操作已完成", "Completed"));
      msg.set("");
      await load();
    });
  }

  function draft(value: string) {
    if (c.draft().trim() || c.materials().length) {
      c.error.set(tr("请先处理会话草稿", "Clear your chat draft first"));
      return;
    }
    c.compose(value, c.target());
    c.permission("read");
  }

  const summary = () => data()?.files || [];
  const stagedFiles = computed(() => summary().filter((f) => Boolean(f.staged)));
  const unstagedFiles = computed(() => summary().filter((f) => !f.staged));

  return (
    <Scroll
      ref={(v) => (scroll = v)}
      onScroll={(e) => {
        offset = e.offset.y;
      }}
      style={{ flex: 1 }}
      contentStyle={{ gap: 14, paddingHorizontal: 14, paddingBottom: 22, paddingTop: 12 }}
    >
      <If when={busy()}>
        <Text style={muted(12)}>{tr("正在读取工作树状态…", "Checking working tree…")}</Text>
      </If>
      <If when={problem()}>
        <View style={{ gap: 8 }}>
          <Text style={text(13, 500, t().warning)}>
            {/not a git repository|不是.*仓库|非 Git 仓库/i.test(problem())
              ? tr("当前目录不是 Git 仓库。", "This folder is not a Git repository.")
              : tr("无法读取仓库状态，请检查路径与 Git 配置。", "Could not read Git status.")}
          </Text>
          <View style={row}>
            <Button label={showLog() ? tr("收起详情", "Hide Details") : tr("查看错误", "Show Error")} action={() => showLog.update((v) => !v)} />
          </View>
          <If when={showLog()}>
            <Text style={muted(12)}>{problem()}</Text>
          </If>
        </View>
      </If>
      <If when={note()}>
        <Note body={note()} />
      </If>

      <If when={data()}>
        {(r) => (
          <View style={{ gap: 14 }}>
            {/* Branch Header */}
            <View style={{ ...row, gap: 8, alignItems: "center" }}>
              <Icon name="git_branch" size={15} color={t().primary} />
              <Text style={{ ...text(14, 600), flex: 1, numberOfLines: 1 }}>{r().branch || tr("分离 HEAD", "Detached HEAD")}</Text>
              <Text style={{ fontFamily: "Menlo", fontSize: 11.5, color: t().muted }}>
                {r().head.slice(0, 8) || tr("初始提交", "Initial")}
              </Text>
              <IconButton label={tr("刷新仓库", "Refresh Git")} icon="rotate_ccw" size={13} action={() => { plan.set(null); void go(load); }} />
            </View>

            {/* Diff Scope Switcher: Working Tree / Turn Snapshot / Session Snapshot */}
            <Segments
              id="git-diff-scope"
              label={tr("变更范围", "Diff Scope")}
              tabs
              compact
              selected={diffScope() === "working" ? 0 : diffScope() === "turn" ? 1 : 2}
              options={[
                tr("工作区", "Working"),
                tr("本轮快照", "Turn"),
                tr("会话累计", "Session"),
              ]}
              change={(i) => {
                const next = i === 0 ? "working" : i === 1 ? "turn" : "session";
                diffScope.set(next);
                if (next !== "working") {
                  void loadTurnScopeDiff(next);
                }
              }}
            />

            <If when={diffScope() !== "working"}>
              <View
                testID="git-turn-diff-panel"
                style={{
                  borderRadius: radii.sheet,
                  borderWidth: 1,
                  borderColor: t().line,
                  backgroundColor: t().raised,
                  overflow: "hidden",
                }}
              >
                <View
                  style={{
                    ...row,
                    gap: 8,
                    paddingHorizontal: 10,
                    paddingVertical: 7,
                    borderBottomWidth: 1,
                    borderColor: t().line,
                    backgroundColor: t().fill,
                    alignItems: "center",
                  }}
                >
                  <Icon name="file_diff" size={12.5} color={t().primary} />
                  <Text style={{ ...text(12, 560), flex: 1, numberOfLines: 1 }}>
                    {diffScope() === "turn"
                      ? tr("本轮私有 Ref 差异", "Turn Private-Ref Diff")
                      : tr("会话累计私有 Ref 差异", "Session Cumulative Diff")}
                  </Text>
                  <If when={turnDiffData()}>
                    {(td) => {
                      const add = () => td().files.reduce((s, f) => s + f.additions, 0);
                      const del = () => td().files.reduce((s, f) => s + f.deletions, 0);
                      return (
                        <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().muted }}>
                          {`${td().files.length}f · +${add()} −${del()}`}
                        </Text>
                      );
                    }}
                  </If>
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    onPress={() => splitDiff.update((v) => !v)}
                    style={[actionLayout.row, { paddingHorizontal: 5, height: 22 }]}
                  >
                    <Text style={muted(11, 500)}>{splitDiff() ? tr("单栏", "Unified") : tr("并排", "Split")}</Text>
                  </ActionButton>
                </View>
                <If
                  when={!turnDiffBusy()}
                  else={
                    <View style={{ ...row, gap: 8, padding: 14, alignItems: "center" }}>
                      <Spinner size="sm" />
                      <Text style={muted(12)}>{tr("正在计算快照差异…", "Computing snapshot diff…")}</Text>
                    </View>
                  }
                >
                  <If
                    when={turnDiffData()?.diff_text.includes("@@")}
                    else={
                      <Text style={{ ...muted(12), padding: 14 }}>
                        {tr("当前尚无该范围的私有快照差异（运行一轮带文件改动的任务后自动记录）。", "No private-ref diff recorded for this scope yet.")}
                      </Text>
                    }
                  >
                    <DiffView
                      {...codeMetrics}
                      styles={diffStyles()}
                      testID="git-turn-diff-view"
                      patch={turnDiffData()!.diff_text}
                      language={turnDiffData()!.files[0]?.path || "diff"}
                      layout={splitDiff() ? "split" : "unified"}
                      lineNumbers
                      softWrap
                      style={{ height: 280 }}
                    />
                  </If>
                </If>
              </View>
            </If>

            {/* Confirmation Preview */}
            <If when={plan()}>
              {(v) => (
                <View style={{ gap: 10 }}>
                  <Text style={text(13.5, 600)}>{v().title}</Text>
                  <Text style={muted(12)}>{root}</Text>
                  <If when={v().patch} else={<Note body={v().detail} mono />}>
                    <DiffView {...codeMetrics} styles={diffStyles()} testID="stage-preview" patch={v().patch} layout="unified" lineNumbers softWrap style={{ height: 220 }} />
                  </If>
                  <View style={{ ...row, gap: 8, justifyContent: "flex-end", flexWrap: "wrap" }}>
                    <Button id="git-cancel" label={tr("取消", "Cancel")} disabled={busy()} action={cancelPlan} />
                    <Button id="git-confirm" label={v().label} disabled={busy()} primary action={confirm} />
                  </View>
                </View>
              )}
            </If>

            {/* Working Tree Files */}
            <If when={!plan() && diffScope() === "working"}>
              <If
                when={summary().length > 0}
                else={
                  <Empty
                    icon="check"
                    title={tr("工作区干净", "Working tree clean")}
                    detail={tr("当前分支没有未提交的文件更改。", "No uncommitted changes on this branch.")}
                  />
                }
              >
                <View style={{ gap: 10 }}>
                  <If when={stagedFiles().length > 0}>
                    <View style={{ gap: 4 }}>
                      <View style={{ ...row, alignItems: "center", gap: 6 }}>
                        <Text style={{ ...muted(11.5, 600), ...tabular, flex: 1 }}>
                          {tr(`已暂存（${stagedFiles().length}）`, `STAGED (${stagedFiles().length})`)}
                        </Text>
                        <ActionButton
                          variant="ghost"
                          size="xs"
                          testID="git-unstage-all"
                          disabled={busy()}
                          onPress={() => void toggleStageAll(stagedFiles(), true)}
                          style={[actionLayout.row, { paddingHorizontal: 6, height: 22 }]}
                        >
                          <Text style={muted(11, 520)}>{tr("全部取消暂存", "Unstage All")}</Text>
                        </ActionButton>
                      </View>
                      <Each of={stagedFiles()} key={(f) => "staged-" + f.path}>
                        {(f) => (
                          <View style={{ ...row, gap: 6, alignItems: "center" }}>
                            <View style={{ flex: 1 }}>
                              <Option
                                label={f().path}
                                hint={f().state.trim()}
                                id={"change-index-" + f().path}
                                active={active()?.path === f().path && staged()}
                                action={() => void inspectFile(f(), true)}
                              />
                            </View>
                            <IconButton label={tr("取消暂存", "Unstage")} icon="minus" size={13} action={() => void toggleStage(f(), true)} />
                            <IconButton label={tr("打开文件", "Open File")} icon="square_pen" size={13} action={() => c.locate(root, f().path)} />
                          </View>
                        )}
                      </Each>
                    </View>
                  </If>

                  <If when={unstagedFiles().length > 0}>
                    <View style={{ gap: 4 }}>
                      <View style={{ ...row, alignItems: "center", gap: 6 }}>
                        <Text style={{ ...muted(11.5, 600), ...tabular, flex: 1 }}>
                          {tr(`工作目录（${unstagedFiles().length}）`, `CHANGES (${unstagedFiles().length})`)}
                        </Text>
                        <ActionButton
                          variant="ghost"
                          size="xs"
                          testID="git-stage-all"
                          disabled={busy()}
                          onPress={() => void toggleStageAll(unstagedFiles(), false)}
                          style={[actionLayout.row, { paddingHorizontal: 6, height: 22 }]}
                        >
                          <Text style={text(11, 560, t().primary)}>{tr("暂存全部", "Stage All")}</Text>
                        </ActionButton>
                      </View>
                      <Each of={unstagedFiles()} key={(f) => "wt-" + f.path}>
                        {(f) => (
                          <View style={{ ...row, gap: 6, alignItems: "center" }}>
                            <View style={{ flex: 1 }}>
                              <Option
                                label={f().path}
                                hint={f().state.trim()}
                                id={"change-" + f().path}
                                active={active()?.path === f().path && !staged()}
                                action={() => void inspectFile(f(), false)}
                              />
                            </View>
                            <IconButton label={tr("暂存文件", "Stage File")} icon="plus" size={13} action={() => void toggleStage(f(), false)} />
                            <IconButton label={tr("打开文件", "Open File")} icon="square_pen" size={13} action={() => c.locate(root, f().path)} />
                          </View>
                        )}
                      </Each>
                    </View>
                  </If>

                  {/* Fork/Tower-grade Inline File Diff Preview */}
                  <If when={active()}>
                    {(picked) => (
                      <View
                        testID="git-inline-diff"
                        style={{
                          borderRadius: radii.sheet,
                          borderWidth: 1,
                          borderColor: t().line,
                          backgroundColor: t().raised,
                          overflow: "hidden",
                        }}
                      >
                        <View
                          style={{
                            ...row,
                            gap: 8,
                            paddingHorizontal: 10,
                            paddingVertical: 7,
                            borderBottomWidth: 1,
                            borderColor: t().line,
                            backgroundColor: t().fill,
                            alignItems: "center",
                          }}
                        >
                          <Icon name="file_diff" size={12.5} color={t().primary} />
                          <Text style={{ fontFamily: "Menlo", fontSize: 11.5, fontWeight: 560, color: t().ink, flex: 1, numberOfLines: 1 }}>
                            {picked().path}
                          </Text>
                          <MetricPill
                            label={staged() ? tr("已暂存", "Staged") : tr("工作区", "Working")}
                            tone={staged() ? "success" : "neutral"}
                          />
                          <ActionButton
                            variant="ghost"
                            size="xs"
                            onPress={() => c.locate(root, picked().path, 1)}
                            style={[actionLayout.row, { paddingHorizontal: 5, height: 22 }]}
                          >
                            <Text style={text(11, 520, t().primary)}>{tr("编辑", "Edit")}</Text>
                          </ActionButton>
                          <ActionButton
                            variant="ghost"
                            size="xs"
                            onPress={() => splitDiff.update((v) => !v)}
                            style={[actionLayout.row, { paddingHorizontal: 5, height: 22 }]}
                          >
                            <Text style={muted(11, 500)}>{splitDiff() ? tr("单栏", "Unified") : tr("并排", "Split")}</Text>
                          </ActionButton>
                          <IconButton
                            label={tr("收起差异", "Close Diff")}
                            icon="x"
                            size={12}
                            action={() => {
                              active.set(null);
                              activePatch.set("");
                            }}
                          />
                        </View>
                        <If
                          when={!diffLoading()}
                          else={
                            <View style={{ ...row, gap: 8, padding: 14, alignItems: "center" }}>
                              <Spinner size="sm" />
                              <Text style={muted(12)}>{tr("正在读取文件差异…", "Loading diff…")}</Text>
                            </View>
                          }
                        >
                          <If
                            when={activePatch().includes("@@")}
                            else={
                              <Text style={{ ...muted(12), padding: 12 }}>
                                {activePatch().trim() || tr("该文件暂无文本行差异（可能为二进制或空文件）。", "No textual line diff for this file.")}
                              </Text>
                            }
                          >
                            <DiffView
                              {...codeMetrics}
                              styles={diffStyles()}
                              testID="git-inline-diff-view"
                              patch={activePatch()}
                              language={picked().path}
                              layout={splitDiff() ? "split" : "unified"}
                              lineNumbers
                              softWrap
                              style={{ height: 210 }}
                            />
                          </If>
                        </If>
                      </View>
                    )}
                  </If>
                </View>
              </If>

              {/* Commit & Push Dock */}
              <View style={{ gap: 8, paddingTop: 10, borderTopWidth: 1, borderColor: t().line }}>
                <Input
                  accessibilityLabel={tr("提交信息", "Commit message")}
                  cleanable={false}
                  testID="git-message"
                  placeholder={tr("输入提交信息（留空则自动生成）…", "Commit message (leave blank to auto-generate)…")}
                  value={msg()}
                  onChange={(e) => msg.set(e.value)}
                  style={field()}
                />
                <View style={{ ...row, flexWrap: "wrap", gap: 8 }}>
                  <Button
                    label={tr("提交已暂存变更", "Commit Staged")}
                    primary
                    disabled={busy() || stagedFiles().length === 0}
                    action={() => preview("commit")}
                  />
                  <Button
                    label={tr("推送到远端…", "Push…")}
                    disabled={busy()}
                    action={() => preview("push")}
                  />
                  <Button
                    label={tr("让 AI 拟写说明", "Draft Message")}
                    action={() =>
                      draft(
                        tr(
                          "查看 Git 差异，为当前项目拟写简洁、准确的提交信息。仅回复提交信息。",
                          "Inspect the Git diff and write a concise, accurate commit message. Reply with only the commit message.",
                        ),
                      )
                    }
                  />
                </View>
              </View>

              <If when={r().trees.trim()}>
                {() => {
                  const rows = () => parseWorktrees(r().trees, root);
                  return (
                    <View style={{ paddingTop: 4 }}>
                      <InsetGroup title={tr("工作树列表", "WORKTREES")} right={`${rows().length}`}>
                        <Each of={rows()} key={(w) => w.path}>
                          {(wt, idx) => (
                            <View
                              tooltip={wt().path}
                              style={{
                                ...row,
                                gap: 8,
                                paddingHorizontal: 11,
                                paddingVertical: 8,
                                alignItems: "center",
                                borderTopWidth: idx() > 0 ? 1 : 0,
                                borderColor: t().line,
                              }}
                            >
                              <View
                                style={{
                                  width: 6,
                                  height: 6,
                                  borderRadius: radii.round,
                                  backgroundColor: wt().current ? t().success : t().border,
                                  flexShrink: 0,
                                }}
                              />
                              <MetricPill icon="git_branch" label={wt().branch} tone={wt().current ? "primary" : "neutral"} mono />
                              <Text style={{ fontFamily: "Menlo", fontSize: 11, color: t().muted, flex: 1, numberOfLines: 1 }}>
                                {shortTreePath(wt().path)}
                              </Text>
                              <If when={wt().current}>
                                <Text style={text(10.5, 520, t().success)}>{tr("当前", "Active")}</Text>
                              </If>
                            </View>
                          )}
                        </Each>
                      </InsetGroup>
                    </View>
                  );
                }}
              </If>
            </If>
          </View>
        )}
      </If>
    </Scroll>
  );
}
