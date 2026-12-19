import { Markdown, Scroll, Text, View } from "nsh";
import {
  Badge,
  Button,
  Card,
  CardContent,
  CardFooter,
  CardHeader,
  CardTitle,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyTitle,
  Popover,
  Spinner,
} from "nsh-longbridge";
import { fontSize, fontWeight, MARKDOWN_OPTIONS, palette, radius, space } from "../design.ts";
import type { AgentInfo, HandoffReceipt, Patch, Run, RunNode } from "../generated/protocol.ts";
import { type MessageKey, t } from "../i18n/index.ts";
import {
  useComposer,
  useConnection,
  useRightPane,
  useThreads,
} from "../stores/index.tsx";
import { OnboardingCard } from "./OnboardingCard.tsx";

function statusKey(status: Run["status"]): MessageKey {
  return `timeline.runStatus.${status}` as MessageKey;
}

function shapeKey(shape: Run["shape"]): MessageKey {
  return `composer.shape.${shape}` as MessageKey;
}

function handoffBannerText(receipt: HandoffReceipt): string {
  if (receipt.mode === "hot_resume") {
    return `${receipt.to_agent_id} · ${t("handoff.hot_resume")}`;
  }
  if (receipt.mode === "cross_agent_packet") {
    const route = receipt.from_agent_id
      ? `${receipt.from_agent_id} → ${receipt.to_agent_id}`
      : receipt.to_agent_id;
    return `${route} · ${t("handoff.cross_agent_packet", {
      rules: receipt.rules_count,
      files: receipt.diff_files_count,
    })}`;
  }
  return `${receipt.to_agent_id} · ${t("handoff.fresh", { rules: receipt.rules_count })}`;
}

