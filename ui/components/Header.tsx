import { Text, View } from "nsh";
import { Badge, Button } from "nsh-longbridge";
import { fontSize, fontWeight, palette, space } from "../design.ts";
import { locale, setLocale, t } from "../i18n/index.ts";
import {
  useConnection,
  useRightPane,
  useThreads,
  useWorkspace,
} from "../stores/index.tsx";
import { barHeight } from "../windowBar.ts";

export function Header() {
  const conn = useConnection();
  const ws = useWorkspace();
  const threads = useThreads();
  const rightPane = useRightPane();

  const title = () => {
    if (ws.page() === "approvals") return t("approvals.title");
    if (ws.page() === "rules") return t("rules.title");
    if (ws.page() === "settings") return t("settings.title");
    return threads.activeThread()?.title ?? t("app.name");
  };

  const statusLabel = () => {
    const s = conn.state();
    if (s === "connected") return t("header.daemonConnected");
    if (s === "connecting") return t("header.daemonConnecting");
    return t("header.daemonDisconnected");
  };

  return (
    <View
      style={{
        height: barHeight,
        paddingHorizontal: space.lg,
        borderBottomWidth: 1,
        borderColor: palette().border,
        backgroundColor: palette().background,
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
        gap: space.md,
      }}
    >
      <View style={{ flex: 1, flexDirection: "row", alignItems: "center", gap: space.sm }}>
        <Text
          style={{
            fontSize: fontSize.title,
            fontWeight: fontWeight.semibold,
            color: palette().foreground,
          }}
        >
          {title()}
        </Text>
        <If when={ws.mode() === "engineering" && Boolean(ws.activeWorkspace())}>
          <Badge variant="outline">
            <Text>{ws.activeWorkspace()?.name ?? ""}</Text>
          </Badge>
        </If>
      </View>

      <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
        <Badge variant={conn.state() === "connected" ? "secondary" : "destructive"}>
          <Text>{statusLabel()}</Text>
        </Badge>

        <Button
          size="xs"
          variant="ghost"
          onPress={() => setLocale(locale() === "zh-CN" ? "en-US" : "zh-CN")}
        >
          <Text>{locale() === "zh-CN" ? "EN" : "中文"}</Text>
        </Button>

        <If when={ws.page() === "threads" && ws.mode() === "engineering"}>
          <Button
            size="sm"
            variant={ws.terminalOpen() ? "secondary" : "ghost"}
            onPress={ws.toggleTerminal}
          >
            <Text>{t("terminal.toggle")}</Text>
          </Button>
        </If>

        <If when={ws.page() === "threads"}>
          <Button
            size="sm"
            variant={rightPane.open() ? "secondary" : "outline"}
            onPress={rightPane.toggle}
          >
            <Text>
              {rightPane.open() ? t("header.rightPaneClose") : t("header.rightPaneOpen")}
            </Text>
          </Button>
        </If>
      </View>
    </View>
  );
}
