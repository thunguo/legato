import { Scroll, Text, View } from "nsh";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Button,
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  Field,
  FieldContent,
  FieldDescription,
  FieldGroup,
  FieldLabel,
  Select,
  Separator,
} from "nsh-longbridge";
import { fontSize, fontWeight, palette, radius, space } from "../design.ts";
import type { IsolationMode } from "../generated/protocol.ts";
import { type Locale, locale, setLocale, t } from "../i18n/index.ts";
import { type AppearanceSetting, useConnection } from "../stores/index.tsx";

export function SettingsView() {
  const conn = useConnection();

  const daemonSummary = () => {
    const st = conn.status();
    if (!st) return t("header.daemonDisconnected");
    return t("settings.daemonVersion", {
      version: st.daemon_version,
      protocol: st.protocol_version,
      pid: st.pid,
    });
  };

  return (
    <Scroll
      style={{
        flex: 1,
        backgroundColor: palette().background,
        padding: space.xl,
      }}
    >
      <View
        style={{
          width: "100%",
          maxWidth: 720,
          alignSelf: "center",
          gap: space.xl,
          paddingBottom: space.xxl,
        }}
      >
        <Card>
          <CardHeader>
            <CardTitle>
              <Text>{t("settings.title")}</Text>
            </CardTitle>
          </CardHeader>
          <CardContent>
            <FieldGroup>
              <Field orientation="horizontal">
                <FieldContent>
                  <FieldLabel>
                    <Text>{t("settings.language")}</Text>
                  </FieldLabel>
                  <FieldDescription>
                    <Text>{t("settings.languageDesc")}</Text>
                  </FieldDescription>
                </FieldContent>
                <Select
                  size="sm"
                  items={[
                    { value: "zh-CN", title: "简体中文" },
                    { value: "en-US", title: "English" },
                  ]}
                  value={locale()}
                  onChange={({ value }) => {
                    if (value === "zh-CN" || value === "en-US") {
                      setLocale(value as Locale);
                    }
                  }}
                  accessibilityLabel={t("settings.language")}
                />
              </Field>

              <Separator />

              <Field orientation="horizontal">
                <FieldContent>
                  <FieldLabel>
                    <Text>{t("settings.appearance")}</Text>
                  </FieldLabel>
                </FieldContent>
                <Select
                  size="sm"
                  items={[
                    { value: "system", title: t("settings.appearance.system") },
                    { value: "light", title: t("settings.appearance.light") },
                    { value: "dark", title: t("settings.appearance.dark") },
                  ]}
                  value={conn.appearance()}
                  onChange={({ value }) => {
                    if (value === "system" || value === "light" || value === "dark") {
                      conn.setAppearance(value as AppearanceSetting);
                    }
                  }}
                  accessibilityLabel={t("settings.appearance")}
                />
              </Field>

              <Separator />

              <Field orientation="horizontal">
                <FieldContent>
                  <FieldLabel>
                    <Text>{t("settings.isolation")}</Text>
                  </FieldLabel>
                </FieldContent>
                <Select
                  size="sm"
                  items={[
                    {
                      value: "direct_snapshot",
                      title: t("settings.isolation.direct_snapshot"),
                    },
                    {
                      value: "worktree_cow",
                      title: t("settings.isolation.worktree_cow"),
                    },
                    {
                      value: "read_only",
                      title: t("settings.isolation.read_only"),
                    },
                  ]}
                  value={conn.defaultIsolation()}
                  onChange={({ value }) => {
                    if (
                      value === "direct_snapshot" ||
                      value === "worktree_cow" ||
                      value === "read_only"
                    ) {
                      conn.setDefaultIsolation(value as IsolationMode);
                    }
                  }}
                  accessibilityLabel={t("settings.isolation")}
                />
              </Field>
            </FieldGroup>
          </CardContent>
        </Card>

        {/* Local Daemon status & graceful hot-upgrade stop */}
        <Card>
          <CardHeader>
            <CardTitle>
              <Text>{t("settings.daemon")}</Text>
            </CardTitle>
          </CardHeader>
          <CardContent>
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
                gap: space.md,
              }}
            >
              <Text
                style={{
                  fontSize: fontSize.body,
                  color: palette()["muted-foreground"],
                }}
              >
                {daemonSummary()}
              </Text>

              <AlertDialog
                trigger={
                  <Button size="sm" variant="outline">
                    <Text>{t("settings.daemonUpgradeStop")}</Text>
                  </Button>
                }
              >
                <AlertDialogContent>
                  <AlertDialogHeader>
                    <AlertDialogTitle>
                      <Text>{t("settings.daemonUpgradeTitle")}</Text>
                    </AlertDialogTitle>
                    <AlertDialogDescription>
                      <Text>{t("settings.daemonUpgradeDesc")}</Text>
                    </AlertDialogDescription>
                  </AlertDialogHeader>
                  <AlertDialogFooter>
                    <AlertDialogCancel>
                      <Text>{t("settings.cancel")}</Text>
                    </AlertDialogCancel>
                    <AlertDialogAction
                      variant="destructive"
                      onPress={() => void conn.shutdownForUpgrade()}
                    >
                      <Text>{t("settings.confirm")}</Text>
                    </AlertDialogAction>
                  </AlertDialogFooter>
                </AlertDialogContent>
              </AlertDialog>
            </View>
          </CardContent>
        </Card>

        {/* Detected Agent Adapters & declared Capabilities */}
        <Card>
          <CardHeader>
            <CardTitle>
              <Text>{t("settings.agents")}</Text>
            </CardTitle>
          </CardHeader>
          <CardContent>
            <View style={{ gap: space.sm }}>
              <Each of={conn.agents()} key={(a) => a.id}>
                {(agent) => (
                  <View
                    style={{
                      padding: space.md,
                      borderRadius: radius.sm,
                      borderWidth: 1,
                      borderColor: palette().border,
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: space.md,
                    }}
                  >
                    <View style={{ gap: space.xs }}>
                      <Text
                        style={{
                          fontSize: fontSize.body,
                          fontWeight: fontWeight.medium,
                          color: palette().foreground,
                        }}
                      >
                        {agent.display_name}
                      </Text>
                      <Text
                        style={{
                          fontSize: fontSize.xs,
                          color: palette()["muted-foreground"],
                        }}
                      >
                        {`${agent.binary_name} · ${agent.models.join(", ")}`}
                      </Text>
                    </View>

                    <Badge
                      variant={
                        agent.availability === "ready"
                          ? "default"
                          : agent.availability === "mock"
                            ? "secondary"
                            : "outline"
                      }
                    >
                      <Text>{agent.availability}</Text>
                    </Badge>
                  </View>
                )}
              </Each>
            </View>
          </CardContent>
        </Card>
      </View>
    </Scroll>
  );
}