function RunCard(props: { run: Run }) {
  const conn = useConnection();
  const threads = useThreads();
  const rightPane = useRightPane();
  const composer = useComposer();

  const runNodes = (): RunNode[] =>
    threads.nodes().filter((n: RunNode) => n.run_id === props.run.id);

  const runPatches = (): Patch[] =>
    threads.patches().filter((p: Patch) => p.run_id === props.run.id);

  const handoff = (): HandoffReceipt | undefined =>
    threads.handoffsByRun()[props.run.id];

  const liveTextForNode = (node: RunNode): string =>
    threads.streamingBuffers()[node.id] || node.output_md;

  const isRunning = () =>
    props.run.status === "running" ||
    props.run.status === "queued" ||
    props.run.status === "waiting_approval";

  const targetTab = () => {
    if (props.run.shape === "compare") return "compare" as const;
    if (props.run.shape === "discuss") return "discuss" as const;
    if (props.run.shape === "dag") return "dag" as const;
    return "patch" as const;
  };

  return (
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
          <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm, flex: 1 }}>
            <Badge variant="outline">
              <Text>{t(shapeKey(props.run.shape))}</Text>
            </Badge>
            <CardTitle>
              <Text>{props.run.prompt}</Text>
            </CardTitle>
          </View>

          <View style={{ flexDirection: "row", alignItems: "center", gap: space.xs }}>
            <If when={isRunning()}>
              <Spinner size="sm" />
            </If>
            <Badge
              variant={
                props.run.status === "failed"
                  ? "destructive"
                  : props.run.status === "succeeded"
                    ? "secondary"
                    : "default"
              }
            >
              <Text>{t(statusKey(props.run.status))}</Text>
            </Badge>
          </View>
        </View>
      </CardHeader>

      <CardContent>
        <View style={{ gap: space.md }}>
          {/* Live Context Spine transparent handoff badge */}
          <If when={Boolean(handoff())}>
            <View
              style={{
                paddingHorizontal: space.sm,
                paddingVertical: space.xs,
                borderRadius: radius.sm,
                backgroundColor: palette().accent,
              }}
            >
              <Text
                style={{
                  fontSize: fontSize.xs,
                  color: palette()["accent-foreground"],
                }}
              >
                {handoff() ? handoffBannerText(handoff() as HandoffReceipt) : ""}
              </Text>
            </View>
          </If>

          {/* Compact DAG / multi-agent node status strip */}
          <If when={runNodes().length > 1}>
            <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.xs }}>
              <Each of={runNodes()} key={(n: RunNode) => n.id}>
                {(node: RunNode) => (
                  <Badge
                    variant={
                      node.status === "failed"
                        ? "destructive"
                        : node.status === "running" || node.status === "waiting_approval"
                          ? "default"
                          : "secondary"
                    }
                  >
                    <Text>{`${node.label} · ${node.status}`}</Text>
                  </Badge>
                )}
              </Each>
            </View>
          </If>

          {/* Live streaming or final Markdown outcome per node */}
          <View style={{ gap: space.md }}>
            <Each of={runNodes()} key={(n: RunNode) => n.id}>
              {(node: RunNode) => {
                const body = () => liveTextForNode(node);
                return (
                  <If when={body().length > 0}>
                    <View
                      style={{
                        padding: space.md,
                        borderRadius: radius.sm,
                        backgroundColor: palette().muted,
                        gap: space.xs,
                      }}
                    >
                      <If when={runNodes().length > 1}>
                        <Text
                          style={{
                            fontSize: fontSize.xs,
                            fontWeight: fontWeight.semibold,
                            color: palette()["muted-foreground"],
                          }}
                        >
                          {node.label}
                        </Text>
                      </If>
                      <Markdown
                        content={body()}
                        links={MARKDOWN_OPTIONS.links}
                        images={MARKDOWN_OPTIONS.images}
                      />
                    </View>
                  </If>
                );
              }}
            </Each>
          </View>

          {/* Inline Patch & Verify summary strip */}
          <If when={runPatches().length > 0}>
            <View style={{ gap: space.xs }}>
              <Each of={runPatches()} key={(p: Patch) => p.id}>
                {(patch: Patch) => (
                  <View
                    style={{
                      padding: space.sm,
                      borderRadius: radius.sm,
                      borderWidth: 1,
                      borderColor: palette().border,
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: space.sm,
                    }}
                  >
                    <Text
                      style={{
                        fontSize: fontSize.sm,
                        color: palette().foreground,
                      }}
                    >
                      {`${patch.title} · ${patch.summary}`}
                    </Text>
                    <Button
                      size="xs"
                      variant="outline"
                      onPress={() => void rightPane.openPatchDiff(patch.id)}
                    >
                      <Text>{t("rightPane.tab.patch")}</Text>
                    </Button>
                  </View>
                )}
              </Each>
            </View>
          </If>
        </View>
      </CardContent>

      <CardFooter>
        <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm, flexWrap: "wrap" }}>
          <Button
            size="xs"
            variant="outline"
            onPress={() => rightPane.openWithTab(targetTab())}
          >
            <Text>{t("timeline.openWorkspace")}</Text>
          </Button>

          <If when={Boolean(props.run.base_snapshot_id) && !isRunning()}>
            <Button
              size="xs"
              variant="ghost"
              onPress={() => {
                if (props.run.base_snapshot_id) {
                  void threads.restoreSnapshot(props.run.base_snapshot_id);
                }
              }}
            >
              <Text>{t("patch.rollback")}</Text>
            </Button>
          </If>

          <If when={props.run.shape === "compare" && props.run.status === "succeeded"}>
            <Button
              size="xs"
              variant="secondary"
              onPress={() => void composer.startCrossDiscuss(props.run.id)}
            >
              <Text>{t("timeline.enterDiscuss")}</Text>
            </Button>

            <Popover
              placement="top"
              align="start"
              trigger={
                <Button size="xs" variant="ghost">
                  <Text>{t("fuse.inviteAgent")}</Text>
                </Button>
              }
            >
              <View style={{ width: 220, gap: space.xs }}>
                <Each of={conn.agents()} key={(a: AgentInfo) => a.id}>
                  {(agent: AgentInfo) => (
                    <Button
                      size="xs"
                      variant="ghost"
                      onPress={() => void composer.inviteAgentToRun(props.run.id, agent)}
                    >
                      <Text>{agent.display_name}</Text>
                    </Button>
                  )}
                </Each>
              </View>
            </Popover>
          </If>

          <If when={props.run.shape === "discuss" && props.run.status === "succeeded"}>
            <Button
              size="xs"
              variant="secondary"
              onPress={() =>
                void composer.promoteRunToDecision(
                  props.run.id,
                  props.run.prompt.slice(0, 48),
                )
              }
            >
              <Text>{t("fuse.promoteDecision")}</Text>
            </Button>
          </If>

          <If when={isRunning()}>
            <Button
              size="xs"
              variant="destructive"
              onPress={() => void threads.cancelRun(props.run.id)}
            >
              <Text>{t("timeline.cancelRun")}</Text>
            </Button>
          </If>
        </View>
      </CardFooter>
    </Card>
  );
}

export function Timeline() {
  const threads = useThreads();

  const orderedRuns = () => [...threads.runs()].reverse();

  return (
    <Scroll
      style={{
        flex: 1,
        backgroundColor: palette().background,
        paddingHorizontal: space.xl,
        paddingVertical: space.lg,
      }}
    >
      <View
        style={{
          width: "100%",
          maxWidth: 820,
          alignSelf: "center",
          gap: space.lg,
          paddingBottom: space.xxl,
        }}
      >
        <If
          when={orderedRuns().length > 0}
          else={
            <View style={{ gap: space.lg }}>
              <Empty>
                <EmptyHeader>
                  <EmptyTitle>
                    <Text>{t("timeline.emptyTitle")}</Text>
                  </EmptyTitle>
                  <EmptyDescription>
                    <Text>{t("timeline.emptyDesc")}</Text>
                  </EmptyDescription>
                </EmptyHeader>
              </Empty>
              <OnboardingCard />
            </View>
          }
        >
          <Each of={orderedRuns()} key={(r: Run) => r.id}>
            {(run: Run) => <RunCard run={run} />}
          </Each>
        </If>
      </View>
    </Scroll>
  );
}
