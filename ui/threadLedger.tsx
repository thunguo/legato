import { Text, View, computed, effect, signal } from "nsh";
import type { Client } from "./client";
import { muted, text, theme as t } from "./common";
import type { ThreadLedger } from "./generated/protocol.ts";
import { tr } from "./i18n/index.ts";
import { v2LatestLedgerForThread, v2ThreadLedgerGet } from "./v2Bridge";

// Multiple inbox entries and the selected detail often belong to the same thread.
const pending = new Map<string, Promise<unknown>>();

export function ThreadLedgerSummary(p: {
  c: Client;
  threadId?: string;
  id: string;
  compact?: boolean;
}) {
  const thread = computed(() => p.threadId);
  const loaded = signal(0);
  effect(() => {
    const id = thread();
    if (!id || v2LatestLedgerForThread(id)) return;
    let request = pending.get(id);
    if (!request) {
      request = v2ThreadLedgerGet(id).finally(() => pending.delete(id));
      pending.set(id, request);
    }
    void request.then(() => loaded.update((v) => v + 1)).catch(() => {});
  });
  const ledger = computed(() => {
    p.c.flowRevision();
    loaded();
    const id = thread();
    return id ? v2LatestLedgerForThread(id) : undefined;
  });
  return <LedgerDetails ledger={ledger()} id={p.id} compact={p.compact} />;
}

export function LedgerDetails(p: { ledger?: ThreadLedger; id: string; compact?: boolean }) {
  const reason = computed(() => blockerText(p.ledger?.blocked_reason?.trim() || ""));
  const criteria = computed(() => (p.ledger?.acceptance_criteria ?? []).map((s) => s.trim()).filter(Boolean));
  const blocked = () => tr("阻塞原因", "Blocked");
  const acceptance = () => tr("验收标准", "Acceptance criteria");
  return (
    <If when={reason() || criteria().length}>
      <View testID={p.id} style={{ gap: p.compact ? 2 : 8, minWidth: 0 }}>
        <If when={reason()}>
          <Text
            testID={p.id + "-blocked"}
            tooltip={p.compact ? reason() : undefined}
            style={{ ...text(p.compact ? 12 : 13, 500, t().warning), numberOfLines: p.compact ? 1 : undefined }}
          >
            {`${blocked()} · ${reason()}`}
          </Text>
        </If>
        <If when={criteria().length}>
          <If when={p.compact} else={
            <View testID={p.id + "-criteria"} style={{ gap: 3 }}>
              <Text style={muted(12, 550)}>{acceptance()}</Text>
              <Each of={criteria()} key="index">
                {(criterion, index) => (
                  <Text style={{ ...text(13, 400, t().copy), lineHeight: 19 }}>
                    {`${index() + 1}. ${criterion()}`}
                  </Text>
                )}
              </Each>
            </View>
          }>
            <Text
              testID={p.id + "-criteria"}
              tooltip={criteria().join("\n")}
              style={{ ...text(12, 400, t().copy), numberOfLines: 1 }}
            >
              {`${acceptance()} (${criteria().length}) · ${criteria()[0]}`}
            </Text>
          </If>
        </If>
      </View>
    </If>
  );
}

// Only translate messages emitted by the daemon. Goal verdicts are free-form text.
function blockerText(reason: string): string {
  switch (reason) {
    case "Goal needs review": return tr("目标需要复核", reason);
    case "Waiting for approval": return tr("等待审批", reason);
    case "Execution interrupted, awaiting resume": return tr("执行中断，等待续跑", reason);
    case "Waiting for cooldown": return tr("等待冷却结束", reason);
    case "Run failed": return tr("任务失败", reason);
  }
  const queue = /^Waiting for concurrency slot \(position (\d+), limit (\d+)\)$/.exec(reason);
  if (queue) return tr(`排队第 ${queue[1]} 位，并发上限 ${queue[2]}`, reason);
  const cooldown = /^Waiting for cooldown until (.+ UTC)$/.exec(reason);
  if (cooldown) return tr(`冷却至 ${cooldown[1]}`, reason);
  const failure = /^Run failed \((.+)\)$/.exec(reason);
  return failure ? tr(`任务失败（${failure[1]}）`, reason) : reason;
}
