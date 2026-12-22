import { Scroll, Text, View, signal } from "nsh";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "nsh-longbridge";
import type { Client } from "./client";
import { muted, row, text, theme as t } from "./common";
import type { ExternalSideEffect, ThreadRollbackParams, ThreadRollbackResult } from "./generated/protocol.ts";
import { errorMessage, tr } from "./i18n/index.ts";
import { DaemonRpcError } from "./transport/daemon.ts";
import {
  v2RunUuidForTurn,
  v2SessionNumForThread,
  v2ThreadRollback,
  v2ThreadRollbackPreview,
  v2ThreadUuidForSession,
} from "./v2Bridge";

function rollbackError(error: unknown) {
  if (error instanceof DaemonRpcError) return errorMessage(error.rpcError.code);
  return error instanceof Error ? error.message : errorMessage("INTERNAL_ERROR");
}

function effectStatus(status: ExternalSideEffect["status"]) {
  if (status === "completed") return tr("已完成", "Completed");
  if (status === "failed") return tr("失败", "Failed");
  return tr("结果未确认", "Outcome uncertain");
}

function ExternalActions(p: { items: ExternalSideEffect[] }) {
  return (
    <View style={{ gap: 8 }}>
      <Text style={text(13, 600, t().ink)}>
        {tr("Legato 无法自动撤回外部操作", "Legato can’t automatically undo external actions.")}
      </Text>
      <If when={p.items.length > 0} else={
        <Text testID="rollback-empty" style={muted(13)}>
          {tr("Legato 未记录到相关外部操作。", "Legato recorded no related external actions.")}
        </Text>
      }>
        <Scroll style={{ maxHeight: 192 }} contentStyle={{ gap: 8 }}>
          <Each of={p.items} key={(item) => item.idempotency_key}>{(item) => (
            <View selectable style={{ ...row, alignItems: "flex-start", gap: 12 }}>
              <Text style={{ ...text(13, 400, t().ink), flex: 1 }}>
                {item().summary || item().op}
              </Text>
              <Text style={text(12, 500, item().status === "completed" ? t().muted : t().warning)}>
                {effectStatus(item().status)}
              </Text>
            </View>
          )}</Each>
        </Scroll>
      </If>
      <If when={p.items.some((e) => e.status === "pending" || e.status === "unknown")}>
        <Text style={muted(12)}>
          {tr("再次执行前，请到外部服务核对未确认的操作。", "Check uncertain actions in the external service before repeating them.")}
        </Text>
      </If>
    </View>
  );
}

