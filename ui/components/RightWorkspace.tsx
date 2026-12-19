import { Markdown, Scroll, signal, Text, View } from "nsh";
import {
  Badge,
  Button,
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  Checkbox,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyTitle,
  Input,
  Popover,
  Select,
  Separator,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  Textarea,
} from "nsh-longbridge";
import { fontSize, fontWeight, MARKDOWN_OPTIONS, palette, radius, space } from "../design.ts";
import type {
  DiffFile,
  DiffHunk,
  ExternalEditor,
  FilePatchPick,
  ForgeKind,
  GitFileEntry,
  GitWorktreeEntry,
  NodeKind,
  Patch,
  ReviewComment,
  RunNode,
  WorkflowIssue,
  WorkflowNode,
  WorkflowTemplate,
} from "../generated/protocol.ts";
import { t } from "../i18n/index.ts";
import {
  appendDagNode,
  computeDagLayers,
  removeDagNode,
} from "../stores/dagLogic.ts";
import {
  collectAllHunkIds,
  setFilePatchPick,
  toggleFileHunks,
  toggleHunkSelection,
} from "../stores/fuseLogic.ts";
import {
  type RightPaneTab,
  useComposer,
  useConnection,
  useRightPane,
  useThreads,
} from "../stores/index.tsx";

