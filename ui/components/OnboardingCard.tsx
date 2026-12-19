import { Text, View } from "nsh";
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
import { t } from "../i18n/index.ts";
import { useComposer, useConnection } from "../stores/index.tsx";

/**
 * Magpie-inspired zero-CLI-wall discovery card.
 * Shows detected local CLIs, install/login hints, and a 1-click Built-in Demo path
 * so everyday users never hit a terminal wall on first launch.
 */
export function OnboardingCard() {
  const conn = useConnection();
  const composer = useComposer();

  const readyCliCount = () =>
    conn.agents().filter((a) => a.availability === "ready").length;

  const demoAgent = () =>
    conn.agents().find((a) => a.availability === "mock");

  return (
    <Card>
      <CardHeader>
        <CardTitle>
          <Text>{t("onboarding.title")}</Text>
        </CardTitle>
        <CardDescription>
          <Text>{t("onboarding.desc")}</Text>
        </CardDescription>
      </CardHeader>

      <CardContent>
        <View style={{ gap: space.sm }}>
          <Each of={conn.agents().slice(0, 5)} key={(a) => a.id}>
            {(agent) => (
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
                      <Text>
                        {agent.availability === "ready"
                          ? t("composer.readyBadge")
                          : agent.availability === "mock"
                            ? t("composer.demoBadge")
                            : t("composer.missingBadge")}
                      </Text>
                    </Badge>
                  </View>

                  <If when={agent.availability === "missing_cli" && Boolean(agent.install_hint)}>
                    <Text
                      style={{
                        fontSize: fontSize.xs,
                        color: palette()["muted-foreground"],
                      }}
                    >
                      {`${t("onboarding.installCmd")}: ${agent.install_hint ?? ""}`}
                    </Text>
                  </If>
                </View>

                <If when={agent.availability === "ready" || agent.availability === "mock"}>
                  <Button
                    size="xs"
                    variant="outline"
                    onPress={() => composer.selectSingleAgent(agent)}
                  >
                    <Text>{t("composer.pickAgents")}</Text>
                  </Button>
                </If>
              </View>
            )}
          </Each>
        </View>
      </CardContent>

      <If when={readyCliCount() === 0 && Boolean(demoAgent())}>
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
  );
}
