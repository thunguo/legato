import { Scroll, Text, View } from "nsh";
import {
  Badge,
  Button,
  Card,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyTitle,
} from "nsh-longbridge";
import { fontSize, palette, space } from "../design.ts";
import type { Approval } from "../generated/protocol.ts";
import { type MessageKey, t } from "../i18n/index.ts";
import { useApprovals } from "../stores/index.tsx";

function kindKey(kind: Approval["kind"]): MessageKey {
  return `approvals.kind.${kind}` as MessageKey;
}

/**
 * Linear-inspired 1-click Approval Queue.
 * Always displays clean `workspace_label` badges (never raw temporary worktree paths).
 */
export function ApprovalInbox() {
  const approvals = useApprovals();
  const pending = () => approvals.approvals().filter((a) => a.status === "pending");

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
          maxWidth: 760,
          alignSelf: "center",
          gap: space.lg,
        }}
      >
        <Text
          style={{
            fontSize: fontSize.body,
            color: palette()["muted-foreground"],
          }}
        >
          {t("approvals.subtitle")}
        </Text>

        <If
          when={pending().length > 0}
          else={
            <Empty>
              <EmptyHeader>
                <EmptyTitle>
                  <Text>{t("approvals.emptyTitle")}</Text>
                </EmptyTitle>
                <EmptyDescription>
                  <Text>{t("approvals.emptyDesc")}</Text>
                </EmptyDescription>
              </EmptyHeader>
            </Empty>
          }
        >
          <View style={{ gap: space.md }}>
            <Each of={pending()} key={(a) => a.id}>
              {(item) => (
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
                        <Text>{item.title}</Text>
                      </CardTitle>
                      <View style={{ flexDirection: "row", gap: space.xs }}>
                        <Badge variant="outline">
                          <Text>{item.workspace_label}</Text>
                        </Badge>
                        <Badge variant="secondary">
                          <Text>{t(kindKey(item.kind))}</Text>
                        </Badge>
                      </View>
                    </View>
                    <CardDescription>
                      <Text>{item.summary}</Text>
                    </CardDescription>
                  </CardHeader>

                  <CardContent>
                    <Text
                      style={{
                        fontSize: fontSize.xs,
                        color: palette()["muted-foreground"],
                      }}
                    >
                      {item.payload_json}
                    </Text>
                  </CardContent>

                  <CardFooter>
                    <View style={{ flexDirection: "row", gap: space.sm }}>
                      <Button
                        size="sm"
                        onPress={() => void approvals.resolve(item.id, true)}
                      >
                        <Text>{t("approvals.approve")}</Text>
                      </Button>
                      <Button
                        size="sm"
                        variant="outline"
                        onPress={() => void approvals.resolve(item.id, false)}
                      >
                        <Text>{t("approvals.reject")}</Text>
                      </Button>
                    </View>
                  </CardFooter>
                </Card>
              )}
            </Each>
          </View>
        </If>
      </View>
    </Scroll>
  );
}
