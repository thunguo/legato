import { Scroll, Text, View } from "nsh";
import {
  Badge,
  Button,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyTitle,
  Input,
  Select,
  type SelectItem,
  Separator,
  ToggleGroup,
  ToggleGroupItem,
} from "nsh-longbridge";
import { fontSize, fontWeight, palette, radius, space } from "../design.ts";
import { t } from "../i18n/index.ts";
import { useApprovals, useThreads, useWorkspace } from "../stores/index.tsx";
import { barHeight, controlsInset } from "../windowBar.ts";

export function Sidebar() {
  const ws = useWorkspace();
  const threads = useThreads();
  const approvals = useApprovals();

  const workspaceItems = (): SelectItem[] =>
    ws.workspaces().map((item) => ({
      value: item.id,
      title: item.name,
    }));

  return (
    <View
      style={{
        width: 264,
        backgroundColor: palette().sidebar,
        borderRightWidth: 1,
        borderColor: palette()["sidebar-border"],
        flexDirection: "column",
      }}
    >
      {/* Integrated macOS titlebar inset + brand mark */}
      <View
        style={{
          height: barHeight,
          paddingLeft: controlsInset(space.lg),
          paddingRight: space.md,
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
        }}
      >
        <Text
          style={{
            fontSize: fontSize.title,
            fontWeight: fontWeight.semibold,
            color: palette()["sidebar-foreground"],
          }}
        >
          {t("app.name")}
        </Text>
        <Button
          size="xs"
          variant="secondary"
          onPress={() => void threads.createThread()}
        >
          <Text>{t("nav.newThread")}</Text>
        </Button>
      </View>

      {/* Workspace selector & Progressive Calm <-> Engineering Mode */}
      <View style={{ paddingHorizontal: space.md, gap: space.sm }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: space.xs }}>
          <View style={{ flex: 1 }}>
            <Select
              size="sm"
              items={workspaceItems()}
              value={ws.activeWorkspaceId() ?? ""}
              onChange={({ value }) => {
                if (value) void ws.selectWorkspace(value);
              }}
              placeholder={t("nav.workspace")}
              accessibilityLabel={t("nav.workspace")}
            />
          </View>
          <Button
            size="sm"
            variant="ghost"
            onPress={() => void ws.createWorkspaceFromPicker()}
            accessibilityLabel={t("nav.addWorkspace")}
          >
            <Text>+</Text>
          </Button>
        </View>

        <ToggleGroup
          size="xs"
          variant="outline"
          value={[ws.mode()]}
          onChange={({ value }) => {
            const picked = value[0];
            if (picked === "calm" || picked === "engineering") {
              ws.setMode(picked);
            }
          }}
          accessibilityLabel={t("mode.switchHint")}
        >
          <ToggleGroupItem value="calm" accessibilityLabel={t("mode.calm")}>
            <Text>{t("mode.calm")}</Text>
          </ToggleGroupItem>
          <ToggleGroupItem value="engineering" accessibilityLabel={t("mode.engineering")}>
            <Text>{t("mode.engineering")}</Text>
          </ToggleGroupItem>
        </ToggleGroup>

        <Input
          size="sm"
          value={threads.searchQuery()}
          onChange={({ value }) => void threads.setSearchQuery(value)}
          placeholder={t("nav.searchPlaceholder")}
          accessibilityLabel={t("nav.searchPlaceholder")}
        />
      </View>

      <View style={{ paddingVertical: space.sm, paddingHorizontal: space.md }}>
        <Separator />
      </View>

      {/* Thread list or live FTS5 search hits */}
      <Scroll style={{ flex: 1, paddingHorizontal: space.sm }}>
        <If when={threads.searchQuery().trim().length > 0}>
          <View style={{ gap: space.xs, paddingBottom: space.md }}>
            <Each of={threads.searchHits()} key={(hit) => hit.message_id}>
              {(hit) => (
                <View
                  onPress={() => void threads.selectThread(hit.thread_id)}
                  style={{
                    padding: space.sm,
                    borderRadius: radius.sm,
                    backgroundColor: palette()["sidebar-accent"],
                    gap: space.xs,
                  }}
                >
                  <Text
                    style={{
                      fontSize: fontSize.sm,
                      fontWeight: fontWeight.medium,
                      color: palette()["sidebar-foreground"],
                    }}
                  >
                    {hit.thread_title}
                  </Text>
                  <Text
                    style={{
                      fontSize: fontSize.xs,
                      color: palette()["muted-foreground"],
                    }}
                  >
                    {hit.snippet}
                  </Text>
                </View>
              )}
            </Each>
          </View>
        </If>

        <If when={threads.searchQuery().trim().length === 0}>
          <If
            when={threads.threads().length > 0}
            else={
              <Empty>
                <EmptyHeader>
                  <EmptyTitle>
                    <Text>{t("nav.noThreads")}</Text>
                  </EmptyTitle>
                  <EmptyDescription>
                    <Text>{t("nav.noThreadsDesc")}</Text>
                  </EmptyDescription>
                </EmptyHeader>
              </Empty>
            }
          >
            <View style={{ gap: space.xs, paddingBottom: space.md }}>
              <Each of={threads.threads()} key={(th) => th.id}>
                {(th) => {
                  const selected = () =>
                    ws.page() === "threads" && threads.activeThreadId() === th.id;
                  return (
                    <View
                      role="button"
                      onPress={() => void threads.selectThread(th.id)}
                      style={{
                        paddingHorizontal: space.md,
                        paddingVertical: space.sm,
                        borderRadius: radius.sm,
                        backgroundColor: selected()
                          ? palette()["sidebar-accent"]
                          : "transparent",
                        flexDirection: "row",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: space.sm,
                      }}
                    >
                      <Text
                        style={{
                          flex: 1,
                          fontSize: fontSize.body,
                          fontWeight: selected()
                            ? fontWeight.medium
                            : fontWeight.regular,
                          color: palette()["sidebar-foreground"],
                        }}
                      >
                        {th.title}
                      </Text>
                      <If when={Boolean(th.active_run_id)}>
                        <Badge variant="secondary">
                          <Text>●</Text>
                        </Badge>
                      </If>
                    </View>
                  );
                }}
              </Each>
            </View>
          </If>
        </If>
      </Scroll>

      {/* Bottom fixed navigation: Approvals Inbox + Settings */}
      <View
        style={{
          borderTopWidth: 1,
          borderColor: palette()["sidebar-border"],
          padding: space.sm,
          gap: space.xs,
        }}
      >
        <Button
          size="sm"
          variant={ws.page() === "approvals" ? "secondary" : "ghost"}
          onPress={() => ws.setPage("approvals")}
        >
          <View
            style={{
              flex: 1,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
            }}
          >
            <Text>{t("nav.approvals")}</Text>
            <If when={approvals.pendingCount() > 0}>
              <Badge variant="destructive">
                <Text>{String(approvals.pendingCount())}</Text>
              </Badge>
            </If>
          </View>
        </Button>

        <Button
          size="sm"
          variant={ws.page() === "rules" ? "secondary" : "ghost"}
          onPress={() => ws.setPage("rules")}
        >
          <Text>{t("nav.rules")}</Text>
        </Button>

        <Button
          size="sm"
          variant={ws.page() === "settings" ? "secondary" : "ghost"}
          onPress={() => ws.setPage("settings")}
        >
          <Text>{t("nav.settings")}</Text>
        </Button>
      </View>
    </View>
  );
}
