import { Scroll, signal, Text, View } from "nsh";
import {
  Badge,
  Button,
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  Empty,
  EmptyHeader,
  EmptyTitle,
  Field,
  FieldGroup,
  FieldLabel,
  Input,
  Select,
  Tabs,
  TabsList,
  TabsTrigger,
  Textarea,
} from "nsh-longbridge";
import { fontSize, palette, radius, space } from "../design.ts";
import type { RuleCategory, RuleMemory, RuleScope } from "../generated/protocol.ts";
import { type MessageKey, t } from "../i18n/index.ts";
import { useThreads, useWorkspace } from "../stores/index.tsx";

function categoryKey(cat: RuleCategory): MessageKey {
  return `rules.category.${cat}` as MessageKey;
}

/**
 * Unified 3-layer Rules & Memory manager (`global` | `project` | `thread`).
 * Coexists transparently with repo `AGENTS.md` / `CLAUDE.md` via Live Context Spine.
 */
export function RulesView() {
  const ws = useWorkspace();
  const threads = useThreads();

  const activeScope = signal<RuleScope>("global");
  const category = signal<RuleCategory>("instruction");
  const titleDraft = signal("");
  const contentDraft = signal("");

  const scopedRules = (): RuleMemory[] =>
    ws.rules().filter((r: RuleMemory) => r.scope === activeScope());

  const currentScopeId = (): string | undefined => {
    if (activeScope() === "project") return ws.projects()[0]?.id ?? ws.activeWorkspaceId() ?? undefined;
    if (activeScope() === "thread") return threads.activeThreadId() ?? undefined;
    return undefined;
  };

  async function handleSave(): Promise<void> {
    const title = titleDraft().trim();
    const contentMd = contentDraft().trim();
    if (!title || !contentMd) return;
    await ws.upsertRule({
      scope: activeScope(),
      scopeId: currentScopeId(),
      category: category(),
      title,
      contentMd,
      pinned: true,
    });
    titleDraft.set("");
    contentDraft.set("");
  }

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
          paddingBottom: space.xxl,
        }}
      >
        <Text
          style={{
            fontSize: fontSize.body,
            color: palette()["muted-foreground"],
          }}
        >
          {t("rules.subtitle")}
        </Text>

        <Tabs
          value={activeScope()}
          onChange={({ value }) => {
            if (value === "global" || value === "project" || value === "thread") {
              activeScope.set(value);
            }
          }}
        >
          <TabsList accessibilityLabel={t("rules.title")}>
            <TabsTrigger value="global">
              <Text>{t("rules.scope.global")}</Text>
            </TabsTrigger>
            <TabsTrigger value="project">
              <Text>{t("rules.scope.project")}</Text>
            </TabsTrigger>
            <TabsTrigger value="thread">
              <Text>{t("rules.scope.thread")}</Text>
            </TabsTrigger>
          </TabsList>
        </Tabs>

        {/* Add new rule card */}
        <Card>
          <CardHeader>
            <CardTitle>
              <Text>{t("rules.addRule")}</Text>
            </CardTitle>
          </CardHeader>
          <CardContent>
            <FieldGroup>
              <Field>
                <FieldLabel>
                  <Text>{t("rules.category.instruction")}</Text>
                </FieldLabel>
                <Select
                  size="sm"
                  items={[
                    { value: "instruction", title: t("rules.category.instruction") },
                    { value: "preference", title: t("rules.category.preference") },
                    { value: "decision", title: t("rules.category.decision") },
                    { value: "fact", title: t("rules.category.fact") },
                  ]}
                  value={category()}
                  onChange={({ value }) => {
                    if (
                      value === "instruction" ||
                      value === "preference" ||
                      value === "decision" ||
                      value === "fact"
                    ) {
                      category.set(value);
                    }
                  }}
                  accessibilityLabel={t("rules.title")}
                />
              </Field>

              <Field>
                <Input
                  size="sm"
                  value={titleDraft()}
                  onChange={({ value }) => titleDraft.set(value)}
                  placeholder={t("rules.titlePlaceholder")}
                  accessibilityLabel={t("rules.titlePlaceholder")}
                />
              </Field>

              <Field>
                <Textarea
                  value={contentDraft()}
                  onChange={({ value }) => contentDraft.set(value)}
                  placeholder={t("rules.contentPlaceholder")}
                  accessibilityLabel={t("rules.contentPlaceholder")}
                />
              </Field>

              <Button
                size="sm"
                disabled={titleDraft().trim() === "" || contentDraft().trim() === ""}
                onPress={() => void handleSave()}
              >
                <Text>{t("rules.addRule")}</Text>
              </Button>
            </FieldGroup>
          </CardContent>
        </Card>

        {/* Rules list for active scope */}
        <If
          when={scopedRules().length > 0}
          else={
            <Empty>
              <EmptyHeader>
                <EmptyTitle>
                  <Text>{t("rules.empty")}</Text>
                </EmptyTitle>
              </EmptyHeader>
            </Empty>
          }
        >
          <View style={{ gap: space.sm }}>
            <Each of={scopedRules()} key={(r: RuleMemory) => r.id}>
              {(rule: RuleMemory) => (
                <View
                  style={{
                    padding: space.md,
                    borderRadius: radius.md,
                    borderWidth: 1,
                    borderColor: palette().border,
                    backgroundColor: palette().card,
                    gap: space.xs,
                  }}
                >
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: space.sm,
                    }}
                  >
                    <View style={{ flexDirection: "row", alignItems: "center", gap: space.xs }}>
                      <Badge variant="secondary">
                        <Text>{t(categoryKey(rule.category))}</Text>
                      </Badge>
                      <Text
                        style={{
                          fontSize: fontSize.body,
                          color: palette().foreground,
                        }}
                      >
                        {rule.title}
                      </Text>
                    </View>
                    <Button
                      size="xs"
                      variant="ghost"
                      onPress={() => void ws.deleteRule(rule.id)}
                    >
                      <Text>{t("rules.delete")}</Text>
                    </Button>
                  </View>
                  <Text
                    style={{
                      fontSize: fontSize.sm,
                      color: palette()["muted-foreground"],
                    }}
                  >
                    {rule.content_md}
                  </Text>
                </View>
              )}
            </Each>
          </View>
        </If>
      </View>
    </Scroll>
  );
}
