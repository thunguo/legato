import { Scroll, signal, Text, View } from "nsh";
import { Badge, Button, Input, Spinner } from "nsh-longbridge";
import { fontSize, fontWeight, palette, radius, space } from "../design.ts";
import type { TerminalBlock } from "../generated/protocol.ts";
import { t } from "../i18n/index.ts";
import { useWorkspace } from "../stores/index.tsx";

/**
 * Bottom dockable OSC-133 Login Shell Terminal.
 * - Hidden by default in Calm Studio mode; toggled on demand in Engineering ADE.
 * - Every failed block exposes a 1-click "Troubleshoot with Agent" action that
 *   auto-redacts API keys/tokens before launching a troubleshooting Run.
 */
export function TerminalDock() {
  const ws = useWorkspace();
  const cmdDraft = signal("");

  async function submitCommand(): Promise<void> {
    const cmd = cmdDraft().trim();
    if (!cmd) return;
    cmdDraft.set("");
    await ws.runTerminalCommand(cmd);
  }

  return (
    <If when={ws.terminalOpen()}>
      <View
        style={{
          height: 240,
          borderTopWidth: 1,
          borderColor: palette().border,
          backgroundColor: palette().card,
          flexDirection: "column",
        }}
      >
        <View
          style={{
            paddingHorizontal: space.md,
            paddingVertical: space.xs,
            borderBottomWidth: 1,
            borderColor: palette().border,
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
          }}
        >
          <Text
            style={{
              fontSize: fontSize.sm,
              fontWeight: fontWeight.semibold,
              color: palette().foreground,
            }}
          >
            {t("terminal.title")}
          </Text>
          <Button size="xs" variant="ghost" onPress={ws.toggleTerminal}>
            <Text>×</Text>
          </Button>
        </View>

        <Scroll style={{ flex: 1, padding: space.sm }}>
          <If
            when={ws.terminalBlocks().length > 0}
            else={
              <Text
                style={{
                  fontSize: fontSize.xs,
                  color: palette()["muted-foreground"],
                }}
              >
                {t("terminal.empty")}
              </Text>
            }
          >
            <View style={{ gap: space.sm }}>
              <Each of={ws.terminalBlocks()} key={(b: TerminalBlock) => b.id}>
                {(block: TerminalBlock) => {
                  const body = () => ws.terminalBuffers()[block.id] ?? block.output;
                  const failed = () => !block.running && block.exit_code !== null && block.exit_code !== 0;
                  return (
                    <View
                      style={{
                        padding: space.sm,
                        borderRadius: radius.sm,
                        backgroundColor: palette().muted,
                        gap: space.xs,
                      }}
                    >
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: space.sm,
                        }}
                      >
                        <Text
                          style={{
                            flex: 1,
                            fontSize: fontSize.xs,
                            fontWeight: fontWeight.semibold,
                            color: palette().foreground,
                          }}
                        >
                          {`$ ${block.command}`}
                        </Text>

                        <View style={{ flexDirection: "row", alignItems: "center", gap: space.xs }}>
                          <If when={block.running}>
                            <Spinner size="sm" />
                          </If>
                          <If when={!block.running && block.exit_code !== null}>
                            <Badge variant={failed() ? "destructive" : "secondary"}>
                              <Text>{`exit ${block.exit_code}`}</Text>
                            </Badge>
                          </If>
                          <If when={failed()}>
                            <Button
                              size="xs"
                              variant="outline"
                              onPress={() => void ws.troubleshootTerminalBlock(block.id)}
                            >
                              <Text>{t("terminal.troubleshoot")}</Text>
                            </Button>
                          </If>
                        </View>
                      </View>

                      <If when={body().trim().length > 0}>
                        <Text
                          style={{
                            fontSize: fontSize.xs,
                            color: palette()["muted-foreground"],
                          }}
                        >
                          {body().trim()}
                        </Text>
                      </If>
                    </View>
                  );
                }}
              </Each>
            </View>
          </If>
        </Scroll>

        <View
          style={{
            padding: space.sm,
            borderTopWidth: 1,
            borderColor: palette().border,
            flexDirection: "row",
            gap: space.xs,
          }}
        >
          <View style={{ flex: 1 }}>
            <Input
              size="xs"
              value={cmdDraft()}
              onChange={({ value }) => cmdDraft.set(value)}
              placeholder={t("terminal.placeholder")}
              accessibilityLabel={t("terminal.title")}
            />
          </View>
          <Button
            size="xs"
            disabled={cmdDraft().trim() === ""}
            onPress={() => void submitCommand()}
          >
            <Text>{t("terminal.run")}</Text>
          </Button>
        </View>
      </View>
    </If>
  );
}