// A rollback can remove its own turn or switch threads. Keep the receipt at window scope.
export function RollbackDialog(p: { c: Client; request: ThreadRollbackParams }) {
  const { c, request } = p;
  const { thread_id, target_run_id, mode } = request;
  const fork = mode === "fork_thread";
  const codeOnly = mode === "code_only_keep_memory";
  const phase = signal<"loading" | "ready" | "previewError" | "applying" | "failed" | "done">("loading");
  const items = signal<ExternalSideEffect[]>([]);
  const result = signal<ThreadRollbackResult | null>(null);
  const error = signal("");
  const current = () => c.rollbackRequest() === request;
  const validTarget = () => c.page() === "chat" && v2ThreadUuidForSession(c.sid()) === thread_id &&
    c.current()?.turns.some((turn) => turn.state === "done" &&
      (turn.handoff?.runUuid || v2RunUuidForTurn(turn.turn)) === target_run_id);

  async function preview() {
    try {
      const data = await v2ThreadRollbackPreview(request);
      if (!current()) return;
      if (data.thread_id !== thread_id || data.target_run_id !== target_run_id || data.mode !== mode ||
          !Array.isArray(data.irreversible_side_effects)) {
        throw new Error(tr("预览与所选操作不符。", "The preview doesn’t match your selection."));
      }
      items.set(data.irreversible_side_effects);
      phase.set("ready");
    } catch (e) {
      if (!current()) return;
      error.set(rollbackError(e));
      phase.set("previewError");
    }
  }
  const visible = signal(false);
  queueMicrotask(() => {
    if (!current()) return;
    visible.set(true);
    void preview();
  });

  async function confirm() {
    if (!current() || !validTarget() || phase() !== "ready") return;
    phase.set("applying");
    try {
      const res = await v2ThreadRollback(thread_id, target_run_id, mode);
      if (!current()) return;
      result.set(res);
      items.set(res.irreversible_side_effects);
      phase.set("done");
      c.flowRevision.update((n) => n + 1);
      if (fork && res.forked_thread_id && v2ThreadUuidForSession(c.sid()) === thread_id) {
        c.switchTo(v2SessionNumForThread(res.forked_thread_id));
      } else {
        c.refresh(true);
      }
    } catch (e) {
      if (!current()) return;
      error.set(rollbackError(e));
      phase.set("failed");
    }
  }

  const title = () => {
    if (phase() === "failed") return tr("执行结果未确认", "Result Unconfirmed");
    if (phase() === "done") {
      if (fork) return tr("已创建分支会话", "Thread Forked");
      return codeOnly ? tr("已回滚代码，保留对话", "Code Rolled Back, Chat Kept") : tr("已回滚代码与对话", "Code and Chat Rolled Back");
    }
    if (fork) return tr("从这一轮创建分支会话？", "Fork a Thread From This Turn?");
    return codeOnly ? tr("只回滚代码？", "Roll Back Code Only?") : tr("回滚代码与对话？", "Roll Back Code and Chat?");
  };
  const description = () => {
    if (phase() === "failed") return tr("重新操作前，请先核对会话和工作区文件。", "Check the thread and workspace files before trying again.");
    const res = result();
    if (res) {
      if (fork) return tr("原会话和工作区文件保持不变。", "The original thread and workspace files are unchanged.");
      return tr(`已恢复 ${res.restored_files} 个文件，移除 ${res.removed_files} 个文件。`,
        `Restored ${res.restored_files} ${res.restored_files === 1 ? "file" : "files"} and removed ${res.removed_files}.`);
    }
    if (fork) return tr("将在新会话中继续，原会话和工作区文件保持不变。", "Continue in a new thread. The original thread and workspace files will stay unchanged.");
    return codeOnly
      ? tr("如有快照，将恢复这一轮开始前的文件。保留对话并记录本次教训。", "Restore files from the snapshot before this turn, if available. Keep the chat and record a lesson.")
      : tr("如有快照，将恢复这一轮开始前的文件。这一轮及后续对话将被删除。", "Restore files from the snapshot before this turn, if available. Delete this turn and all later messages.");
  };

  return (
    <AlertDialog open={visible()} closeOnEscape={phase() !== "applying"} onOpenChange={({ open, reason }) => {
      if (!open && reason === "cancel" && phase() !== "applying" && current()) c.rollbackRequest.set(null);
    }}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{title()}</AlertDialogTitle>
          <AlertDialogDescription>{description()}</AlertDialogDescription>
        </AlertDialogHeader>
        <If when={phase() === "loading"}>
          <Text style={muted(13)}>{tr("正在核对外部操作…", "Checking external actions…")}</Text>
        </If>
        <If when={phase() === "failed" || phase() === "previewError"}>
          <View role="alert" style={{ gap: 4 }}>
            <If when={phase() === "previewError"}>
              <Text style={text(13, 500, t().warning)}>
                {tr("无法加载预览，尚未执行操作。", "Couldn’t load the preview. No action was taken.")}
              </Text>
            </If>
            <Scroll style={{ maxHeight: 96 }}><Text style={muted(12)}>{error()}</Text></Scroll>
          </View>
        </If>
        <If when={phase() === "ready" || phase() === "applying" || phase() === "done"}>
          <ExternalActions items={items()}/>
        </If>
        <If when={phase() === "ready" && !validTarget()}>
          <Text style={text(13, 500, t().warning)}>{tr("所选轮次已变化，请关闭后重新选择。", "This turn changed. Close and select it again.")}</Text>
        </If>
        <AlertDialogFooter>
          <If when={phase() === "done" || phase() === "failed"} else={
            <AlertDialogCancel testID="rollback-cancel" disabled={phase() === "applying"}>{tr("取消", "Cancel")}</AlertDialogCancel>
          }>
            <AlertDialogCancel testID="rollback-done" variant="default">{tr("完成", "Done")}</AlertDialogCancel>
          </If>
          <If when={phase() === "previewError"}>
            <AlertDialogAction testID="rollback-retry" onPress={() => {
              if (!current() || phase() !== "previewError") return;
              phase.set("loading");
              void preview();
            }}>
              {tr("重新预览", "Retry Preview")}
            </AlertDialogAction>
          </If>
          <If when={phase() === "ready" || phase() === "applying"}>
            <AlertDialogAction testID="rollback-confirm" variant={fork ? "default" : "destructive"}
              loading={phase() === "applying"} disabled={!validTarget()} onPress={() => void confirm()}>
              {fork ? tr("创建分支", "Fork Thread") : tr("回滚", "Roll Back")}
            </AlertDialogAction>
          </If>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
