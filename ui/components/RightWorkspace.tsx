import { Markdown, Scroll, signal, Text, View } from "nsh";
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
  Input,
  Separator,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  Textarea,
} from "nsh-longbridge";
import { fontSize, fontWeight, MARKDOWN_OPTIONS, palette, radius, space } from "../design.ts";
import type {
  Patch,
  PatchFileSummary,
  ReviewComment,
  RunNode,
  WorkflowIssue,
} from "../generated/protocol.ts";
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

  const verifyCmd = signal("cargo test --workspace");
  const commentDraft = signal("");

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

  const activePatch = () => rightPane.activePatchDetail();

  return (
    <If when={rightPane.open()}>
      <View
        style={{
          width: 460,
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
              {/* Tab 1: Unified PR-grade Patch & Verify Desk */}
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
                    {/* Patch selector strip */}
                    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.xs }}>
                      <Each of={threads.patches()} key={(p: Patch) => p.id}>
                        {(patch: Patch) => (
                          <Button
                            size="xs"
                            variant={activePatch()?.patch.id === patch.id ? "default" : "outline"}
                            onPress={() => void rightPane.openPatchDiff(patch.id)}
                          >
                            <Text>{patch.title}</Text>
                          </Button>
                        )}
                      </Each>
                    </View>

                    <If when={Boolean(activePatch())}>
                      {() => {
                        const detail = activePatch();
                        if (!detail) return null;
                        const firstFile = detail.patch.files_changed[0]?.path ?? "README.md";
                        const primaryAgent = composer.selectedAgents()[0] ?? {
                          agent_id: "legato-demo",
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
                                <CardTitle>
                                  <Text>{detail.patch.title}</Text>
                                </CardTitle>
                                <View style={{ flexDirection: "row", gap: space.xs }}>
                                  <Badge variant="secondary">
                                    <Text>{detail.patch.verification_status}</Text>
                                  </Badge>
                                  <Badge variant="outline">
                                    <Text>{detail.patch.apply_status}</Text>
                                  </Badge>
                                </View>
                              </View>
                            </CardHeader>

                            <CardContent>
                              <View style={{ gap: space.md }}>
                                {/* Changed file pills */}
                                <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.xs }}>
                                  <Each
                                    of={detail.patch.files_changed}
                                    key={(f: PatchFileSummary) => f.path}
                                  >
                                    {(file: PatchFileSummary) => (
                                      <Badge variant="outline">
                                        <Text>{`${file.path} (+${file.additions} -${file.deletions})`}</Text>
                                      </Badge>
                                    )}
                                  </Each>
                                </View>

                                {/* Unified diff preview */}
                                <View
                                  style={{
                                    padding: space.sm,
                                    borderRadius: radius.sm,
                                    backgroundColor: palette().muted,
                                  }}
                                >
                                  <Markdown
                                    content={`\`\`\`diff\n${detail.diff_text.slice(0, 4000)}\n\`\`\``}
                                    links={MARKDOWN_OPTIONS.links}
                                    images={MARKDOWN_OPTIONS.images}
                                  />
                                </View>

                                {/* Verify command + Apply / Revert buttons */}
                                <View style={{ gap: space.xs }}>
                                  <View style={{ flexDirection: "row", gap: space.xs }}>
                                    <View style={{ flex: 1 }}>
                                      <Input
                                        size="xs"
                                        value={verifyCmd()}
                                        onChange={({ value }) => verifyCmd.set(value)}
                                        placeholder={t("patch.verifyCmdPlaceholder")}
                                        accessibilityLabel={t("patch.verify")}
                                      />
                                    </View>
                                    <Button
                                      size="xs"
                                      variant="outline"
                                      onPress={() =>
                                        void rightPane.verifyPatch(detail.patch.id, verifyCmd())
                                      }
                                    >
                                      <Text>{t("patch.verify")}</Text>
                                    </Button>
                                  </View>

                                  <View style={{ flexDirection: "row", gap: space.xs }}>
                                    <Button
                                      size="xs"
                                      onPress={() => void rightPane.applyPatch(detail.patch.id)}
                                    >
                                      <Text>{t("patch.apply")}</Text>
                                    </Button>
                                    <Button
                                      size="xs"
                                      variant="outline"
                                      onPress={() => void rightPane.revertPatch(detail.patch.id)}
                                    >
                                      <Text>{t("patch.revert")}</Text>
                                    </Button>
                                  </View>
                                </View>

                                <If when={Boolean(detail.patch.verification_log)}>
                                  <View
                                    style={{
                                      padding: space.sm,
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
                                      {detail.patch.verification_log ?? ""}
                                    </Text>
                                  </View>
                                </If>

                                <Separator />

                                {/* Inline review comments + 1-click Dispatch Fix */}
                                <View style={{ gap: space.xs }}>
                                  <Each
                                    of={detail.comments}
                                    key={(c: ReviewComment) => c.id}
                                  >
                                    {(comment: ReviewComment) => (
                                      <View
                                        style={{
                                          padding: space.sm,
                                          borderRadius: radius.sm,
                                          borderWidth: 1,
                                          borderColor: palette().border,
                                          gap: space.xs,
                                        }}
                                      >
                                        <Text
                                          style={{
                                            fontSize: fontSize.xs,
                                            fontWeight: fontWeight.semibold,
                                            color: palette()["muted-foreground"],
                                          }}
                                        >
                                          {`${comment.file_path}:${comment.line_number}`}
                                        </Text>
                                        <Text
                                          style={{
                                            fontSize: fontSize.sm,
                                            color: palette().foreground,
                                          }}
                                        >
                                          {comment.body}
                                        </Text>
                                        <Button
                                          size="xs"
                                          variant="secondary"
                                          onPress={() =>
                                            void rightPane.dispatchPatchFix(
                                              detail.patch.id,
                                              comment.body,
                                              primaryAgent,
                                              comment.id,
                                            )
                                          }
                                        >
                                          <Text>{t("patch.dispatchFix")}</Text>
                                        </Button>
                                      </View>
                                    )}
                                  </Each>

                                  <View style={{ flexDirection: "row", gap: space.xs }}>
                                    <View style={{ flex: 1 }}>
                                      <Input
                                        size="xs"
                                        value={commentDraft()}
                                        onChange={({ value }) => commentDraft.set(value)}
                                        placeholder={t("patch.commentPlaceholder")}
                                        accessibilityLabel={t("patch.addComment")}
                                      />
                                    </View>
                                    <Button
                                      size="xs"
                                      variant="outline"
                                      disabled={commentDraft().trim() === ""}
                                      onPress={() => {
                                        const text = commentDraft().trim();
                                        if (!text) return;
                                        commentDraft.set("");
                                        void rightPane.addPatchComment(
                                          detail.patch.id,
                                          firstFile,
                                          1,
                                          text,
                                        );
                                      }}
                                    >
                                      <Text>{t("patch.addComment")}</Text>
                                    </Button>
                                  </View>
                                </View>
                              </View>
                            </CardContent>
                          </Card>
                        );
                      }}
                    </If>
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
                        key={(iss: WorkflowIssue) => `${iss.code}-${iss.detail}`}
                      >
                        {(issue: WorkflowIssue) => (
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
                    <Each of={compareNodes()} key={(n: RunNode) => n.id}>
                      {(node: RunNode) => (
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
                    <Each of={discussNodes()} key={(n: RunNode) => n.id}>
                      {(node: RunNode) => (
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
