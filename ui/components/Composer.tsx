import { signal, Text, View } from "nsh";
import {
  Badge,
  Button,
  Checkbox,
  Input,
  Popover,
  PopoverDescription,
  PopoverHeader,
  PopoverTitle,
  Select,
  Separator,
  Textarea,
  ToggleGroup,
  ToggleGroupItem,
} from "nsh-longbridge";
import { fontSize, fontWeight, palette, radius, space } from "../design.ts";
import type { AgentInfo, EntityReference } from "../generated/protocol.ts";
import { t } from "../i18n/index.ts";
import { useComposer, useConnection, useWorkspace } from "../stores/index.tsx";

/**
 * Unified Legato v2 Composer:
 * - Click-first Agent, Model & Reasoning Effort picker inside a native Popover
 * - Safe `@` file picker Popover inserting explicit removable Entity Chips
 *   (NEVER converts raw `#include`, `$PATH`, `@types/node`, or emails)
 * - 1 agent -> Single; 2–4 agents -> automatic [Compare | Discuss] switch
 * - Plain Enter submits cleanly via `Textarea submitBehavior="submit"`
 */
export function Composer() {
  const conn = useConnection();
  const ws = useWorkspace();
  const composer = useComposer();

  const pickerOpen = signal(false);
  const attachOpen = signal(false);
  const fileQuery = signal("");
  const fileCandidates = signal<string[]>([]);

  const selectedIds = () => new Set(composer.selectedAgents().map((s) => s.agent_id));

  const pickerButtonLabel = () => {
    const selected = composer.selectedAgents();
    if (selected.length === 1) {
      const info = conn.agents().find((a: AgentInfo) => a.id === selected[0].agent_id);
      return info?.display_name ?? selected[0].agent_id;
    }
    return t("composer.agentsSelected", { count: selected.length });
  };

  const shapeLabel = () => {
    const shape = composer.shape();
    if (shape === "single") return t("composer.shape.single");
    if (shape === "compare") return t("composer.shape.compare");
    if (shape === "discuss") return t("composer.shape.discuss");
    return t("composer.shape.dag");
  };

  async function refreshFileCandidates(query: string): Promise<void> {
    fileQuery.set(query);
    const items = await ws.listFiles(query);
    fileCandidates.set(items);
  }

  return (
    <View
      style={{
        paddingHorizontal: space.lg,
        paddingTop: space.sm,
        paddingBottom: space.lg,
        backgroundColor: palette().background,
        borderTopWidth: 1,
        borderColor: palette().border,
        gap: space.sm,
      }}
    >
      {/* Explicit removable @ entity chips (never auto-chipified from raw code) */}
      <If when={composer.references().length > 0}>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: space.xs }}>
          <Each
            of={composer.references()}
            key={(ref: EntityReference) => `${ref.kind}:${ref.id}`}
          >
            {(ref: EntityReference) => (
              <Button
                size="xs"
                variant="secondary"
                onPress={() => composer.removeReference(ref.kind, ref.id)}
                accessibilityLabel={`${t("composer.removeRef")} ${ref.label}`}
              >
                <Text>{`@${ref.label} ×`}</Text>
              </Button>
            )}
          </Each>
        </View>
      </If>

      {/* Top control bar */}
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          flexWrap: "wrap",
          gap: space.sm,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm, flexWrap: "wrap" }}>
          {/* Click-first Agent + Model + Reasoning Effort Popover */}
          <Popover
            placement="top"
            align="start"
            open={pickerOpen()}
            onOpenChange={({ open }) => pickerOpen.set(open)}
            trigger={
              <Button size="sm" variant="outline">
                <Text>{pickerButtonLabel()}</Text>
              </Button>
            }
          >
            <View style={{ width: 340, gap: space.sm }}>
              <PopoverHeader>
                <PopoverTitle>
                  <Text>{t("composer.pickerTitle")}</Text>
                </PopoverTitle>
                <PopoverDescription>
                  <Text>{t("composer.pickerDesc")}</Text>
                </PopoverDescription>
              </PopoverHeader>

              <Separator />

              <View style={{ gap: space.xs }}>
                <Each of={conn.agents()} key={(a: AgentInfo) => a.id}>
                  {(agent: AgentInfo) => {
                    const checked = () => selectedIds().has(agent.id);
                    const currentSelection = () =>
                      composer.selectedAgents().find((s) => s.agent_id === agent.id);
                    return (
                      <View
                        style={{
                          padding: space.sm,
                          borderRadius: radius.sm,
                          backgroundColor: checked() ? palette().accent : "transparent",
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
                          <Checkbox
                            checked={checked()}
                            onChange={() => composer.toggleAgent(agent)}
                          >
                            <Text>{agent.display_name}</Text>
                          </Checkbox>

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
                                : agent.availability === "needs_auth"
                                  ? t("composer.needsAuthBadge")
                                  : agent.availability === "mock"
                                    ? t("composer.demoBadge")
                                    : t("composer.missingBadge")}
                            </Text>
                          </Badge>
                        </View>

                        <If when={checked() && (agent.models.length > 1 || agent.reasoning_efforts.length > 1)}>
                          <View style={{ flexDirection: "row", gap: space.xs }}>
                            <If when={agent.models.length > 1}>
                              <View style={{ flex: 1 }}>
                                <Select
                                  size="xs"
                                  items={agent.models.map((m: string) => ({ value: m, title: m }))}
                                  value={currentSelection()?.model ?? agent.default_model ?? ""}
                                  onChange={({ value }) => {
                                    if (value) composer.setAgentModel(agent.id, value);
                                  }}
                                  accessibilityLabel={`${agent.display_name} ${t("composer.model")}`}
                                />
                              </View>
                            </If>

                            <If when={agent.reasoning_efforts.length > 1}>
                              <View style={{ width: 96 }}>
                                <Select
                                  size="xs"
                                  items={agent.reasoning_efforts.map((r: string) => ({
                                    value: r,
                                    title: r,
                                  }))}
                                  value={currentSelection()?.reasoning_effort ?? "medium"}
                                  onChange={({ value }) => {
                                    if (value) composer.setAgentReasoningEffort(agent.id, value);
                                  }}
                                  accessibilityLabel={`${agent.display_name} ${t("composer.reasoning")}`}
                                />
                              </View>
                            </If>
                          </View>
                        </If>
                      </View>
                    );
                  }}
                </Each>
              </View>
            </View>
          </Popover>

          {/* Safe @ File Reference Picker (respects .gitignore & allows .github/**) */}
          <Popover
            placement="top"
            align="start"
            open={attachOpen()}
            onOpenChange={({ open }) => {
              attachOpen.set(open);
              if (open) void refreshFileCandidates(fileQuery());
            }}
            trigger={
              <Button size="xs" variant="ghost">
                <Text>{`+ ${t("composer.attachFile")}`}</Text>
              </Button>
            }
          >
            <View style={{ width: 320, gap: space.sm }}>
              <Input
                size="sm"
                value={fileQuery()}
                onChange={({ value }) => void refreshFileCandidates(value)}
                placeholder="@ .github/workflows/ci.yml"
                accessibilityLabel={t("composer.attachFile")}
              />
              <View style={{ gap: space.xs, maxHeight: 220 }}>
                <Each of={fileCandidates().slice(0, 10)} key={(p: string) => p}>
                  {(filePath: string) => (
                    <Button
                      size="xs"
                      variant="ghost"
                      onPress={() => {
                        composer.addReference({
                          kind: "file",
                          id: filePath,
                          label: filePath,
                        });
                        attachOpen.set(false);
                      }}
                    >
                      <Text>{filePath}</Text>
                    </Button>
                  )}
                </Each>
              </View>
            </View>
          </Popover>

          {/* Automatic 2–4 agent Compare / Discuss toggle */}
          <If when={!composer.dagEnabled() && composer.selectedAgents().length >= 2}>
            <ToggleGroup
              size="xs"
              variant="outline"
              value={[composer.multiMode()]}
              onChange={({ value }) => {
                const picked = value[0];
                if (picked === "compare" || picked === "discuss") {
                  composer.setMultiMode(picked);
                }
              }}
              accessibilityLabel={shapeLabel()}
            >
              <ToggleGroupItem value="compare" accessibilityLabel={t("composer.shape.compare")}>
                <Text>{t("composer.shape.compare")}</Text>
              </ToggleGroupItem>
              <ToggleGroupItem value="discuss" accessibilityLabel={t("composer.shape.discuss")}>
                <Text>{t("composer.shape.discuss")}</Text>
              </ToggleGroupItem>
            </ToggleGroup>
          </If>

          <Button
            size="xs"
            variant={composer.dagEnabled() ? "default" : "ghost"}
            onPress={() => composer.setDagEnabled(!composer.dagEnabled())}
          >
            <Text>{t("composer.workflowToggle")}</Text>
          </Button>
        </View>

        <Badge variant="secondary">
          <Text>{shapeLabel()}</Text>
        </Badge>
      </View>

      {/* Safe multi-line prompt input + Send button */}
      <View style={{ flexDirection: "row", alignItems: "flex-end", gap: space.sm }}>
        <View style={{ flex: 1 }}>
          <Textarea
            submitBehavior="submit"
            value={composer.text()}
            onChange={({ value }) => composer.setText(value)}
            onSubmit={() => void composer.submit()}
            placeholder={t("composer.placeholder")}
            accessibilityLabel={t("composer.placeholder")}
          />
        </View>

        <Button
          disabled={composer.submitting() || (!composer.dagEnabled() && composer.text().trim() === "")}
          onPress={() => void composer.submit()}
        >
          <Text
            style={{
              fontSize: fontSize.body,
              fontWeight: fontWeight.medium,
            }}
          >
            {composer.submitting() ? t("composer.sending") : t("composer.send")}
          </Text>
        </Button>
      </View>
    </View>
  );
}