export function RightWorkspace() {
  const conn = useConnection();
  const rightPane = useRightPane();
  const threads = useThreads();
  const composer = useComposer();

  const verifyCmd = signal("cargo test --workspace");
  const commentDraft = signal("");
  const selectedHunkIds = signal<string[]>([]);
  const lastLoadedPatchId = signal<string | null>(null);

  // Light inline editor state (Cmd+S / Save button)
  const editingPath = signal<string | null>(null);
  const editingWorktree = signal<string | null>(null);
  const editingContent = signal("");

  // Per-file MixByFile candidate picks
  const filePicks = signal<FilePatchPick[]>([]);

  // Bidirectional DAG Canvas <-> YAML + Repo workflow save state
  const dagMode = signal<"canvas" | "yaml">("canvas");
  const repoSlug = signal("ci-review");

  // Minimal Git + gh/glab forge import state
  const commitDraft = signal("");
  const forgeKind = signal<ForgeKind>("pr");
  const forgeNumber = signal("");

  const latestCompareRun = () => threads.runs().find((r) => r.shape === "compare") ?? null;
  const latestDiscussRun = () => threads.runs().find((r) => r.shape === "discuss") ?? null;

  const compareNodes = () => {
    const run = latestCompareRun();
    return run ? threads.nodes().filter((n) => n.run_id === run.id) : [];
  };

  const comparePatches = () => {
    const run = latestCompareRun();
    return run ? threads.patches().filter((p) => p.run_id === run.id) : [];
  };

  const discussNodes = () => {
    const run = latestDiscussRun();
    return run ? threads.nodes().filter((n) => n.run_id === run.id) : [];
  };

  const activePatch = () => {
    const detail = rightPane.activePatchDetail();
    if (detail && lastLoadedPatchId() !== detail.patch.id) {
      lastLoadedPatchId.set(detail.patch.id);
      selectedHunkIds.set(collectAllHunkIds(detail.files));
    }
    return detail;
  };

  const uniqueCompareFiles = (): string[] => {
    const set = new Set<string>();
    for (const p of comparePatches()) {
      for (const f of p.files_changed) {
        set.add(f.path);
      }
    }
    return [...set].sort();
  };

  async function beginInlineEdit(relPath: string, worktreePath: string | null): Promise<void> {
    const content = await rightPane.readWorkspaceFile(relPath, worktreePath);
    if (content === null) return;
    editingPath.set(relPath);
    editingWorktree.set(worktreePath);
    editingContent.set(content);
  }

  async function saveInlineEdit(): Promise<void> {
    const relPath = editingPath();
    if (!relPath) return;
    const ok = await rightPane.writeWorkspaceFile(relPath, editingContent(), editingWorktree());
    if (ok) {
      editingPath.set(null);
    }
  }

  const editors: { id: ExternalEditor; label: string }[] = [
    { id: "cursor", label: "Cursor" },
    { id: "vscode", label: "VS Code" },
    { id: "zed", label: "Zed" },
    { id: "finder", label: "Finder" },
  ];

  return (
    <If when={rightPane.open()}>
      <View
        style={{
          width: 480,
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
                value === "discuss" ||
                value === "git"
              ) {
                rightPane.setTab(value as RightPaneTab);
                if (value === "dag") {
                  void rightPane.refreshWorkflowTemplates();
                  void rightPane.validateYaml(composer.workflowYaml());
                } else if (value === "git") {
                  void rightPane.refreshGitStatus();
                }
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
              <TabsTrigger value="git">
                <Text>{t("rightPane.tab.git")}</Text>
              </TabsTrigger>
            </TabsList>

            <Scroll style={{ maxHeight: 700, paddingTop: space.md }}>
              {/* Tab 1: PR-grade Patch & Verify with Hunk selection, Inline Edit, and IDE Jump */}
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

                    {/* Light inline file editor overlay */}
                    <If when={Boolean(editingPath())}>
                      <Card>
                        <CardHeader>
                          <CardTitle>
                            <Text>{editingPath() ?? ""}</Text>
                          </CardTitle>
                        </CardHeader>
                        <CardContent>
                          <View style={{ gap: space.sm }}>
                            <Textarea
                              value={editingContent()}
                              onChange={({ value }) => editingContent.set(value)}
                              accessibilityLabel={editingPath() ?? "file"}
                            />
                            <View style={{ flexDirection: "row", gap: space.xs }}>
                              <Button size="xs" onPress={() => void saveInlineEdit()}>
                                <Text>{t("patch.saveFile")}</Text>
                              </Button>
                              <Button
                                size="xs"
                                variant="outline"
                                onPress={() => editingPath.set(null)}
                              >
                                <Text>{t("patch.cancelEdit")}</Text>
                              </Button>
                            </View>
                          </View>
                        </CardContent>
                      </Card>
                    </If>

                    <If when={Boolean(activePatch())}>
                      {() => {
                        const detail = activePatch();
                        if (!detail) return null;
                        const totalHunks = collectAllHunkIds(detail.files).length;
                        const firstFile =
                          detail.files[0]?.path ??
                          detail.patch.files_changed[0]?.path ??
                          "README.md";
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
                                {/* Per-file + Per-Hunk Keep / Revert checklist */}
                                <View style={{ gap: space.sm }}>
                                  <Each of={detail.files} key={(f: DiffFile) => f.path}>
                                    {(file: DiffFile) => {
                                      const fileAllSelected = () =>
                                        file.hunks.every((h) =>
                                          selectedHunkIds().includes(h.hunk_id),
                                        );
                                      return (
                                        <View
                                          style={{
                                            padding: space.sm,
                                            borderRadius: radius.sm,
                                            borderWidth: 1,
                                            borderColor: palette().border,
                                            gap: space.xs,
                                          }}
                                        >
                                          <View
                                            style={{
                                              flexDirection: "row",
                                              alignItems: "center",
                                              justifyContent: "space-between",
                                              gap: space.xs,
                                            }}
                                          >
                                            <Checkbox
                                              checked={fileAllSelected()}
                                              onChange={() =>
                                                selectedHunkIds.set(
                                                  toggleFileHunks(selectedHunkIds(), file),
                                                )
                                              }
                                            >
                                              <Text>{`${file.path} (+${file.additions} -${file.deletions})`}</Text>
                                            </Checkbox>

                                            <View style={{ flexDirection: "row", gap: space.xs }}>
                                              <Button
                                                size="xs"
                                                variant="ghost"
                                                onPress={() =>
                                                  void beginInlineEdit(
                                                    file.path,
                                                    detail.patch.worktree_path,
                                                  )
                                                }
                                              >
                                                <Text>{t("patch.inlineEdit")}</Text>
                                              </Button>

                                              <Popover
                                                placement="bottom"
                                                align="end"
                                                trigger={
                                                  <Button size="xs" variant="ghost">
                                                    <Text>{t("patch.openInIde")}</Text>
                                                  </Button>
                                                }
                                              >
                                                <View style={{ width: 140, gap: space.xs }}>
                                                  {editors.map((ed) => (
                                                    <Button
                                                      size="xs"
                                                      variant="ghost"
                                                      onPress={() =>
                                                        void rightPane.openInExternalEditor(
                                                          ed.id,
                                                          file.path,
                                                          detail.patch.worktree_path,
                                                          file.hunks[0]?.new_start,
                                                        )
                                                      }
                                                    >
                                                      <Text>{ed.label}</Text>
                                                    </Button>
                                                  ))}
                                                </View>
                                              </Popover>
                                            </View>
                                          </View>

                                          {/* Individual Hunks */}
                                          <Each of={file.hunks} key={(h: DiffHunk) => h.hunk_id}>
                                            {(hunk: DiffHunk) => (
                                              <View
                                                style={{
                                                  padding: space.xs,
                                                  borderRadius: radius.sm,
                                                  backgroundColor: palette().muted,
                                                  gap: space.xs,
                                                }}
                                              >
                                                <Checkbox
                                                  checked={selectedHunkIds().includes(hunk.hunk_id)}
                                                  onChange={() =>
                                                    selectedHunkIds.set(
                                                      toggleHunkSelection(
                                                        selectedHunkIds(),
                                                        hunk.hunk_id,
                                                      ),
                                                    )
                                                  }
                                                >
                                                  <Text>{hunk.header}</Text>
                                                </Checkbox>
                                                <Markdown
                                                  content={`\`\`\`diff\n${hunk.lines.slice(0, 24).join("\n")}\n\`\`\``}
                                                  links={MARKDOWN_OPTIONS.links}
                                                  images={MARKDOWN_OPTIONS.images}
                                                />
                                              </View>
                                            )}
                                          </Each>
                                        </View>
                                      );
                                    }}
                                  </Each>
                                </View>

                                {/* Verify + Apply Selected Hunks + Apply All + Revert */}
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

                                  <View style={{ flexDirection: "row", gap: space.xs, flexWrap: "wrap" }}>
                                    <If when={totalHunks > 0}>
                                      <Button
                                        size="xs"
                                        disabled={selectedHunkIds().length === 0}
                                        onPress={() =>
                                          void rightPane.applyPatchHunks(
                                            detail.patch.id,
                                            selectedHunkIds(),
                                          )
                                        }
                                      >
                                        <Text>
                                          {t("patch.applySelectedHunks", {
                                            selected: selectedHunkIds().length,
                                            total: totalHunks,
                                          })}
                                        </Text>
                                      </Button>
                                    </If>

                                    <Button
                                      size="xs"
                                      variant="secondary"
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

              {/* Tab 2: Declarative Bidirectional DAG Canvas <-> YAML + Repo Workflows */}
              <TabsContent value="dag">
                <View style={{ gap: space.md }}>
                  {/* Template & Repo Workflow selector */}
                  <View style={{ gap: space.xs }}>
                    <Text
                      style={{
                        fontSize: fontSize.xs,
                        fontWeight: fontWeight.semibold,
                        color: palette()["muted-foreground"],
                      }}
                    >
                      {t("dag.templates")}
                    </Text>
                    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.xs }}>
                      <Each
                        of={rightPane.workflowTemplates()}
                        key={(tpl: WorkflowTemplate) => tpl.id}
                      >
                        {(tpl: WorkflowTemplate) => (
                          <Button
                            size="xs"
                            variant={tpl.source === "repo" ? "secondary" : "outline"}
                            onPress={() => {
                              composer.setWorkflowYaml(tpl.yaml_source);
                              void rightPane.validateYaml(tpl.yaml_source);
                            }}
                          >
                            <Text>{tpl.name}</Text>
                          </Button>
                        )}
                      </Each>
                    </View>
                  </View>

                  {/* Bidirectional View Toggle: Canvas <-> YAML */}
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: space.xs,
                    }}
                  >
                    <View style={{ flexDirection: "row", gap: space.xs }}>
                      <Button
                        size="xs"
                        variant={dagMode() === "canvas" ? "default" : "outline"}
                        onPress={() => {
                          dagMode.set("canvas");
                          void rightPane.validateYaml(composer.workflowYaml());
                        }}
                      >
                        <Text>{t("dag.canvasView")}</Text>
                      </Button>
                      <Button
                        size="xs"
                        variant={dagMode() === "yaml" ? "default" : "outline"}
                        onPress={() => dagMode.set("yaml")}
                      >
                        <Text>{t("dag.yamlView")}</Text>
                      </Button>
                    </View>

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

                  {/* Visual Canvas Layer Editor */}
                  <If when={dagMode() === "canvas"}>
                    <View style={{ gap: space.sm }}>
                      <View style={{ flexDirection: "row", gap: space.xs }}>
                        {(["agent", "command", "gate"] as NodeKind[]).map((kind) => (
                          <Button
                            size="xs"
                            variant="outline"
                            onPress={() => {
                              const current = rightPane.parsedWorkflow();
                              if (!current) {
                                void rightPane.validateYaml(composer.workflowYaml());
                                return;
                              }
                              const nextDef = appendDagNode(current, kind);
                              void rightPane.renderWorkflowYaml(nextDef);
                            }}
                          >
                            <Text>
                              {kind === "agent"
                                ? t("dag.addAgent")
                                : kind === "command"
                                  ? t("dag.addCommand")
                                  : t("dag.addGate")}
                            </Text>
                          </Button>
                        ))}
                      </View>

                      <If when={Boolean(rightPane.parsedWorkflow())}>
                        {() => {
                          const wf = rightPane.parsedWorkflow();
                          if (!wf) return null;
                          const layers = computeDagLayers(wf.nodes);
                          return (
                            <View style={{ gap: space.sm }}>
                              {layers.map((layer, idx) => (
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
                                    {t("dag.layer", { index: idx + 1 })}
                                  </Text>
                                  <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.xs }}>
                                    {layer.map((node: WorkflowNode) => (
                                      <View
                                        style={{
                                          flex: 1,
                                          minWidth: 160,
                                          padding: space.sm,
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
                                            gap: space.xs,
                                          }}
                                        >
                                          <Badge variant="outline">
                                            <Text>{node.kind}</Text>
                                          </Badge>
                                          <Button
                                            size="xs"
                                            variant="ghost"
                                            onPress={() => {
                                              const nextDef = removeDagNode(wf, node.id);
                                              void rightPane.renderWorkflowYaml(nextDef);
                                            }}
                                          >
                                            <Text>{t("dag.removeNode")}</Text>
                                          </Button>
                                        </View>
                                        <Text
                                          style={{
                                            fontSize: fontSize.sm,
                                            fontWeight: fontWeight.medium,
                                            color: palette().foreground,
                                          }}
                                        >
                                          {node.label ?? node.id}
                                        </Text>
                                        <If when={(node.deps?.length ?? 0) > 0}>
                                          <Text
                                            style={{
                                              fontSize: fontSize.xs,
                                              color: palette()["muted-foreground"],
                                            }}
                                          >
                                            {`deps: ${(node.deps ?? []).join(", ")}`}
                                          </Text>
                                        </If>
                                      </View>
                                    ))}
                                  </View>
                                </View>
                              ))}
                            </View>
                          );
                        }}
                      </If>
                    </View>
                  </If>

                  {/* YAML Source Editor */}
                  <If when={dagMode() === "yaml"}>
                    <View style={{ gap: space.sm }}>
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

                      <Button
                        size="xs"
                        variant="outline"
                        onPress={() => void rightPane.validateYaml(composer.workflowYaml())}
                      >
                        <Text>{t("rightPane.yamlValidate")}</Text>
                      </Button>
                    </View>
                  </If>

                  {/* Save directly into `.legato/workflows/<slug>.yaml` */}
                  <View style={{ flexDirection: "row", gap: space.xs }}>
                    <View style={{ flex: 1 }}>
                      <Input
                        size="xs"
                        value={repoSlug()}
                        onChange={({ value }) => repoSlug.set(value)}
                        placeholder="ci-review"
                        accessibilityLabel={t("dag.saveRepo")}
                      />
                    </View>
                    <Button
                      size="xs"
                      variant="secondary"
                      onPress={() =>
                        void rightPane.saveRepoWorkflow(repoSlug(), composer.workflowYaml())
                      }
                    >
                      <Text>{t("dag.saveRepo")}</Text>
                    </Button>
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

              {/* Tab 3: Flagship Compare & Fuse (Adopt / MixByFile / 3rd-Agent Synthesize) */}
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
                    {/* Quick Compare -> Cross-Discuss & 3rd-Agent Synthesize bar */}
                    <If when={Boolean(latestCompareRun())}>
                      <View style={{ flexDirection: "row", gap: space.xs, flexWrap: "wrap" }}>
                        <Button
                          size="xs"
                          variant="secondary"
                          onPress={() => {
                            const run = latestCompareRun();
                            if (run) void composer.startCrossDiscuss(run.id);
                          }}
                        >
                          <Text>{t("timeline.enterDiscuss")}</Text>
                        </Button>
                        <Button
                          size="xs"
                          variant="outline"
                          onPress={() => {
                            const run = latestCompareRun();
                            const synth = conn.agents().find(
                              (a) => a.availability === "ready" || a.availability === "mock",
                            );
                            if (run && synth) {
                              void composer.fuseRun({
                                sourceRunId: run.id,
                                strategy: "agent_synthesize",
                                synthesizer: {
                                  agent_id: synth.id,
                                  model: synth.default_model ?? undefined,
                                },
                              });
                            }
                          }}
                        >
                          <Text>{t("fuse.agentSynthesize")}</Text>
                        </Button>
                      </View>
                    </If>

                    {/* Mix by File fusion builder when candidate patches exist */}
                    <If when={uniqueCompareFiles().length > 0}>
                      <Card>
                        <CardHeader>
                          <CardTitle>
                            <Text>{t("fuse.mixByFile")}</Text>
                          </CardTitle>
                        </CardHeader>
                        <CardContent>
                          <View style={{ gap: space.sm }}>
                            <Each of={uniqueCompareFiles()} key={(fp: string) => fp}>
                              {(filePath: string) => {
                                const matchingPatches = comparePatches().filter((p) =>
                                  p.files_changed.some((f) => f.path === filePath),
                                );
                                const picked =
                                  filePicks().find((pk) => pk.file_path === filePath)?.patch_id ??
                                  matchingPatches[0]?.id ??
                                  "";
                                return (
                                  <View
                                    style={{
                                      flexDirection: "row",
                                      alignItems: "center",
                                      justifyContent: "space-between",
                                      gap: space.sm,
                                    }}
                                  >
                                    <Text
                                      style={{
                                        flex: 1,
                                        fontSize: fontSize.xs,
                                        color: palette().foreground,
                                      }}
                                    >
                                      {filePath}
                                    </Text>
                                    <View style={{ width: 180 }}>
                                      <Select
                                        size="xs"
                                        items={matchingPatches.map((p) => ({
                                          value: p.id,
                                          title: p.title,
                                        }))}
                                        value={picked}
                                        onChange={({ value }) => {
                                          if (value) {
                                            filePicks.set(
                                              setFilePatchPick(filePicks(), filePath, value),
                                            );
                                          }
                                        }}
                                        accessibilityLabel={filePath}
                                      />
                                    </View>
                                  </View>
                                );
                              }}
                            </Each>

                            <Button
                              size="xs"
                              onPress={() => {
                                const run = latestCompareRun();
                                if (!run) return;
                                const resolvedPicks: FilePatchPick[] = uniqueCompareFiles()
                                  .map((fp) => {
                                    const explicit = filePicks().find((pk) => pk.file_path === fp);
                                    if (explicit) return explicit;
                                    const fallback = comparePatches().find((p) =>
                                      p.files_changed.some((f) => f.path === fp),
                                    );
                                    return fallback
                                      ? { file_path: fp, patch_id: fallback.id }
                                      : null;
                                  })
                                  .filter((item): item is FilePatchPick => item !== null);
                                void composer.fuseRun({
                                  sourceRunId: run.id,
                                  strategy: "mix_by_file",
                                  filePicks: resolvedPicks,
                                });
                              }}
                            >
                              <Text>{t("fuse.applyMix")}</Text>
                            </Button>
                          </View>
                        </CardContent>
                      </Card>
                    </If>

                    {/* Individual candidate cards with 1-click Adopt */}
                    <Each of={compareNodes()} key={(n: RunNode) => n.id}>
                      {(node: RunNode) => {
                        const candidatePatch = comparePatches().find(
                          (p) => p.node_id === node.id,
                        );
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
                                  <Text>{node.label}</Text>
                                </CardTitle>
                                <If when={Boolean(candidatePatch)}>
                                  <Button
                                    size="xs"
                                    onPress={() => {
                                      const run = latestCompareRun();
                                      if (run && candidatePatch) {
                                        void composer.fuseRun({
                                          sourceRunId: run.id,
                                          strategy: "adopt_candidate",
                                          adoptPatchId: candidatePatch.id,
                                          applyImmediately: true,
                                        });
                                      }
                                    }}
                                  >
                                    <Text>{t("fuse.adopt")}</Text>
                                  </Button>
                                </If>
                              </View>
                            </CardHeader>
                            <CardContent>
                              <Markdown
                                content={threads.streamingBuffers()[node.id] || node.output_md}
                                links={MARKDOWN_OPTIONS.links}
                                images={MARKDOWN_OPTIONS.images}
                              />
                            </CardContent>
                          </Card>
                        );
                      }}
                    </Each>
                  </View>
                </If>
              </TabsContent>

              {/* Tab 4: Discussion with 1-click Save as Decision */}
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
                    <If when={Boolean(latestDiscussRun())}>
                      <Button
                        size="xs"
                        variant="secondary"
                        onPress={() => {
                          const run = latestDiscussRun();
                          if (run) {
                            void composer.promoteRunToDecision(
                              run.id,
                              run.prompt.slice(0, 48),
                            );
                          }
                        }}
                      >
                        <Text>{t("fuse.promoteDecision")}</Text>
                      </Button>
                    </If>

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

              {/* Tab 5: Minimal Git & gh/glab Issue/PR Context */}
              <TabsContent value="git">
                <If
                  when={Boolean(rightPane.gitStatus()?.is_repo)}
                  else={
                    <Text
                      style={{
                        fontSize: fontSize.body,
                        color: palette()["muted-foreground"],
                      }}
                    >
                      {t("git.notRepo")}
                    </Text>
                  }
                >
                  {() => {
                    const st = rightPane.gitStatus();
                    if (!st) return null;
                    return (
                      <View style={{ gap: space.md }}>
                        <View
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            justifyContent: "space-between",
                          }}
                        >
                          <View style={{ flexDirection: "row", alignItems: "center", gap: space.xs }}>
                            <Badge variant="secondary">
                              <Text>{st.branch ?? "HEAD"}</Text>
                            </Badge>
                            <If when={Boolean(st.head_sha)}>
                              <Badge variant="outline">
                                <Text>{st.head_sha ?? ""}</Text>
                              </Badge>
                            </If>
                          </View>
                          <Button
                            size="xs"
                            variant="ghost"
                            onPress={() => void rightPane.refreshGitStatus()}
                          >
                            <Text>↻</Text>
                          </Button>
                        </View>

                        {/* Changed files with stage / unstage checkboxes */}
                        <View style={{ gap: space.xs }}>
                          <Text
                            style={{
                              fontSize: fontSize.xs,
                              fontWeight: fontWeight.semibold,
                              color: palette()["muted-foreground"],
                            }}
                          >
                            {t("git.changes")}
                          </Text>
                          <Each of={st.files} key={(f: GitFileEntry) => f.path}>
                            {(file: GitFileEntry) => (
                              <Checkbox
                                checked={file.staged}
                                onChange={({ checked }) =>
                                  void rightPane.toggleGitStage(file.path, checked)
                                }
                              >
                                <Text>{`${file.path} (${file.status})`}</Text>
                              </Checkbox>
                            )}
                          </Each>
                        </View>

                        {/* Silent Commit Message Generation (never pollutes chat) + Commit & Push */}
                        <View style={{ gap: space.xs }}>
                          <Button
                            size="xs"
                            variant="outline"
                            onPress={async () => {
                              const msg = await rightPane.generateCommitMessage();
                              if (msg) commitDraft.set(msg);
                            }}
                          >
                            <Text>{t("git.generateCommit")}</Text>
                          </Button>

                          <Input
                            size="xs"
                            value={commitDraft()}
                            onChange={({ value }) => commitDraft.set(value)}
                            placeholder={t("git.commitPlaceholder")}
                            accessibilityLabel={t("git.commit")}
                          />

                          <View style={{ flexDirection: "row", gap: space.xs }}>
                            <Button
                              size="xs"
                              disabled={commitDraft().trim() === ""}
                              onPress={async () => {
                                const ok = await rightPane.commitGit(commitDraft());
                                if (ok) commitDraft.set("");
                              }}
                            >
                              <Text>{t("git.commit")}</Text>
                            </Button>
                            <Button
                              size="xs"
                              variant="outline"
                              onPress={() => void rightPane.pushGit()}
                            >
                              <Text>{t("git.push")}</Text>
                            </Button>
                          </View>
                        </View>

                        <Separator />

                        {/* Active Worktrees */}
                        <If when={st.worktrees.length > 0}>
                          <View style={{ gap: space.xs }}>
                            <Text
                              style={{
                                fontSize: fontSize.xs,
                                fontWeight: fontWeight.semibold,
                                color: palette()["muted-foreground"],
                              }}
                            >
                              {t("git.worktrees")}
                            </Text>
                            <Each of={st.worktrees} key={(w: GitWorktreeEntry) => w.path}>
                              {(wt: GitWorktreeEntry) => (
                                <Badge variant={wt.is_main ? "secondary" : "outline"}>
                                  <Text>{`${wt.branch ?? "detached"} · ${wt.head ?? ""}`}</Text>
                                </Badge>
                              )}
                            </Each>
                          </View>
                        </If>

                        <Separator />

                        {/* Lightweight gh / glab Issue & PR Context Import */}
                        <View style={{ gap: space.xs }}>
                          <Text
                            style={{
                              fontSize: fontSize.xs,
                              fontWeight: fontWeight.semibold,
                              color: palette()["muted-foreground"],
                            }}
                          >
                            {t("git.fetchForge")}
                          </Text>
                          <View style={{ flexDirection: "row", gap: space.xs }}>
                            <View style={{ width: 96 }}>
                              <Select
                                size="xs"
                                items={[
                                  { value: "pr", title: "PR" },
                                  { value: "issue", title: "Issue" },
                                ]}
                                value={forgeKind()}
                                onChange={({ value }) => {
                                  if (value === "pr" || value === "issue") {
                                    forgeKind.set(value);
                                  }
                                }}
                                accessibilityLabel={t("git.fetchForge")}
                              />
                            </View>
                            <View style={{ flex: 1 }}>
                              <Input
                                size="xs"
                                value={forgeNumber()}
                                onChange={({ value }) => forgeNumber.set(value)}
                                placeholder={t("git.forgePlaceholder")}
                                accessibilityLabel={t("git.forgePlaceholder")}
                              />
                            </View>
                            <Button
                              size="xs"
                              variant="secondary"
                              disabled={forgeNumber().trim() === ""}
                              onPress={() => {
                                const num = forgeNumber().trim();
                                if (!num) return;
                                forgeNumber.set("");
                                void rightPane.importForgeContext(forgeKind(), num);
                              }}
                            >
                              <Text>{t("git.fetchForge")}</Text>
                            </Button>
                          </View>
                        </View>
                      </View>
                    );
                  }}
                </If>
              </TabsContent>
            </Scroll>
          </Tabs>
        </View>
      </View>
    </If>
  );
}
