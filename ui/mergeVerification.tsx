import { Scroll, Text, View, signal } from "nsh";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
  Button, Checkbox, Field, FieldContent, FieldDescription, FieldLabel, Switch,
} from "nsh-longbridge";
import { DiffView } from "nsh/base";
import type { AttentionItem, Patch, PatchGetDiffResult } from "./generated/protocol.ts";
import { codeMetrics, diffStyles } from "./design";
import { toggleHunkSelection } from "./stores/fuseLogic.ts";
import { nameOf, type Client } from "./client";
import { muted, row, text, theme } from "./common";
import { tr } from "./i18n/index.ts";
import { mergeDecision, type MergeChoice, type MergeFailure } from "./mergeLogic.ts";
import { v2ApplyPatch, v2ForceMerge, v2MergeSettings, v2PatchDiff, v2RepairMerge } from "./v2Bridge";

export const mergeTitle = () => tr("合入前验证未通过", "Merge verification failed");
const forceTitle = () => tr("仍要强制合入吗？", "Force merge despite the failed check?");
const forceLabel = () => tr("强制合入", "Force Merge");
const repairLabel = () => tr("AI 修复", "Repair with AI");
const cancelLabel = () => tr("取消", "Cancel");

// Parent keys this row by workspace, so an old response cannot flip another workspace's switch.
export function MergeVerificationSetting(p: { workspaceId: string }) {
  const workspaceId = p.workspaceId;
  const enabled = signal<boolean>();
  const busy = signal(false);
  const error = signal("");
  const label = () => tr("合入前验证更改", "Verify changes before merging");
  async function sync(next?: boolean) {
    if (busy()) return;
    busy.set(true);
    error.set("");
    try {
      const result = await v2MergeSettings(workspaceId, next);
      if (result.workspace_id !== workspaceId || typeof result.enabled !== "boolean") throw new Error();
      enabled.set(result.enabled);
    } catch {
      error.set(next === undefined
        ? tr("未能读取此工作区的验证设置。", "Couldn’t load verification settings for this workspace.")
        : tr("未能保存设置，已保留原值。", "Couldn’t save this setting. The previous value is still in use."));
    } finally {
      busy.set(false);
    }
  }
  queueMicrotask(() => void sync());
  return (
    <View style={{ paddingHorizontal: 14, paddingVertical: 12, borderTopWidth: 1, borderColor: theme().line }}>
      <Field orientation="horizontal" disabled={busy() || enabled() === undefined}>
        <FieldContent>
          <FieldLabel><Text>{label()}</Text></FieldLabel>
          <FieldDescription><Text>{tr(
            "合入并行分支、采纳对比方案或合并磁盘更改时，在临时工作树中运行项目检查，最长 30 秒。",
            "Run project checks for up to 30 seconds in a temporary worktree when joining branches, adopting a candidate or merging local changes.",
          )}</Text></FieldDescription>
        </FieldContent>
        <Switch size="md" testID="guardrails-merge-verify-switch" accessibilityLabel={label()}
          checked={enabled() ?? true} onChange={({ checked }) => void sync(checked)} />
      </Field>
      <If when={error()}>
        <View style={{ ...row, gap: 8 }}>
          <Text role="alert" style={{ ...text(12, 500, theme().warning), flex: 1 }}>{error()}</Text>
          <Button variant="ghost" size="sm" onPress={() => void sync()}>{tr("重新读取", "Reload")}</Button>
        </View>
      </If>
    </View>
  );
}

export function MergeLog(p: { id: string; log: string; workflow?: boolean }) {
  return (
    <View style={{ gap: 8 }}>
      <If when={p.workflow}>
        <Text style={{ ...muted(13), lineHeight: 19 }}>{tr(
          "共享工作树未更改。AI 会在独立工作树中尝试修复一次，重新验证通过后才会合入。",
          "The shared worktree is unchanged. AI can try one isolated repair. The workflow will check it again before merging.",
        )}</Text>
      </If>
      <Scroll testID={p.id} style={{ maxHeight: 156, backgroundColor: theme().fill }} contentStyle={{ padding: 10 }}>
        <View selectable><Text style={{ ...text(12), fontFamily: "Menlo", lineHeight: 18 }}>
          {p.log.trim() || tr("验证命令没有输出。", "The check produced no output.")}
        </Text></View>
      </Scroll>
    </View>
  );
}

