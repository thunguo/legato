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
  Patch,
  ReviewComment,
  RunNode,
  WorkflowIssue,
} from "../generated/protocol.ts";
import { t } from "../i18n/index.ts";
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
            </Scroll>
          </Tabs>
        </View>
      </View>
    </If>
  );
}
