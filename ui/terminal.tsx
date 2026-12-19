import { radii, design } from "./design";
import { Badge, Input } from "nsh-longbridge";
import { View, Text, Scroll, signal, cleanup, PanResponder, windowSize } from "nsh";
import { Window } from "nsh/desktop";
import { Icon, IconButton, Button, text, muted, row, theme as t } from "./common";
import { type Client, folderName, nameOf } from "./client";
import { tr } from "./i18n/index.ts";
import { field } from "./deliveryControls";
import { onV2Push, v2RunTerminal, v2TerminalBlocks, v2TroubleshootBlock } from "./v2Bridge";

export function Dock(p: { c: Client }) {
  const { c } = p;
  return (
    <If when={c.page() === "chat" && c.cwd() && c.consoleOpen()}>
      <Each of={[c.cwd()!]} key={(r) => JSON.stringify([c.desk().id, r])}>
        {(r) => (
          <If when={c.terminalWindow()} else={<ProjectConsole root={r()} c={c} />}>
            <Window
              id="terminal"
              title={"Legato · 终端 · " + folderName(r())}
              defaultSize={{ width: 810, height: 440 }}
              minSize={{ width: 520, height: 268 }}
              onClosePress={() => c.terminalWindow.set(false)}
            >
              {() => <ProjectConsole root={r()} c={c} />}
            </Window>
          </If>
        )}
      </Each>
    </If>
  );
}

function ProjectConsole(p: { c: Client; root: string }) {
  const { c, root } = p;
  const height = c.dockHeight;
  let start = 0;
  const pan = PanResponder.create({
    onStartShouldSetPanResponder: () => true,
    onPanResponderGrant: () => {
      start = height();
    },
    onPanResponderMove: (_, e) =>
      height.set(Math.max(172, Math.min(start - e.dy, windowSize().height - 285))),
  });

  return (
    <View
      style={{
        height: c.terminalWindow() ? "100%" : Math.min(height(), windowSize().height - 280),
        backgroundColor: t().paper,
      }}
    >
      <View
        {...pan.panHandlers}
        style={{ height: 6, cursor: "row-resize", borderTopWidth: 1, borderColor: t().line }}
        hoverStyle={{ backgroundColor: t().faint }}
      />
      <View style={{ ...row, gap: 8, paddingHorizontal: 12, height: 36 }}>
        <Icon name="terminal" size={14} color={t().primary} />
        <Text style={{ ...text(12, 560), maxWidth: 180, numberOfLines: 1 }} tooltip={root}>
          {folderName(root)} · {tr("命令块终端", "Command-Block Terminal")}
        </Text>
        <Text style={{ ...muted(11), flex: 1, numberOfLines: 1 }}>
          {tr("OSC-133 实时回流 · AI 排查自动脱敏", "OSC-133 live blocks · Redacted AI troubleshooting")}
        </Text>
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
      <Console c={c} root={root} />
    </View>
  );
}