export function MergeGateActions(p: {
  id: string; item: AttentionItem; busy: boolean;
  decide: (action: "allow" | "answer" | "deny", ids: string[]) => void;
}) {
  const available = (choice: MergeChoice) => Boolean(mergeDecision(p.item, choice));
  function decide(choice: MergeChoice) {
    const decision = mergeDecision(p.item, choice);
    if (decision && !p.busy) p.decide(decision.action, decision.selected_option_ids);
  }
  return (
    <View style={{ ...row, gap: 8, flexWrap: "wrap" }}>
      <If when={available("ai_repair")}>
        <Button size="sm" testID={p.id + "-repair"} disabled={p.busy} onPress={() => decide("ai_repair")}>
          {repairLabel()}
        </Button>
      </If>
      <If when={available("force_merge")}>
        <Each of={[p.item.id + ":" + p.item.version]} key={key => key}>
          {() => (
            <AlertDialog trigger={
              <Button size="sm" variant="outline" testID={p.id + "-force"} disabled={p.busy}>{forceLabel()}…</Button>
            }>
              <AlertDialogContent>
                <AlertDialogHeader>
                  <AlertDialogTitle>{forceTitle()}</AlertDialogTitle>
                  <AlertDialogDescription>{tr(
                    "所有并行分支都将写入共享工作树。后续步骤可能会使用未通过验证的代码。",
                    "All branches will merge into the shared worktree. Later steps may run on code that failed verification.",
                  )}</AlertDialogDescription>
                </AlertDialogHeader>
                <AlertDialogFooter>
                  <AlertDialogCancel testID={p.id + "-back"}>{cancelLabel()}</AlertDialogCancel>
                  <AlertDialogAction testID={p.id + "-confirm"} variant="destructive" disabled={p.busy}
                    onPress={() => decide("force_merge")}>{forceLabel()}</AlertDialogAction>
                </AlertDialogFooter>
              </AlertDialogContent>
            </AlertDialog>
          )}
        </Each>
      </If>
      <If when={available("cancel")}>
        <Button size="sm" variant="ghost" testID={p.id + "-cancel"} disabled={p.busy} onPress={() => decide("cancel")}>
          {tr("取消合入", "Cancel Merge")}
        </Button>
      </If>
    </View>
  );
}

