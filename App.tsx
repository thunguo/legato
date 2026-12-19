import { mount, View } from "nsh";
import { Window } from "nsh/desktop";
import { Toaster } from "nsh-longbridge";
import { ApprovalInbox } from "./ui/components/ApprovalInbox.tsx";
import { Composer } from "./ui/components/Composer.tsx";
import { Header } from "./ui/components/Header.tsx";
import { RightWorkspace } from "./ui/components/RightWorkspace.tsx";
import { RulesView } from "./ui/components/RulesView.tsx";
import { SettingsView } from "./ui/components/SettingsView.tsx";
import { Sidebar } from "./ui/components/Sidebar.tsx";
import { TerminalDock } from "./ui/components/TerminalDock.tsx";
import { Timeline } from "./ui/components/Timeline.tsx";
import { palette } from "./ui/design.ts";
import { AppProviders, useWorkspace } from "./ui/stores/index.tsx";
import { mainTitleBar } from "./ui/windowBar.ts";

function AppShell() {
  const ws = useWorkspace();

  return (
    <View
      style={{
        flex: 1,
        flexDirection: "row",
        backgroundColor: palette().background,
      }}
    >
      <Sidebar />

      <View style={{ flex: 1, minWidth: 0, flexDirection: "column" }}>
        <Header />

        <If when={ws.page() === "threads"}>
          <View style={{ flex: 1, minHeight: 0, flexDirection: "row" }}>
            <View style={{ flex: 1, minWidth: 0, flexDirection: "column" }}>
              <Timeline />
              <Composer />
              <TerminalDock />
            </View>
            <RightWorkspace />
          </View>
        </If>

        <If when={ws.page() === "approvals"}>
          <ApprovalInbox />
        </If>

        <If when={ws.page() === "rules"}>
          <RulesView />
        </If>

        <If when={ws.page() === "settings"}>
          <SettingsView />
        </If>
      </View>

      <Toaster />
    </View>
  );
}

mount(() => (
  <Window
    id="main"
    title="Legato"
    titleBar={mainTitleBar}
    defaultSize={{ width: 1240, height: 800 }}
    minSize={{ width: 840, height: 560 }}
    restoreBounds
    defaultPosition="center"
  >
    <AppProviders>
      <AppShell />
    </AppProviders>
  </Window>
));
