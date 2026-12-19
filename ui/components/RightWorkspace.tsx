import { Markdown, Scroll, Text, View } from "nsh";
import {
  Badge,
  Button,
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyTitle,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  Textarea,
} from "nsh-longbridge";
import { fontSize, fontWeight, MARKDOWN_OPTIONS, palette, radius, space } from "../design.ts";
import { t } from "../i18n/index.ts";
import {
  type RightPaneTab,
  useComposer,
  useRightPane,
  useThreads,
} from "../stores/index.tsx";

export function RightWorkspace() {
  const rightPane = useRightPane();
  const threads = useThreads();
  const composer = useComposer();

  const compareNodes = () => {
    const latestCompare = threads.runs().find((r) => r.shape === "compare");
    if (!latestCompare) return [];
    return threads.nodes().filter((n) => n.run_id === latestCompare.id);
  };

  const discussNodes = () => {
    const latestDiscuss = threads.runs().find((r) => r.shape === "discuss");
    if (!latestDiscuss) return [];
    return threads.nodes().filter((n) => n.run_id === latestDiscuss.id);
  };

  return (
    <If when={rightPane.open()}>
      <View
        style={{
          width: 440,
          borderLeftWidth: 1,
          borderColor: palette().border,
          backgroundColor: palette().background,
          flexDirection: "column",
        }}
      >
        <View
          style={{
            padding: space.md,
            borderBottomWidth: 1,
            borderColor: palette().border,
          }}
        >
          <Tabs
            value={rightPane.tab()}
            onChange={({ value }) => {
              if (
                value === "patch" ||
                value === "dag" ||
                value === "compare" ||
                value === "discuss"
              ) {
                rightPane.setTab(value as RightPaneTab);
              }
            }}
          >
            <TabsList accessibilityLabel={t("rightPane.title")}>
              <TabsTrigger value="patch">
                <Text>{t("rightPane.tab.patch")}</Text>
              </TabsTrigger>
              <TabsTrigger value="dag">
                <Text>{t("rightPane.tab.dag")}</Text>
              </TabsTrigger>
              <TabsTrigger value="compare">
                <Text>{t("rightPane.tab.compare")}</Text>
              </TabsTrigger>
              <TabsTrigger value="discuss">
                <Text>{t("rightPane.tab.discuss")}</Text>
              </TabsTrigger>
            </TabsList>

            <Scroll style={{ maxHeight: 680, paddingTop: space.md }}>
              {/* Tab 1: Patch & Verify */}
              <TabsContent value="patch">
                <If
                  when={threads.patches().length > 0}
                  else={
                    <Empty>
                      <EmptyHeader>
                        <EmptyTitle>
                          <Text>{t("rightPane.emptyPatch")}</Text>
                        </EmptyTitle>
                        <EmptyDescription>
                          <Text>{t("rightPane.emptyPatchDesc")}</Text>
                        </EmptyDescription>
                      </EmptyHeader>
                    </Empty>
                  }
                >
                  <View style={{ gap: space.md }}>
                    <Each of={threads.patches()} key={(p) => p.id}>
                      {(patch) => (
                        <Card>
                          <CardHeader>
                            <CardTitle>
                              <Text>{patch.title}</Text>
                            </CardTitle>
                          </CardHeader>
                          <CardContent>
                            <View style={{ gap: space.sm }}>
                              <Text
                                style={{
                                  fontSize: fontSize.body,
                                  color: palette()["muted-foreground"],
                                }}
                              >
                                {patch.summary}
                              </Text>
                              <View style={{ flexDirection: "row", gap: space.xs }}>
                                <Badge variant="secondary">
                                  <Text>{patch.verification_status}</Text>
                                </Badge>
                                <Badge variant="outline">
                                  <Text>{patch.apply_status}</Text>
                                </Badge>
                              </View>
                            </View>
                          </CardContent>
                        </Card>
                      )}
                    </Each>
                  </View>
                </If>
              </TabsContent>

              {/* Tab 2: Declarative DAG Canvas <-> YAML */}
              <TabsContent value="dag">
                <View style={{ gap: space.md }}>
                  <Text
                    style={{
                      fontSize: fontSize.sm,
                      fontWeight: fontWeight.medium,
                      color: palette().foreground,
                    }}
                  >
                    {t("rightPane.yamlLabel")}
                  </Text>

                  <Textarea
                    value={composer.workflowYaml()}
                    onChange={({ value }) => composer.setWorkflowYaml(value)}
                    accessibilityLabel={t("rightPane.yamlLabel")}
                  />

                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: space.sm,
                    }}
                  >
                    <Button
                      size="sm"
                      variant="outline"
                      onPress={() => void rightPane.validateYaml(composer.workflowYaml())}
                    >
                      <Text>{t("rightPane.yamlValidate")}</Text>
                    </Button>

                    <If when={Boolean(rightPane.validation())}>
                      <Badge
                        variant={
                          rightPane.validation()?.valid ? "secondary" : "destructive"
                        }
                      >
                        <Text>
                          {rightPane.validation()?.valid
                            ? t("rightPane.yamlValid", {
                                count: rightPane.validation()?.topological_order.length ?? 0,
                              })
                            : t("rightPane.yamlInvalid", {
                                count: rightPane.validation()?.issues.length ?? 0,
                              })}
                        </Text>
                      </Badge>
                    </If>
                  </View>

                  <If
                    when={
                      Boolean(rightPane.validation()) &&
                      !rightPane.validation()?.valid
                    }
                  >
                    <View
                      style={{
                        padding: space.sm,
                        borderRadius: radius.sm,
                        borderWidth: 1,
                        borderColor: palette().destructive,
                        gap: space.xs,
                      }}
                    >
                      <Each
                        of={rightPane.validation()?.issues ?? []}
                        key={(iss) => `${iss.code}-${iss.detail}`}
                      >
                        {(issue) => (
                          <Text
                            style={{
                              fontSize: fontSize.xs,
                              color: palette().destructive,
                            }}
                          >
                            {issue.detail}
                          </Text>
                        )}
                      </Each>
                    </View>
                  </If>
                </View>
              </TabsContent>

              {/* Tab 3: Compare & Fuse */}
              <TabsContent value="compare">
                <If
                  when={compareNodes().length > 0}
                  else={
                    <Text
                      style={{
                        fontSize: fontSize.body,
                        color: palette()["muted-foreground"],
                      }}
                    >
                      {t("rightPane.compareEmpty")}
                    </Text>
                  }
                >
                  <View style={{ gap: space.md }}>
                    <Each of={compareNodes()} key={(n) => n.id}>
                      {(node) => (
                        <Card>
                          <CardHeader>
                            <CardTitle>
                              <Text>{node.label}</Text>
                            </CardTitle>
                          </CardHeader>
                          <CardContent>
                            <Markdown
                              content={threads.streamingBuffers()[node.id] || node.output_md}
                              links={MARKDOWN_OPTIONS.links}
                              images={MARKDOWN_OPTIONS.images}
                            />
                          </CardContent>
                        </Card>
                      )}
                    </Each>
                  </View>
                </If>
              </TabsContent>

              {/* Tab 4: Discussion */}
              <TabsContent value="discuss">
                <If
                  when={discussNodes().length > 0}
                  else={
                    <Text
                      style={{
                        fontSize: fontSize.body,
                        color: palette()["muted-foreground"],
                      }}
                    >
                      {t("rightPane.discussEmpty")}
                    </Text>
                  }
                >
                  <View style={{ gap: space.md }}>
                    <Each of={discussNodes()} key={(n) => n.id}>
                      {(node) => (
                        <Card>
                          <CardHeader>
                            <CardTitle>
                              <Text>{node.label}</Text>
                            </CardTitle>
                          </CardHeader>
                          <CardContent>
                            <Markdown
                              content={threads.streamingBuffers()[node.id] || node.output_md}
                              links={MARKDOWN_OPTIONS.links}
                              images={MARKDOWN_OPTIONS.images}
                            />
                          </CardContent>
                        </Card>
                      )}
                    </Each>
                  </View>
                </If>
              </TabsContent>
            </Scroll>
          </Tabs>
        </View>
      </View>
    </If>
  );
}
