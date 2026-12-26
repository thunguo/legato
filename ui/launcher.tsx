import { signal, computed, windowSize, setColorScheme } from "nsh";
import { Dialog, DialogContent } from "nsh-longbridge";
import { type Client, request, folderName, nameOf } from "./client";
import { dark } from "./common";
import { toggleLocale, tr } from "./i18n/index.ts";
import type { IconName } from "./icons";
import { settingsSections } from "./settings";
import { shortcutKbd } from "./shortcuts";
import { canZoomIn, canZoomOut, formatZoomPercent, isDefaultZoom, resetUiZoom, uiZoom, zoomIn, zoomOut } from "./zoom";
import {
  v2DiscussionsForThread,
  v2ProbeAgents,
  v2RunsForThread,
  v2ThreadUuidForSession,
} from "./v2Bridge";
import { SearchPanel, lookup, type SearchItem } from "./searchPanel";

type Hit = { turn: number | null; matches: number[]; session: number; title: string; text: string | null };

/**
 * Unified v2 Command Palette (`⌘K`), Full-Text Search (`⇧⌘F`), and Quick Open File (`⌘P`).
 * Zero dead v1 commands; surfaces live v2 sessions, four-shape artifacts, agents, settings, and files.
 */
export function Launcher(p: { c: Client }) {
  const { c } = p,
    query = signal("");
  const root = c.cwd(),
    space = c.desk().id,
    session = c.sid(),
    only = computed(() => c.launcher() === "files");
  const search = computed(() => c.launcher() === "search");
  const args = { root, cwd: root, _space: space, session };
  const close = () => c.launcher.set("");
  const nested = signal(false);

  const files = lookup<string>(
    () => (!search() && root ? root : ""),
    async () => {
      try {
        return await request<string[]>("git", { ...args, action: "files" });
      } catch {
        const list = await request<{ path: string; folder: boolean }[]>("files", { ...args, path: "." });
        return list.filter((f) => !f.folder).map((f) => f.path);
      }
    },
    0,
  );

  const messages = lookup<Hit>(
    () => (only() ? "" : query()),
    (q) => request<Hit[]>("desk", { action: "search", query: q, _space: space }),
  );
  const hits = messages.values;

  const items = computed(() => {
    const q = query().trim().toLowerCase(),
      list: SearchItem[] = [];
    const add = (
      title: string,
      kind: string,
      run: () => void,
      id = kind + ":" + title,
      keywords = "",
      detail?: string,
      icon?: IconName,
      extra?: { agentId?: string; shortcut?: string },
    ) => {
      if (q && !(title + " " + kind + " " + keywords + " " + (detail || "")).toLowerCase().includes(q)) return;
      if (kind === "file") list.push({ id, title: folderName(title), kind, path: title, detail: title, icon: "files", run });
      else list.push({ id, title, kind, detail, icon, agentId: extra?.agentId, shortcut: extra?.shortcut, run });
    };

    if (!only() && !search()) {
      // Core Navigation & Session Actions
      add(tr("新会话", "New Chat"), tr("命令", "Command"), () => c.switchTo(0, null), "cmd:new", "new chat session", undefined, "square_pen", { shortcut: shortcutKbd("new_chat") || undefined });
      if (root) {
        add(
          tr("在当前项目新建会话", "New Chat in Current Project"),
          tr("项目", "Project"),
          () => c.switchTo(0, root),
          "cmd:new-project",
          "new project chat",
          undefined,
          "folder",
        );
      }
      add(tr("收件箱", "Open Inbox"), tr("命令", "Command"), () => c.go("inbox"), "cmd:inbox", "inbox approvals notifications", undefined, "inbox", { shortcut: shortcutKbd("inbox") || undefined });
      add(tr("规则与记忆", "Rules & Memory"), tr("命令", "Command"), () => c.go("memory"), "cmd:memory", "rules memory agents.md", undefined, "book_open", { shortcut: shortcutKbd("memory") || undefined });
      if (session) {
        add(
          tr("会话脉络与产物索引", "Session Overview & Artifacts"),
          tr("命令", "Command"),
          () => {
            c.go("chat");
            c.openOverviewPanel();
          },
          "cmd:overview",
          "overview ledger artifacts decisions",
          undefined,
          "compass",
          { shortcut: shortcutKbd("overview") || undefined },
        );
      }

      // Live Four-Shape Artifacts in Current Thread
      const tid = session ? v2ThreadUuidForSession(session) : undefined;
      if (tid) {
        for (const rm of v2DiscussionsForThread(tid)) {
          add(
            rm.topic,
            "collab",
            () => {
              c.go("chat");
              c.openDiscussionRoom(rm.id);
            },
            "room:" + rm.id,
            "discuss room 讨论室",
            tr("多模型讨论室", "Discussion Room"),
            "corner_down_right",
          );
        }
        for (const run of v2RunsForThread(tid)) {
          if (run.shape === "compare") {
            add(
              run.prompt,
              "collab",
              () => {
                c.go("chat");
                c.openComparePanel(run.id);
              },
              "compare:" + run.id,
              "compare fusion 对比 融合",
              tr("并行方案对比", "Parallel Compare"),
              "file_diff",
            );
          } else if (run.shape === "dag") {
            add(
              run.prompt,
              "collab",
              () => {
                c.go("chat");
                c.openWorkflowRun(run.id);
              },
              "wf:" + run.id,
              "workflow dag 工作流",
              tr("多步工作流", "Workflow"),
              "workflow",
            );
          }
        }
      }

      // Workspace & Inspector Actions
      if (root) {
        add(tr("快速打开文件", "Quick Open File"), tr("命令", "Command"), () => c.launcher.set("files"), "cmd:files", "open file", undefined, "files", { shortcut: shortcutKbd("quick_file") || undefined });
        add(
          tr("查看代码变更", "Inspect Session Diffs"),
          tr("检查器", "Inspector"),
          () => {
            c.go("chat");
            c.show("diff");
          },
          "cmd:diff",
          "diff patch changes",
          undefined,
          "file_diff",
        );
        add(
          tr("Git 工作树", "Git Worktree"),
          tr("命令", "Command"),
          () => {
            c.go("chat");
            c.show("git");
          },
          "cmd:git",
          "git status stage commit push",
          undefined,
          "git_branch",
          { shortcut: shortcutKbd("git") || undefined },
        );
        add(
          c.consoleOpen() ? tr("收起交互式终端", "Hide Terminal") : tr("打开交互式终端", "Open Terminal"),
          tr("命令", "Command"),
          () => {
            c.go("chat");
            c.consoleOpen.update((v) => !v);
          },
          "cmd:terminal",
          "terminal shell pty",
          undefined,
          "terminal",
          { shortcut: shortcutKbd("terminal") || undefined },
        );
        add(
          c.dockLeft() ? tr("检查器停靠到右侧", "Dock Inspector Right") : tr("检查器停靠到左侧", "Dock Inspector Left"),
          tr("布局", "Layout"),
          () => {
            c.go("chat");
            c.show(c.tab());
            c.dockLeft.update((v) => !v);
          },
          "cmd:dock-side",
          "dock layout panel",
          undefined,
          "panel_left",
        );
      }

      // View & Appearance Preferences
      add(
        tr(`放大界面 (当前 ${formatZoomPercent(uiZoom())})`, `Zoom In (${formatZoomPercent(uiZoom())})`),
        tr("视图", "View"),
        () => {
          if (canZoomIn(uiZoom())) zoomIn();
        },
        "cmd:zoom-in",
        "zoom in larger scale font size 放大 缩放",
        undefined,
        "plus",
        { shortcut: shortcutKbd("zoom_in") || undefined },
      );
      add(
        tr(`缩小界面 (当前 ${formatZoomPercent(uiZoom())})`, `Zoom Out (${formatZoomPercent(uiZoom())})`),
        tr("视图", "View"),
        () => {
          if (canZoomOut(uiZoom())) zoomOut();
        },
        "cmd:zoom-out",
        "zoom out smaller scale font size 缩小 缩放",
        undefined,
        "sliders_horizontal",
        { shortcut: shortcutKbd("zoom_out") || undefined },
      );
      if (!isDefaultZoom(uiZoom())) {
        add(
          tr("重置界面缩放 (100%)", "Reset Interface Zoom (100%)"),
          tr("视图", "View"),
          () => {
            resetUiZoom();
          },
          "cmd:zoom-reset",
          "zoom reset actual size 100% 重置 缩放",
          undefined,
          "rotate_ccw",
          { shortcut: shortcutKbd("zoom_reset") || undefined },
        );
      }
      add(
        c.focusMode() ? tr("切换到工程模式", "Switch to Engineering Mode") : tr("切换到专注模式", "Switch to Focus Mode"),
        tr("视图", "View"),
        () => c.setFocusMode(!c.focusMode()),
        "cmd:focus-mode",
        "focus engineering mode",
        undefined,
        "sliders_horizontal",
      );
      add(
        dark() ? tr("切换到浅色外观", "Switch to Light Theme") : tr("切换到深色外观", "Switch to Dark Theme"),
        tr("外观", "Theme"),
        () => setColorScheme(dark() ? "light" : "dark"),
        "cmd:theme",
        "theme dark light appearance",
        undefined,
        dark() ? "sun" : "moon",
      );
      add(
        tr("切换语言 (English / 简体中文)", "Switch Language (中文 / English)"),
        tr("偏好", "Locale"),
        toggleLocale,
        "cmd:locale",
        "language locale english chinese",
        undefined,
        "globe",
      );

      // Quick Switch Ready Agents (with real brand AgentMark!)
      for (const aid of c.agents()) {
        if (c.unavailable(aid)) continue;
        add(
          tr(`切换到 ${nameOf(aid)}`, `Switch to ${nameOf(aid)}`),
          tr("执行者", "Agent"),
          () => {
            c.go("chat");
            c.select(aid);
          },
          "agent:" + aid,
          `${aid} ${nameOf(aid)} agent switch`,
          undefined,
          undefined,
          { agentId: aid },
        );
      }
      add(
        tr("重新检测执行者", "Re-probe Agents"),
        tr("执行者", "Agents"),
        () => void v2ProbeAgents().then(() => c.refresh(true)),
        "cmd:probe",
        "probe detect agents cli",
        undefined,
        "rotate_ccw",
      );

      // Direct Settings Sections
      for (const sec of settingsSections) {
        add(
          tr(`设置 · ${sec.name}`, `Settings · ${sec.en}`),
          tr("设置", "Settings"),
          () => c.openSettings(sec.name),
          "settings:" + sec.id,
          `${sec.name} ${sec.en} ${sec.keywords}`,
          undefined,
          sec.icon,
        );
      }
    }

    if (!only()) {
      const sessions = search() ? c.sessions() : c.data().sessions.filter((s) => !s.hidden && !s.archived);
      for (const path of c.projects()) {
        if (q && !path.toLowerCase().includes(q)) continue;
        if (q || search()) {
          list.push({
            id: "project:" + path,
            title: folderName(path),
            kind: "project",
            path,
            detail: path,
            run: () => c.switchTo(0, path),
          });
        }
      }
      for (const s of sessions) {
        if (q && !(s.title + " " + (s.cwd || "")).toLowerCase().includes(q)) continue;
        list.push({
          id: "session:" + s.session,
          title: s.title,
          kind: "session",
          path: s.cwd || undefined,
          run: () => c.switchTo(s.session),
        });
      }
      for (const h of hits()) {
        list.push({
          id: `message:${h.session}:${h.turn ?? 0}:${h.text?.slice(0, 24) ?? ""}`,
          title: h.title,
          detail: h.text?.slice(0, 120) || undefined,
          kind: "message",
          run: () => {
            if (h.turn && h.turn > 0) c.jumpTurn(h.session, h.turn, h.matches.length ? h.matches : [h.turn], query());
            else c.switchTo(h.session);
          },
        });
      }
    }

    if (root && !search()) {
      for (const path of files.values()) {
        add(path, "file", () => {
          c.go("chat");
          c.locate(root, path);
        });
        if (list.length > 160) break;
      }
    }
    return list;
  });

  const error = () =>
    messages.failed()
      ? tr("消息搜索失败", "Message search failed")
      : files.failed()
        ? tr("无法读取项目文件", "Could not list project files")
        : "";

  function retry() {
    for (const source of [messages, files]) if (source.failed()) source.retry();
  }

  return (
    <Dialog
      accessibilityLabel={search() ? tr("搜索", "Search") : tr("命令面板", "Command Palette")}
      closeOnEscape={!nested()}
      open
      onOpenChange={(e) => {
        if (!e.open) close();
      }}
    >
      <DialogContent placement="top" showCloseButton={false} style={{ width: Math.min(568, windowSize().width - 24), padding: 0 }}>
        <SearchPanel
          id={search() ? "query" : "palette-query"}
          query={query}
          items={items()}
          close={close}
          nested={nested.set}
          placeholder={
            only()
              ? tr("搜索项目文件…", "Search project files…")
              : search()
                ? tr("搜索会话、项目或消息内容…", "Search chats, projects, or messages…")
                : tr("搜索命令、会话、协同产物、设置或文件…", "Search commands, chats, artifacts, settings, or files…")
          }
          scopes={
            only()
              ? []
              : search()
                ? ["session", "project", "message"]
                : ["command", "session", "collab", "project", "message", ...(root ? ["file"] : [])]
          }
          empty={
            only()
              ? root
                ? tr("暂无可打开的文件", "No files found")
                : tr("请先选择项目目录", "Select a project folder first")
              : undefined
          }
          busy={messages.busy() || files.busy()}
          error={error()}
          retry={retry}
        />
      </DialogContent>
    </Dialog>
  );
}
