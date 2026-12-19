import { signal, Text, View } from "nsh";
import {
  Badge,
  Button,
  Checkbox,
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
import { t } from "../i18n/index.ts";
import { useComposer, useConnection } from "../stores/index.tsx";

/**
 * Unified Legato v2 Composer:
 * - Click-first Agent & Model picker inside a native Popover (zero hover-only traps)
 * - 1 agent -> Single; 2–4 agents -> automatic [Compare | Discuss] switch
 * - Optional [Workflow] toggle for declarative 3-node-kind DAG runs
 * - Plain Enter submits cleanly via `Textarea submitBehavior="submit"` without regex hijacking
 */
export function Composer() {
  const conn = useConnection();
  const composer = useComposer();
  const pickerOpen = signal(false);

  const selectedIds = () => new Set(composer.selectedAgents().map((s) => s.agent_id));

  const pickerButtonLabel = () => {
    const selected = composer.selectedAgents();
    if (selected.length === 1) {
      const info = conn.agents().find((a) => a.id === selected[0].agent_id);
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
      {/* Top control bar: Click-first Agent/Model Picker + Auto Multi-Agent Shape + Workflow */}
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
            <View style={{ width: 320, gap: space.sm }}>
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
                <Each of={conn.agents()} key={(a) => a.id}>
                  {(agent) => {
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
                                : agent.availability === "mock"
                                  ? t("composer.demoBadge")
                                  : t("composer.missingBadge")}
                            </Text>
                          </Badge>
                        </View>

                        <If when={checked() && agent.models.length > 1}>
                          <Select
                            size="xs"
                            items={agent.models.map((m) => ({ value: m, title: m }))}
                            value={currentSelection()?.model ?? agent.default_model ?? ""}
                            onChange={({ value }) => {
                              if (value) composer.setAgentModel(agent.id, value);
                            }}
                            accessibilityLabel={`${agent.display_name} ${t("composer.model")}`}
                          />
                        </If>
                      </View>
                    );
                  }}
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
