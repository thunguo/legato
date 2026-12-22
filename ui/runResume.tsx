import { computed, signal, Text, View } from "nsh";
import { Button } from "nsh-longbridge";
import type { Client } from "./client";
import { muted, row, text, theme as t } from "./common";
import { tr } from "./i18n/index.ts";
import { v2CheckInterruption, v2LatestRun } from "./v2Bridge";

export function RunResumeAction(p: { c: Client; runId: string; threadId: string; epoch?: number; inbox?: boolean }) {
  const run = computed(() => {
    p.c.flowRevision();
    return v2LatestRun(p.runId);
  });
  const request = () => p.c.resumeRequests()[p.runId];
  const checkFailed = signal(false);
  async function check() {
    try {
      await v2CheckInterruption(p.threadId, p.runId);
    } catch {
      checkFailed.set(true);
    }
  }
  // The detail is keyed by notice id. Avoid fetching every thread in the inbox.
  if (p.inbox && !v2LatestRun(p.runId)) void check();
  const available = () => run()?.status === "interrupted" && run()?.shape !== "discuss" &&
    run()?.thread_id === p.threadId && (p.epoch == null || run()?.run_epoch === p.epoch);
  const error = () => request()?.epoch === run()?.run_epoch ? request()?.error : undefined;
  const label = () => request()?.pending ? tr("正在续跑…", "Resuming…") : tr("一键续跑", "Resume Run");
  return (
    <View style={{ gap: 6 }}>
      <If when={!run() && p.inbox}>
        <If when={checkFailed()} else={<Text style={muted(12)}>{tr("正在检查任务状态…", "Checking run status…")}</Text>}>
          <View style={{ ...row, gap: 8, flexWrap: "wrap" }}>
            <Text style={text(12, 400, t().danger)}>{tr("无法检查任务状态。", "Couldn’t check run status.")}</Text>
            <Button variant="outline" size="sm" testID={"resume-check-" + p.runId} onPress={() => {
              checkFailed.set(false);
              void check();
            }}>
              {tr("重试", "Retry")}
            </Button>
          </View>
        </If>
      </If>
      <If when={available()}>
        <View style={{ ...row, gap: 12, flexWrap: "wrap" }}>
          <Text style={{ ...text(13, 500, p.inbox ? t().copy : t().warning), flexShrink: 1 }}>
            {p.inbox ? tr("从上次保存的进度继续。", "Continue from the last checkpoint.") : tr("任务已中断", "Run interrupted")}
          </Text>
          <Button
            size="sm"
            testID={(p.inbox ? "attention-resume-" : "turn-resume-") + p.runId}
            accessibilityLabel={label()}
            disabled={!!request()?.pending}
            loading={!!request()?.pending}
            onPress={() => {
              const current = run();
              if (available() && current) void p.c.resumeRun(p.runId, current.run_epoch, !!p.inbox);
            }}
          >
            {label()}
          </Button>
        </View>
        <If when={error()}>
          <Text testID={"resume-error-" + p.runId} style={text(12, 400, t().danger)}>
            {tr(`无法续跑。${error()}`, `Couldn’t resume the run. ${error()}`)}
          </Text>
        </If>
      </If>
    </View>
  );
}
