# 实时文字与工具

[文档首页](../README.md) · [独立 Runtime](runtime.md)

Runtime 提供两个只读命令。它们只读取指定会话自己的轮次，不读取成员会话和工作流子会话。

意图摘要没有实现。桌面客户端也还没有调用这两个命令。下面是包装层和前端各自该怎么接。

```sh
legato-runtime live <会话ID> text [游标]
legato-runtime live <会话ID> tool
```

`text` 给意图包装层。`tool` 给前端。前端不读 `text`。

## text

包装层保存上次拿到的 `cursor`，下次作为游标传入。第一次传 `0`。

还没有助手文字时：

```json
{"changed":false,"session":25,"cursor":0,"closed":true}
```

游标已经追上当前段末尾时，`changed` 为 `false`。这时仍然带回 `closed`。一段后面开始了工具调用，或者这一轮不再是 `running` 或 `waiting`，`closed` 会变成 `true`。包装层可以据此做最后一次摘要。

```json
{"changed":false,"session":25,"turn":39,"segment":2,"cursor":1204,"closed":true}
```

有新文字时：

```json
{
  "changed": true,
  "reset": false,
  "boundary": "extend",
  "prior": "",
  "delta": "新增的文字",
  "session": 25,
  "turn": 39,
  "segment": 2,
  "cursor": 1204,
  "closed": false
}
```

| 字段 | 含义 |
| --- | --- |
| `boundary` | `extend` 是同一段在继续。`segment` 是工具把文字切开后，新的一段已经开始。`turn` 是换了一轮。 |
| `delta` | 从游标之后新增的文字。切段、换轮或 `reset` 时，它是当前这一段的全文。 |
| `prior` | 只在 `segment` 和 `turn` 时有值，是上一段末尾最多 400 个字符。 |
| `reset` | 游标对不上当前增量时为 `true`。包装层应丢弃缓冲区，把 `delta` 当作当前段全文，并忽略 `boundary`。 |
| `segment` | 当前这一段的序号，从 1 开始。工具切开文字并且后面又有新文字时才增加。 |
| `cursor` | 当前段最后一条 `delta` 的事件编号。 |
| `closed` | 这段不会再增长。 |

同一段里的增量直接接在包装层自己的缓冲区后面。热路径不会每次重传整段文字。

## tool

返回这个会话最近一次工具调用合并后的记录。同一次调用的开始、实时输出和结束共用 `key`，合成一条。没有 `key` 的记录只代表它自己。没有工具调用时只有 `session`。

```json
{
  "session": 25,
  "turn": 39,
  "id": 1201,
  "key": "item_1",
  "kind": "command",
  "status": "running",
  "ok": null,
  "label": "pnpm test",
  "via": "Codex 原生",
  "body": "",
  "tail": "最新输出",
  "rev": "1204:9f2a"
}
```

| 字段 | 含义 |
| --- | --- |
| `id` | 这次调用第一条事件的编号。后续更新不改变它。 |
| `kind` | `command`、`patch`、`diff` 或 `tool`。 |
| `status` | `running`、`completed`、`failed` 或 `unknown`。有 `ok` 时以 `ok` 为准。 |
| `body` | 结束时保存的结果。 |
| `tail` | 执行过程中原地更新的最新输出。 |
| `rev` | 最后事件编号加正文校验。`tail` 原地更新时事件编号不变，校验仍会变。 |

后来的「原生工具」不会盖掉已经记下的名称。这里返回的是 Legato 已经保存的记录，不是执行者的原始参数。命令结果和实时输出在写入事件时已经截断。

## 用 text 做实时意图

包装层自己保存一句当前意图。模型调用放在包装层里，不放进 Runtime。每次前端来取意图时，按这个顺序处理，并且立刻返回当前句子。

```rust
fn live_intent(state: &mut Intent, sid: i64) -> Value {
    let text = live_text(sid, state.seen);
    let closed = text["closed"].as_bool().unwrap_or(true);
    if text["changed"] != true && closed == state.closed {
        return state.view();
    }
    if text["reset"] == true || text["boundary"] != "extend" {
        state.buffer = text["delta"].as_str().unwrap_or("").to_string();
    } else {
        state.buffer.push_str(text["delta"].as_str().unwrap_or(""));
    }
    state.seen = text["cursor"].as_i64().unwrap_or(state.seen);
    state.closed = closed;
    state.turn = text["turn"].as_i64().unwrap_or(0);
    state.segment = text["segment"].as_i64().unwrap_or(0);

    // 只增加几个字时保持原句。
    // 切段、换轮、这段收束，或新文字已经形成完整一句时，才更新摘要。
    let worth = text["boundary"] != "extend" || state.closed;
    if !worth {
        return state.view();
    }
    if state.pending {
        state.dirty = true;
        return state.view();
    }
    state.pending = true;
    // 用 prior、当前缓冲区和上一句做摘要。这里不等待。
    // 完成后调用 settle。期间若 dirty 又变成 true，只对最新缓冲再做一次。
    state.view()
}

fn settle(state: &mut Intent, sentence: &str) {
    state.pending = false;
    if !sentence.is_empty() && sentence != state.sentence {
        state.sentence = sentence.to_string();
        state.rev += 1;
    }
    if state.dirty {
        state.dirty = false;
        state.pending = true;
        // 用当前最新缓冲再更新一次。
    }
}
```

返回给前端的快照：

```json
{
  "session": 25,
  "turn": 39,
  "segment": 2,
  "sentence": "正在把登录校验改成兼容旧客户端",
  "rev": 7,
  "pending": false
}
```

`rev` 只在句子变化时增加。摘要还在进行时 `pending` 为 `true`，句子仍是上一句。

## 前端

前端轮询两个东西。

- 工具调用直接执行 `live <会话ID> tool`。
- 意图读取包装层的快照，不读取 `text`。

`rev` 没变就不替换界面上的那一句。`pending` 为 `true` 时继续显示上一句。工具用 `key` 判断是不是同一次调用，用 `rev` 判断输出有没有变化。没有 `id` 就是当前没有工具调用。

```ts
type LiveTool = {
  session: number; turn?: number; id?: number; key?: string; rev?: string;
  kind?: string; status?: string; label?: string; via?: string; body?: string; tail?: string;
};
type Intent = {
  session: number; turn?: number; segment?: number;
  sentence: string; rev: number; pending: boolean;
};

const liveTool = signal<LiveTool>({session: 0});
const intent = signal<Intent>({session: 0, sentence: "", rev: 0, pending: false});

async function readLive(session: number) {
  const [tool, next] = await Promise.all([
    readTool(session),
    readIntent(session),
  ]);
  if (sid() !== session) return;
  if (tool.rev !== liveTool().rev || tool.key !== liveTool().key) liveTool.set(tool);
  if (next.rev !== intent().rev || next.pending !== intent().pending) intent.set(next);
}
```

```tsx
<If when={liveTool().id != null}>
  <Text>{liveTool().label}</Text>
  <Text>{liveTool().status === "running" ? liveTool().tail : liveTool().body}</Text>
</If>
<If when={intent().sentence !== ""}>
  <Text>{intent().sentence}</Text>
</If>
```

`readTool` 对应 `live <会话ID> tool`。`readIntent` 对应包装层，不对应 Runtime 里的命令。两者放在同一次刷新里。会话切换时先清空这两个值。