function Console(p: { c: Client; root: string }) {
  const { c, root } = p;
  const command = signal("");
  const running = signal(false);
  const troubleshooting = signal<string | null>(null);
  const problem = signal("");
  const blocks = signal(v2TerminalBlocks());

  cleanup(
    onV2Push(() => {
      blocks.set(v2TerminalBlocks());
    }),
  );

  async function run() {
    const cmd = command().trim();
    if (!cmd || running()) return;
    running.set(true);
    problem.set("");
    command.set("");
    try {
      await v2RunTerminal(cmd, root);
      blocks.set(v2TerminalBlocks());
    } catch (e) {
      problem.set((e as Error).message);
      command.set(cmd);
    } finally {
      running.set(false);
    }
  }

  async function troubleshoot(blockId: string) {
    if (troubleshooting()) return;
    troubleshooting.set(blockId);
    problem.set("");
    try {
      const target = c.target() === "auto" ? "claude" : c.target();
      const res = await v2TroubleshootBlock(blockId, c.sid(), target, root);
      if (res.session && res.session !== c.sid()) {
        c.switchTo(res.session);
      }
      await c.refresh(true);
    } catch (e) {
      problem.set((e as Error).message);
    } finally {
      troubleshooting.set(null);
    }
  }

  return (
    <View style={{ flex: 1, minHeight: 0, paddingHorizontal: 12, paddingBottom: 8, gap: 8 }}>
      <View style={{ ...row, gap: 8 }}>
        <View style={{ flex: 1 }}>
          <Input
            testID="terminal-command-input"
            accessibilityLabel="运行项目命令"
            cleanable={false}
            placeholder={tr("输入命令并回车（例如 cargo test、git status、npm test）…", "Run a command (e.g. cargo test, git status, npm test)…")}
            value={command()}
            onChange={(e) => command.set(e.value)}
            onSubmit={() => void run()}
            style={field()}
          />
        </View>
        <Button
          id="terminal-run"
          label={running() ? tr("执行中…", "Running…") : tr("运行", "Run")}
          primary
          disabled={!command().trim() || running()}
          action={() => void run()}
        />
      </View>
      <If when={problem()}>
        <Text style={text(12, 500, t().warning)}>{problem()}</Text>
      </If>
      <Scroll style={{ flex: 1, minHeight: 0 }} contentStyle={{ gap: 8, paddingBottom: 6 }}>
        <If when={!blocks().length}>
          <View style={{ paddingVertical: 18, alignItems: "center", gap: 4 }}>
            <Text style={muted(13)}>{tr("在当前项目目录中执行命令，结果按块记录并支持一键脱敏交给 AI 排查。", "Run commands in this workspace. Output is captured per block for 1-click redacted AI troubleshooting.")}</Text>
          </View>
        </If>
        <Each of={[...blocks()].reverse()} key={(item) => item.block.id}>
          {(item) => {
            const failed = () => !item().block.running && item().block.exit_code !== null && item().block.exit_code !== 0;
            const ok = () => !item().block.running && item().block.exit_code === 0;
            return (
              <View
                testID={"terminal-block-" + item().block.id}
                style={{
                  borderRadius: radii.field,
                  borderWidth: 1,
                  borderColor: failed() ? t().warning : t().line,
                  backgroundColor: t().fill,
                  padding: 10,
                  gap: 6,
                }}
              >
                <View style={{ ...row, gap: 8 }}>
                  <Text
                    style={{
                      ...text(12, 560, t().ink),
                      fontFamily: "Menlo",
                      flex: 1,
                      numberOfLines: 1,
                    }}
                  >
                    $ {item().block.command}
                  </Text>
                  <Badge variant={failed() ? "destructive" : ok() ? "secondary" : "default"}>
                    {item().block.running
                      ? tr("运行中", "Running")
                      : item().block.exit_code === 0
                        ? tr("退出 0", "Exit 0")
                        : tr("退出 ", "Exit ") + String(item().block.exit_code)}
                  </Badge>
                  <If when={!item().block.running}>
                    <Button
                      id={"troubleshoot-" + item().block.id}
                      label={
                        troubleshooting() === item().block.id
                          ? tr("已发送…", "Sent…")
                          : tr(
                              "让 " + nameOf(c.target() === "auto" ? "claude" : c.target()) + " 排查",
                              "Ask " + nameOf(c.target() === "auto" ? "claude" : c.target()) + " to fix",
                            )
                      }
                      primary={failed()}
                      disabled={!!troubleshooting()}
                      action={() => void troubleshoot(item().block.id)}
                    />
                  </If>
                </View>
                <If when={item().output.trim()}>
                  <View selectable style={{ borderRadius: design.radius.tag, paddingTop: 2 }}>
                    <Text
                      style={{
                        ...text(12, 400, t().copy),
                        fontFamily: "Menlo",
                        lineHeight: 17,
                      }}
                    >
                      {item().output.slice(-2400)}
                    </Text>
                  </View>
                </If>
              </View>
            );
          }}
        </Each>
      </Scroll>
    </View>
  );
}
