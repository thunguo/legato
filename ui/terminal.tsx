import { radii, actionLayout, terminalPalette } from "./design";
import { Badge, Button as ActionButton } from "nsh-longbridge";
import { View, Text, signal, effect, cleanup, PanResponder, windowSize } from "nsh";
import { Terminal, type TerminalRef } from "nsh/base";
import { Window } from "nsh/desktop";
import { Icon, IconButton, Button, text, muted, row, theme as t } from "./common";
import { MetricPill } from "./surfaces";
import { type Client, folderName, nameOf } from "./client";
import { tr } from "./i18n/index.ts";
import { setCodeSurfaceFocused } from "./shortcuts";
import {
  onSetupPtyOutput,
  v2SetupPtyClose,
  v2SetupPtyResize,
  v2SetupPtyStart,
  v2SetupPtyWrite,
} from "./v2Bridge";

interface ShellTab {
  id: string;
  title: string;
}

const MAX_BUFFER_CHARS = 4800;

function stripAnsi(input: string): string {
  return input
    .replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, "")
    .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, "")
    .replace(/\x1b[@-Z\\-_]/g, "")
    .replace(/\r/g, "");
}

function redactSecrets(input: string): string {
  return input
    .replace(/\b(sk-[A-Za-z0-9_-]{12,}|ghp_[A-Za-z0-9]{16,}|AIza[A-Za-z0-9_-]{20,})\b/g, "[REDACTED]")
    .replace(/(Bearer\s+)[A-Za-z0-9._-]{16,}/gi, "$1[REDACTED]")
    .replace(/((?:API_KEY|SECRET|TOKEN|PASSWORD)\s*=\s*)[^\s'"]+/gi, "$1[REDACTED]");
}

export function Dock(p: { c: Client }) {
  const { c } = p;
  const everOpened = signal(false);
  // Mount the PTY host lazily on the first open, then keep it mounted (hidden via `display: "none"`)
  // when toggled closed so running shells, dev servers, and scrollback are NEVER destroyed!
  effect(() => {
    if (c.consoleOpen() && c.cwd() && !everOpened()) {
      queueMicrotask(() => {
        if (c.consoleOpen() && c.cwd()) everOpened.set(true);
      });
    }
  });
  const dockVisible = () => c.page() === "chat" && !!c.cwd() && c.consoleOpen();
  return (
    <If when={c.cwd() && (everOpened() || c.consoleOpen())}>
      <Each of={[c.cwd()!]} key={(r) => JSON.stringify([c.desk().id, r])}>
        {(r) => (
          <If
            when={c.terminalWindow() && dockVisible()}
            else={<ProjectConsole root={r()} c={c} visible={dockVisible()} />}
          >
            <Window
              id="terminal"
              title={`Legato · ${tr("终端", "Terminal")} · ${folderName(r())}`}
              defaultSize={{ width: 820, height: 460 }}
              minSize={{ width: 520, height: 268 }}
              onClosePress={() => c.terminalWindow.set(false)}
            >
              {() => <ProjectConsole root={r()} c={c} visible={true} />}
            </Window>
          </If>
        )}
      </Each>
    </If>
  );
}

function ProjectConsole(p: { c: Client; root: string; visible: boolean }) {
  const { c, root } = p;
  const height = c.dockHeight;
  let seq = 1;
  const tabs = signal<ShellTab[]>([{ id: "shell-1", title: "zsh 1" }]);
  const activeId = signal("shell-1");
  const buffers = new Map<string, string>();
  const restartTick = signal<Record<string, number>>({});
  const exitedCodes = signal<Record<string, number | null>>({});
  const troubleNotice = signal("");
  let start = 0;

  const pan = PanResponder.create({
    onStartShouldSetPanResponder: () => true,
    onPanResponderGrant: () => {
      start = height();
    },
    onPanResponderMove: (_, e) =>
      height.set(Math.max(180, Math.min(start - e.dy, windowSize().height - 260))),
  });

  function addTab() {
    seq += 1;
    const id = `shell-${seq}`;
    tabs.update((list) => [...list, { id, title: `zsh ${seq}` }]);
    activeId.set(id);
  }

  function closeTab(id: string) {
    buffers.delete(id);
    const list = tabs();
    if (list.length <= 1) {
      c.terminalWindow.set(false);
      c.consoleOpen.set(false);
      return;
    }
    const next = list.filter((x) => x.id !== id);
    tabs.set(next);
    if (activeId() === id) {
      activeId.set(next[next.length - 1]!.id);
    }
  }

  function restartActive() {
    const id = activeId();
    buffers.set(id, "");
    restartTick.update((m) => ({ ...m, [id]: (m[id] ?? 0) + 1 }));
  }

  function sendToTroubleshoot() {
    const raw = (buffers.get(activeId()) ?? "").trim();
    const cleaned = redactSecrets(stripAnsi(raw)).trim();
    const tail = cleaned.slice(-3000);
    const target = c.target() === "auto" ? "claude" : c.target();
    if (!tail) {
      troubleNotice.set(
        tr("当前终端暂无输出，运行命令后再点排查。", "No terminal output yet — run a command first."),
      );
      setTimeout(() => troubleNotice.set(""), 2600);
      return;
    }
    const prompt = tr(
      `请排查下面在 ${folderName(root)} 终端中的最近输出，定位根因并给出修复建议：\n\n\`\`\`text\n${tail}\n\`\`\``,
      `Troubleshoot the recent terminal output from ${folderName(root)}, explain the root cause, and suggest a fix:\n\n\`\`\`text\n${tail}\n\`\`\``,
    );
    c.compose(prompt, target);
    c.terminalWindow.set(false);
    troubleNotice.set(
      tr("已将脱敏后的终端输出填入输入框", "Redacted terminal output added to composer"),
    );
    setTimeout(() => troubleNotice.set(""), 2400);
  }

  const targetAgent = () => (c.target() === "auto" ? "claude" : c.target());
  const activeExitFailed = () => {
    const code = exitedCodes()[activeId()];
    return code != null && code !== 0;
  };
  const liveBranch = () => {
    const brief = c.repoBrief();
    return brief?.isRepo && brief.branch ? brief.branch : "";
  };

  return (
    <View
      testID="terminal-dock"
      style={{
        display: p.visible ? "flex" : "none",
        flexDirection: "column",
        width: "100%",
        height: c.terminalWindow() ? "100%" : Math.min(height(), windowSize().height - 260),
        backgroundColor: t().paper,
      }}
    >
      <View
        {...pan.panHandlers}
        style={{ height: 6, cursor: "row-resize", borderTopWidth: 1, borderColor: t().line }}
        hoverStyle={{ backgroundColor: t().faint }}
      />
      {/* Unified Single-Row PTY Chrome */}
      <View
        style={{
          ...row,
          gap: 6,
          paddingHorizontal: 12,
          height: 36,
          borderBottomWidth: 1,
          borderColor: t().line,
        }}
      >
        <Icon name="terminal" size={14} color={t().primary} />
        <Text style={{ ...text(12.5, 580), maxWidth: 140, numberOfLines: 1 }} tooltip={root}>
          {folderName(root)}
        </Text>
        <If when={liveBranch()}>
          <MetricPill icon="git_branch" label={liveBranch()} mono />
        </If>
        <View style={{ width: 1, height: 14, backgroundColor: t().line, marginHorizontal: 2 }} />
        <View style={{ ...row, gap: 3, flexShrink: 1 }}>
          <Each of={tabs()} key={(tb) => tb.id}>
            {(tb) => {
              const active = () => activeId() === tb().id;
              return (
                <View
                  style={{
                    ...row,
                    height: 24,
                    borderRadius: radii.inner,
                    paddingLeft: 8,
                    paddingRight: tabs().length > 1 ? 3 : 8,
                    gap: 3,
                    backgroundColor: active() ? t().faint : "transparent",
                  }}
                >
                  <ActionButton
                    variant="ghost"
                    size="xs"
                    testID={"terminal-tab-" + tb().id}
                    onPress={() => activeId.set(tb().id)}
                    style={[actionLayout.row, { height: 22, paddingHorizontal: 2 }]}
                  >
                    <Text style={active() ? text(11.5, 600, t().primary) : muted(11.5, 500)}>
                      {tb().title}
                    </Text>
                  </ActionButton>
                  <If when={tabs().length > 1}>
                    <ActionButton
                      variant="ghost"
                      size="xs"
                      iconOnly
                      accessibilityLabel={tr("关闭标签页", "Close tab")}
                      onPress={() => closeTab(tb().id)}
                      style={[actionLayout.square, { width: 18, height: 18, minHeight: 0 }]}
                    >
                      <Icon name="x" size={10} color={t().muted} />
                    </ActionButton>
                  </If>
                </View>
              );
            }}
          </Each>
          <IconButton
            id="terminal-new-tab"
            icon="plus"
            size={12}
            label={tr("新建终端标签", "New Terminal Tab")}
            action={addTab}
          />
        </View>
        <View style={{ flex: 1 }} />
        <If when={troubleNotice()}>
          <Text style={{ ...muted(11.5), numberOfLines: 1 }}>{troubleNotice()}</Text>
        </If>
        <ActionButton
          variant={activeExitFailed() ? "default" : "outline"}
          size="xs"
          testID="terminal-troubleshoot"
          onPress={sendToTroubleshoot}
          style={[actionLayout.row, { ...row, gap: 5, height: 26, paddingHorizontal: 9 }]}
        >
          <Icon name="sparkles" size={12} color={activeExitFailed() ? t().contrast : t().primary} />
          <Text style={text(11.5, 540, activeExitFailed() ? t().contrast : t().ink)}>
            {tr(`让 ${nameOf(targetAgent())} 排查`, `Ask ${nameOf(targetAgent())}`)}
          </Text>
        </ActionButton>
        <IconButton
          id="terminal-restart"
          icon="rotate_ccw"
          size={13}
          label={tr("重启当前终端", "Restart Shell")}
          action={restartActive}
        />
        <IconButton
          id="detach-terminal"
          label={c.terminalWindow() ? tr("重新停靠", "Dock Terminal") : tr("移至独立窗口", "Pop Out Window")}
          icon={c.terminalWindow() ? "panel_right" : "external_link"}
          action={() => c.terminalWindow.update((v) => !v)}
        />
        <Button
          label={tr("收起", "Hide")}
          action={() => {
            c.terminalWindow.set(false);
            c.consoleOpen.set(false);
          }}
        />
      </View>

      {/* Live Interactive GPU PTY Surface per Tab */}
      <View style={{ flex: 1, minHeight: 0, position: "relative" }}>
        <Each of={tabs()} key={(tb) => `${tb.id}:${restartTick()[tb.id] ?? 0}`}>
          {(tb) => (
            <ShellPtyPane
              tabId={tb().id}
              root={root}
              visible={p.visible && activeId() === tb().id}
              onOutput={(chunk) => {
                const prev = buffers.get(tb().id) ?? "";
                const combined = prev + chunk;
                buffers.set(
                  tb().id,
                  combined.length > MAX_BUFFER_CHARS
                    ? combined.slice(-MAX_BUFFER_CHARS)
                    : combined,
                );
              }}
              onExit={(code) => exitedCodes.update((m) => ({ ...m, [tb().id]: code }))}
              onRestart={restartActive}
            />
          )}
        </Each>
      </View>
    </View>
  );
}

function ShellPtyPane(p: {
  tabId: string;
  root: string;
  visible: boolean;
  onOutput: (chunk: string) => void;
  onExit: (code: number | null) => void;
  onRestart: () => void;
}) {
  const sessionId = signal<string | null>(null);
  const exited = signal<number | null>(null);
  const err = signal("");
  let termRef: TerminalRef | undefined;
  let termFocused = false;
  const setTermFocused = (on: boolean) => {
    if (termFocused === on) return;
    termFocused = on;
    setCodeSurfaceFocused(on);
  };
  cleanup(() => setTermFocused(false));
  let unsub: (() => void) | undefined;
  let alive = true;

  async function boot() {
    if (sessionId()) {
      void v2SetupPtyClose(sessionId()!);
      sessionId.set(null);
    }
    unsub?.();
    unsub = undefined;
    exited.set(null);
    p.onExit(null);
    err.set("");
    termRef?.reset();
    try {
      const started = await v2SetupPtyStart("shell", "", 104, 22, p.root);
      if (!alive) {
        void v2SetupPtyClose(started.session_id);
        return;
      }
      sessionId.set(started.session_id);
      unsub = onSetupPtyOutput(started.session_id, (ev) => {
        if (ev.chunk) {
          termRef?.write(ev.chunk);
          p.onOutput(ev.chunk);
        }
        if (ev.exited) {
          const code = ev.exit_code ?? 0;
          exited.set(code);
          p.onExit(code);
        }
      });
      setTimeout(() => {
        if (alive && p.visible) termRef?.focus();
      }, 45);
    } catch (e) {
      err.set((e as Error).message);
    }
  }

  void boot();
  effect(() => {
    if (p.visible && alive && termRef) {
      const ref = termRef;
      setTimeout(() => {
        if (alive && p.visible) ref.focus();
      }, 30);
    }
  });
  cleanup(() => {
    alive = false;
    unsub?.();
    if (sessionId()) void v2SetupPtyClose(sessionId()!);
  });

  return (
    <View
      testID={"terminal-pty-" + p.tabId}
      style={{
        display: p.visible ? "flex" : "none",
        flexDirection: "column",
        flex: 1,
        minHeight: 0,
        backgroundColor: t().paper,
      }}
    >
      <If when={err()}>
        <View style={{ ...row, gap: 8, paddingHorizontal: 14, paddingVertical: 8, backgroundColor: t().fill }}>
          <Icon name="circle_alert" size={14} color={t().warning} />
          <Text style={{ ...text(12, 500, t().warning), flex: 1 }}>{err()}</Text>
          <Button label={tr("重试", "Retry")} action={() => void boot()} />
        </View>
      </If>
      <If when={exited() !== null}>
        <View
          style={{
            ...row,
            gap: 8,
            paddingHorizontal: 14,
            paddingVertical: 6,
            borderBottomWidth: 1,
            borderColor: t().line,
            backgroundColor: t().fill,
          }}
        >
          <Badge variant={exited() === 0 ? "secondary" : "destructive"}>
            {exited() === 0 ? tr("会话已结束 (0)", "Exited 0") : tr(`已退出 (${exited()})`, `Exited (${exited()})`)}
          </Badge>
          <View style={{ flex: 1 }} />
          <Button label={tr("重新启动终端", "Restart Shell")} action={p.onRestart} />
        </View>
      </If>
      <Terminal
        ref={(r) => {
          termRef = r;
        }}
        palette={terminalPalette()}
        style={{ flex: 1, minHeight: 0, paddingHorizontal: 10, paddingVertical: 6, backgroundColor: t().paper }}
        fontSize={12.5}
        lineHeight={18}
        cursorBlink
        accessibilityLabel={tr("交互式工作区终端", "Interactive Workspace Terminal")}
        onFocusIn={() => setTermFocused(true)}
        onFocusOut={() => setTermFocused(false)}
        onData={({ data }) => {
          const sid = sessionId();
          if (sid) void v2SetupPtyWrite(sid, data);
        }}
        onResize={({ cols, rows }) => {
          const sid = sessionId();
          if (sid) void v2SetupPtyResize(sid, cols, rows);
        }}
      />
    </View>
  );
}
