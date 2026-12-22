import { cleanup, computed, signal, Text, View } from "nsh";
import { Button, Field, FieldError, FieldLabel, NumberInput } from "nsh-longbridge";
import { muted, row, text, theme } from "./common";
import type { ConcurrencyLimits, ResourceGuardSnapshot } from "./generated/protocol.ts";
import { tr } from "./i18n/index.ts";
import { SectionEyebrow } from "./surfaces";
import { onV2ResourceUpdate, v2ResourceStatus, v2SetConcurrencyLimits } from "./v2Bridge";

const maxLimit = 0xffff_ffff;
const validLimit = (n: number | null): n is number =>
  n !== null && Number.isInteger(n) && n >= 1 && n <= maxLimit;

export function ConcurrencySettings() {
  const current = signal<ResourceGuardSnapshot>();
  const loading = signal(true);
  const saving = signal(false);
  const outcome = signal<"saved" | "failed">();
  // Resource updates include frequent RSS changes. Keep edits until the user saves them.
  const edits = signal<Partial<Record<keyof ConcurrencyLimits, number | null>>>({});
  const value = (key: keyof ConcurrencyLimits) => {
    const draft = edits()[key];
    return draft === undefined ? current()?.[key] ?? null : draft;
  };
  const global = () => value("global_limit");
  const workspace = () => value("workspace_limit");
  const tooHigh = computed(() => {
    const local = workspace(), total = global();
    return validLimit(local) && validLimit(total) && local > total;
  });
  const changed = () => global() !== current()?.global_limit || workspace() !== current()?.workspace_limit;
  const globalLabel = () => tr("全局并发上限", "Global limit");
  const workspaceLabel = () => tr("每个工作区的并发上限", "Limit per workspace");
  const numberError = () => tr("请输入 1 到 4294967295 之间的整数。", "Enter a whole number from 1 to 4294967295.");

  function edit(key: keyof ConcurrencyLimits, n: number | null) {
    outcome.set(undefined);
    edits.set({ ...edits(), [key]: n === current()?.[key] ? undefined : n });
  }

  async function load() {
    loading.set(true);
    try {
      current.set(await v2ResourceStatus());
    } catch {
      // A concurrent push may already have supplied the limits.
    } finally {
      loading.set(false);
    }
  }

  async function save() {
    const global_limit = global(), workspace_limit = workspace();
    if (saving() || !changed() || !validLimit(global_limit) || !validLimit(workspace_limit) || workspace_limit > global_limit) return;
    saving.set(true);
    outcome.set(undefined);
    try {
      current.set(await v2SetConcurrencyLimits({ global_limit, workspace_limit }));
      edits.set({});
      outcome.set("saved");
    } catch {
      outcome.set("failed");
    } finally {
      saving.set(false);
    }
  }

  cleanup(onV2ResourceUpdate(snapshot => current.set(snapshot)));
  queueMicrotask(() => void load());
  return (
    <View testID="concurrency-settings" style={{ gap: 8 }}>
      <SectionEyebrow title={tr("并发任务数", "Concurrent runs")} />
      <If when={current()} else={
        <View style={{ ...row, gap: 10, alignItems: "center" }}>
          <Text style={muted(12)}>{loading()
            ? tr("正在读取并发上限…", "Loading limits…")
            : tr("未能读取并发上限。", "Couldn’t load concurrency limits.")}</Text>
          <If when={!loading()}>
            <Button size="sm" variant="outline" testID="concurrency-retry" onPress={() => void load()}>
              {tr("重试", "Retry")}
            </Button>
          </If>
        </View>
      }>
        <Text style={{ ...muted(12), lineHeight: 17 }}>{tr(
          "保存后立即生效。超过上限的新任务将排队，运行中的任务不受影响。",
          "Limits apply as soon as you save. Extra runs queue until a slot opens. Active runs continue.",
        )}</Text>
        <View style={{ ...row, alignItems: "flex-start", flexWrap: "wrap", gap: 12 }}>
          <Field disabled={saving()} invalid={!validLimit(global())} style={{ flex: 1, minWidth: 156 }}>
            <FieldLabel><Text>{globalLabel()}</Text></FieldLabel>
            <NumberInput size="md" testID="concurrency-global" accessibilityLabel={globalLabel()} controlsRight
              min={1} max={maxLimit} value={global()} onChange={({ value }) => edit("global_limit", value)} />
            <FieldError>{validLimit(global()) ? null : numberError()}</FieldError>
          </Field>
          <Field disabled={saving()} invalid={!validLimit(workspace()) || tooHigh()} style={{ flex: 1, minWidth: 156 }}>
            <FieldLabel><Text>{workspaceLabel()}</Text></FieldLabel>
            <NumberInput size="md" testID="concurrency-workspace" accessibilityLabel={workspaceLabel()} controlsRight
              min={1} max={maxLimit} value={workspace()} onChange={({ value }) => edit("workspace_limit", value)} />
            <FieldError>{tooHigh()
              ? tr("工作区上限不能超过全局上限。", "Use the global limit or less.")
              : validLimit(workspace()) ? null : numberError()}</FieldError>
          </Field>
        </View>
        <View style={{ ...row, alignItems: "center", gap: 12 }}>
          <View style={{ flex: 1 }}>
            <If when={outcome() === "failed"} else={
              <Text style={muted(12)}>{outcome() === "saved"
                ? tr("并发上限已保存。", "Concurrency limits saved.")
                : tr(`全局运行中 ${current()!.global_running} / ${current()!.global_limit}`, `${current()!.global_running} of ${current()!.global_limit} runs active globally`)}</Text>
            }>
              <Text style={text(12, 500, theme().danger)}>{tr("未能保存并发上限，请重试。", "Couldn’t save limits. Try again.")}</Text>
            </If>
          </View>
          <Button size="sm" variant="outline" testID="concurrency-save" loading={saving()}
            disabled={saving() || !changed() || !validLimit(global()) || !validLimit(workspace()) || tooHigh()}
            onPress={() => void save()}>
            {tr("保存并发上限", "Save Limits")}
          </Button>
        </View>
      </If>
    </View>
  );
}
