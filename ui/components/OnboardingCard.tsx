import { openUrl, signal, Text, View } from "nsh";
import {
  Badge,
  Button,
  Card,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
} from "nsh-longbridge";
import { fontSize, fontWeight, palette, radius, space } from "../design.ts";
import type { AgentInfo, SetupEvent } from "../generated/protocol.ts";
import { t } from "../i18n/index.ts";
import { useComposer, useConnection } from "../stores/index.tsx";

/**
 * Magpie-inspired zero-CLI-wall discovery & guided setup card.
 * - Automatically stays silent when a ready external CLI is already authenticated.
 * - Provides 1-click in-app Install / OAuth Sign-In with live streaming logs and
 *   clickable OAuth URLs, plus instant Built-in Studio Demo access.
 */
export function OnboardingCard() {
  const conn = useConnection();
  const composer = useComposer();
  const activeSetupAgentId = signal<string | null>(null);

  const readyCliCount = () =>
    conn.agents().filter((a: AgentInfo) => a.availability === "ready").length;

  const demoAgent = () =>
    conn.agents().find((a: AgentInfo) => a.availability === "mock");

  const activeLogs = (): SetupEvent[] => {
    const id = activeSetupAgentId();
    return id ? conn.setupEventsFor(id) : [];
  };

  const latestAuthUrl = (): string | null => {
    const logs = activeLogs();
    for (let i = logs.length - 1; i >= 0; i -= 1) {
      if (logs[i].auth_url) return logs[i].auth_url;
    }
    return null;
  };

  const badgeLabel = (agent: AgentInfo) => {
    if (agent.availability === "ready") return t("composer.readyBadge");
    if (agent.availability === "needs_auth") return t("composer.needsAuthBadge");
    if (agent.availability === "mock") return t("composer.demoBadge");
    return t("composer.missingBadge");
  };

  return (
    <If when={readyCliCount() === 0}>
      <Card>
        <CardHeader>
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              gap: space.sm,
            }}
          >
            <CardTitle>
              <Text>{t("onboarding.title")}</Text>
            </CardTitle>
            <Button
              size="xs"
              variant="ghost"
              onPress={() => void conn.probeAgents()}
            >
              <Text>{t("onboarding.reprobe")}</Text>
            </Button>
          </View>
          <CardDescription>
            <Text>{t("onboarding.desc")}</Text>
          </CardDescription>
        </CardHeader>

        <CardContent>
          <View style={{ gap: space.sm }}>
            <Each of={conn.agents().slice(0, 5)} key={(a: AgentInfo) => a.id}>
              {(agent: AgentInfo) => (
                <View
                  style={{
                    padding: space.md,
                    borderRadius: radius.sm,
                    borderWidth: 1,
                    borderColor: palette().border,
                    backgroundColor: palette().card,
                    flexDirection: "row",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: space.md,
                  }}
                >
                  <View style={{ flex: 1, gap: space.xs }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
                      <Text
                        style={{
                          fontSize: fontSize.body,
                          fontWeight: fontWeight.medium,
                          color: palette().foreground,
                        }}
                      >
                        {agent.display_name}
                      </Text>
                      <Badge
                        variant={
                          agent.availability === "ready"
                            ? "default"
                            : agent.availability === "mock"
                              ? "secondary"
                              : "outline"
                        }
                      >
                        <Text>{badgeLabel(agent)}</Text>
                      </Badge>
                    </View>

                    <If when={Boolean(agent.version || agent.install_hint)}>
                      <Text
                        style={{
                          fontSize: fontSize.xs,
                          color: palette()["muted-foreground"],
                        }}
                      >
                        {agent.version ?? agent.install_hint ?? ""}
                      </Text>
                    </If>
                  </View>

                  <View style={{ flexDirection: "row", gap: space.xs }}>
                    <If when={agent.availability === "missing_cli"}>
                      <Button
                        size="xs"
                        variant="outline"
                        onPress={() => {
                          activeSetupAgentId.set(agent.id);
                          void conn.startAgentSetup(agent.id, "install");
                        }}
                      >
                        <Text>{t("onboarding.installNow")}</Text>
                      </Button>
                    </If>

                    <If when={agent.availability === "needs_auth"}>
                      <Button
                        size="xs"
                        onPress={() => {
                          activeSetupAgentId.set(agent.id);
                          void conn.startAgentSetup(agent.id, "login");
                        }}
                      >
                        <Text>{t("onboarding.loginNow")}</Text>
                      </Button>
                    </If>

                    <If when={agent.availability === "ready" || agent.availability === "mock"}>
                      <Button
                        size="xs"
                        variant="secondary"
                        onPress={() => composer.selectSingleAgent(agent)}
                      >
                        <Text>{t("composer.pickAgents")}</Text>
                      </Button>
                    </If>
                  </View>
                </View>
              )}
            </Each>

            {/* Live streaming setup & OAuth auth_url log drawer */}
            <If when={activeLogs().length > 0}>
              <View
                style={{
                  padding: space.md,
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
                  }}
                >
                  <Text
                    style={{
                      fontSize: fontSize.xs,
                      fontWeight: fontWeight.semibold,
                      color: palette().foreground,
                    }}
                  >
                    {t("onboarding.setupLogs")}
                  </Text>
                  <If when={Boolean(latestAuthUrl())}>
                    <Button
                      size="xs"
                      onPress={() => {
                        const url = latestAuthUrl();
                        if (url) openUrl(url);
                      }}
                    >
                      <Text>{t("onboarding.openAuthUrl")}</Text>
                    </Button>
                  </If>
                </View>

                <Text
                  style={{
                    fontSize: fontSize.xs,
                    color: palette()["muted-foreground"],
                  }}
                >
                  {activeLogs()
                    .slice(-6)
                    .map((ev: SetupEvent) => ev.line)
                    .join("\n")}
                </Text>
              </View>
            </If>
          </View>
        </CardContent>

        <If when={Boolean(demoAgent())}>
          <CardFooter>
            <Button
              onPress={() => {
                const demo = demoAgent();
                if (demo) composer.selectSingleAgent(demo);
              }}
            >
              <Text>{t("onboarding.startDemo")}</Text>
            </Button>
          </CardFooter>
        </If>
      </Card>
    </If>
  );
}
