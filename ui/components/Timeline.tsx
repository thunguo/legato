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
  Spinner,
} from "nsh-longbridge";
import { fontSize, fontWeight, MARKDOWN_OPTIONS, palette, radius, space } from "../design.ts";
import type { Run, RunNode } from "../generated/protocol.ts";
import { type MessageKey, t } from "../i18n/index.ts";
import {
  useComposer,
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

function RunCard(props: { run: Run }) {
  const threads = useThreads();
  const rightPane = useRightPane();
  const composer = useComposer();

  const runNodes = (): RunNode[] =>
    threads.nodes().filter((n) => n.run_id === props.run.id);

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
          <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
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
          {/* Compact DAG / multi-agent node status strip */}
          <If when={runNodes().length > 1}>
            <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.xs }}>
              <Each of={runNodes()} key={(n) => n.id}>
                {(node) => (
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
            <Each of={runNodes()} key={(n) => n.id}>
              {(node) => {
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
        </View>
      </CardContent>

      <CardFooter>
        <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
          <Button
            size="xs"
            variant="outline"
            onPress={() => rightPane.openWithTab(targetTab())}
          >
            <Text>{t("timeline.openWorkspace")}</Text>
          </Button>

          <If when={props.run.shape === "compare" && props.run.status === "succeeded"}>
            <Button
              size="xs"
              variant="secondary"
              onPress={() => void composer.startCrossDiscuss(props.run.prompt)}
            >
              <Text>{t("timeline.enterDiscuss")}</Text>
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
          <Each of={orderedRuns()} key={(r) => r.id}>
            {(run) => <RunCard run={run} />}
          </Each>
        </If>
      </View>
    </Scroll>
  );
}
