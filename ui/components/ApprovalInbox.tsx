import { cleanup, keymap, Scroll, signal, Text, View } from "nsh";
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
  Kbd,
} from "nsh-longbridge";
import { fontSize, palette, radius, space } from "../design.ts";
import type { Approval } from "../generated/protocol.ts";
import { type MessageKey, t } from "../i18n/index.ts";
import { moveInboxCursor } from "../stores/inboxLogic.ts";
import { useApprovals } from "../stores/index.tsx";

function kindKey(kind: Approval["kind"]): MessageKey {
  return `approvals.kind.${kind}` as MessageKey;
}

/**
 * Linear-inspired keyboard-first Approval Queue.
 * Shortcuts: `j`/`k` navigate · `⌘↵` approve · `⇧⌘↵` approve similar in thread · `r` reject.
 * Always displays clean `workspace_label` badges (never raw temporary worktree paths).
 */
export function ApprovalInbox() {
  const approvals = useApprovals();
  const pending = () =>
    approvals.approvals().filter((a: Approval) => a.status === "pending");
  const selectedId = signal<string | null>(null);

  const activeId = (): string | null => {
    const list = pending();
    if (list.length === 0) return null;
    const current = selectedId();
    if (current && list.some((a) => a.id === current)) return current;
    return list[0].id;
  };

  const move = (dir: "next" | "prev") => {
    const ids = pending().map((a) => a.id);
    selectedId.set(moveInboxCursor(ids, activeId(), dir));
  };

  cleanup(
    keymap({
      j: () => move("next"),
      k: () => move("prev"),
      "mod+enter": () => {
        const id = activeId();
        if (id) void approvals.resolve(id, true);
      },
      "shift+mod+enter": () => {
        const id = activeId();
        if (id) void approvals.resolve(id, true, { approveSimilarInThread: true });
      },
      r: () => {
        const id = activeId();
        if (id) void approvals.resolve(id, false);
      },
      escape: () => selectedId.set(null),
    }),
  );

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
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            flexWrap: "wrap",
            gap: space.sm,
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
          <View style={{ flexDirection: "row", alignItems: "center", gap: space.xs }}>
            <Kbd>
              <Text>j / k</Text>
            </Kbd>
            <Kbd>
              <Text>⌘↵</Text>
            </Kbd>
            <Kbd>
              <Text>⇧⌘↵</Text>
            </Kbd>
            <Kbd>
              <Text>r</Text>
            </Kbd>
          </View>
        </View>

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
            <Each of={pending()} key={(a: Approval) => a.id}>
              {(item: Approval) => {
                const isSelected = () => activeId() === item.id;
                return (
                  <View
                    onPress={() => selectedId.set(item.id)}
                    style={{
                      borderRadius: radius.md,
                      borderWidth: isSelected() ? 2 : 1,
                      borderColor: isSelected() ? palette().ring : palette().border,
                    }}
                  >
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
                        <View style={{ flexDirection: "row", gap: space.sm, flexWrap: "wrap" }}>
                          <Button
                            size="sm"
                            onPress={() => void approvals.resolve(item.id, true)}
                          >
                            <Text>{t("approvals.approve")}</Text>
                          </Button>
                          <Button
                            size="sm"
                            variant="secondary"
                            onPress={() =>
                              void approvals.resolve(item.id, true, {
                                approveSimilarInThread: true,
                              })
                            }
                          >
                            <Text>{t("approvals.approveSimilar")}</Text>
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
                  </View>
                );
              }}
            </Each>
          </View>
        </If>
      </View>
    </Scroll>
  );
}