export function PatchMergeRecovery(p: { c: Client; failure: MergeFailure }) {
  const { c, failure } = p;
  const confirm = signal(false);
  const busy = signal(false);
  const error = signal("");
  const done = signal("");
  const agent = c.target();
  const selection = {
    agent_id: agent, model: c.config().model || undefined, reasoning_effort: c.config().effort || undefined,
    native_permission: c.nativePermissionFor(agent, "worktree"), smart_risk_assist: c.smartRiskAssistFor(agent, "worktree"),
  };
  function close() {
    if (busy()) return;
    if (confirm()) confirm.set(false);
    else c.mergeFailure.set(undefined);
  }
  async function recover(force: boolean) {
    if (busy() || done() || force !== confirm() || c.mergeFailure()?.token !== failure.token) return;
    busy.set(true);
    error.set("");
    try {
      if (force) {
        await v2ForceMerge(failure);
        done.set(tr("已强制合入工作区。", "Changes merged into the workspace."));
        void c.loadRepoBrief();
      } else {
        await v2RepairMerge(failure, selection);
        done.set(tr("已启动独立修复任务。完成后，请在会话差异中审查补丁。", "An isolated repair has started. Review the resulting patch in Session Diffs."));
      }
      void c.refresh(true);
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      error.set(tr("操作失败。请检查补丁后重试。", "Check the patch and try again.") + " " + message.replaceAll(failure.token, "…"));
    } finally {
      confirm.set(false);
      busy.set(false);
    }
  }
  return (
    <AlertDialog open closeOnEscape={!busy()} onOpenChange={({ open }) => { if (!open) close(); }}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{done() ? tr("合入处理结果", "Merge Result") : confirm() ? forceTitle() : mergeTitle()}</AlertDialogTitle>
          <AlertDialogDescription>{done() || (confirm()
            ? tr("未通过验证的更改将直接写入主工作区，可能导致构建或测试失败。", "The changes will be written to the main workspace. Builds or tests may fail.")
            : tr(`工作区未更改。AI 修复会将补丁和日志交给 ${nameOf(agent)}，在独立工作树中生成补丁，供你审查。`,
              `The workspace is unchanged. AI repair sends the patch and log to ${nameOf(agent)} to prepare an isolated fix for review.`))}</AlertDialogDescription>
        </AlertDialogHeader>
        <If when={!done()}>
          <Text style={muted(12)}>{failure.hunk_ids
            ? tr(`已选 ${failure.hunk_ids.length} 个代码片段`, `${failure.hunk_ids.length} selected hunks`)
            : failure.adopt_candidate ? tr("采纳对比方案", "Adopt candidate") : tr("完整补丁", "Full patch")} · {failure.patch_id}</Text>
          <MergeLog id="merge-patch-log" log={failure.log} />
          <If when={error()}><Text role="alert" style={text(12, 500, theme().danger)}>{error()}</Text></If>
        </If>
        <AlertDialogFooter>
          <AlertDialogCancel testID="merge-patch-cancel" disabled={busy()}>{done() ? tr("完成", "Done") : cancelLabel()}</AlertDialogCancel>
          <If when={!done() && !confirm()}>
            <Button testID="merge-patch-force" variant="outline" disabled={busy()} onPress={() => confirm.set(true)}>{forceLabel()}…</Button>
            <Button testID="merge-patch-repair" loading={busy()} onPress={() => void recover(false)}>{repairLabel()}</Button>
          </If>
          <If when={confirm()}>
            <Button testID="merge-patch-confirm" variant="destructive" loading={busy()} onPress={() => void recover(true)}>{forceLabel()}</Button>
          </If>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

// Scope the action to the actual preview, independently of the session review checklist.
export function SessionPatchPreview(p: { c: Client; patch: Patch; split: boolean }) {
  const patch = p.patch;
  const detail = signal<PatchGetDiffResult>();
  const selected = signal<string[]>([]);
  const busy = signal(false);
  const error = signal("");
  const applied = signal(false);
  async function load() {
    error.set("");
    try {
      const result = await v2PatchDiff(patch.id);
      if (result.patch.id !== patch.id || result.patch.diff_blob_hash !== patch.diff_blob_hash) throw new Error();
      applied.set(result.patch.apply_status === "applied");
      detail.set(result);
    } catch {
      error.set(tr("未能加载补丁，请刷新后重试。", "Couldn’t load this patch. Refresh and try again."));
    }
  }
  void load();
  async function apply() {
    if (!detail() || applied() || busy()) return;
    const hunkIds = selected().length ? [...selected()] : undefined;
    busy.set(true);
    try {
      await v2ApplyPatch(patch.id, hunkIds);
      applied.set(true);
      void p.c.loadRepoBrief();
      void p.c.refresh(true);
    } catch (e) {
      p.c.handleMergeError(e, { patchId: patch.id, hunkIds });
    } finally {
      busy.set(false);
    }
  }
  return (
    <If when={detail()} else={
      <View style={{ flex: 1, padding: 12, gap: 8 }}>
        <Text style={muted(13)}>{error() || tr("正在读取补丁…", "Loading patch…")}</Text>
        <If when={error()}><Button variant="outline" onPress={() => void load()}>{tr("重试", "Retry")}</Button></If>
      </View>
    }>
      {data => (
        <View style={{ flex: 1, minHeight: 0 }}>
          <DiffView {...codeMetrics} styles={diffStyles()} testID="patch" patch={data().diff_text}
            layout={p.split ? "split" : "unified"} lineNumbers softWrap style={{ flex: 1 }} />
          <If when={!applied() && data().diff_text.trim()} else={
            <Text style={{ ...muted(12), padding: 12 }}>{applied() ? tr("已合入工作区", "Merged into workspace") : tr("补丁为空", "Empty patch")}</Text>
          }>
            <View style={{ gap: 8, padding: 12, borderTopWidth: 1, borderColor: theme().line }}>
              <Scroll style={{ maxHeight: 96 }} contentStyle={{ gap: 6 }}>
                <Each of={data().files.flatMap(f => f.hunks)} key={h => h.hunk_id}>
                  {h => (
                    <Checkbox size="md" checked={selected().includes(h().hunk_id)} disabled={busy()} testID={"merge-hunk-" + h().hunk_id}
                      accessibilityLabel={`${h().file_path} ${h().header}`}
                      onChange={() => selected.update(ids => toggleHunkSelection(ids, h().hunk_id))}>
                      <Text style={{ ...muted(12), numberOfLines: 1, flex: 1 }}>{h().file_path} · {h().header}</Text>
                    </Checkbox>
                  )}
                </Each>
              </Scroll>
              <Button size="sm" testID="merge-apply-patch" loading={busy()} onPress={() => void apply()}>
                {selected().length
                  ? tr(`合入所选 ${selected().length} 个代码片段`, `Apply ${selected().length} Selected Hunks`)
                  : tr(`合入完整补丁（${data().files.length} 个文件）`, `Apply Entire Patch (${data().files.length} files)`)}
              </Button>
            </View>
          </If>
        </View>
      )}
    </If>
  );
}
