# 实时白板和渲染测试

在「白板」底部选择 Codex 并发送问题，即可为本轮单 Agent 任务开启绘图。在「对话」里发起的任务默认关闭绘图，执行中可以切换到白板开启。白板和对话共享输入框与草稿。切回对话后，已开启的绘图会在后台继续，仍会消耗模型额度。

「绘图」菜单可单独选择模型与推理强度，默认跟随主模型并使用低推理强度。排队消息保存发送时的选择。执行中补充说明会更新当前画面，新一轮提问则使用独立画板。历史画面由服务端按轮保存，重连或查看历史不会为已结束的任务重新生成画面。

主 Agent 负责执行任务。绘图 Agent 使用独立的 Codex App Server 进程和临时会话，可读取用户问题、上一轮回答摘要、公开进度、计划、动作标题和经过过滤的工具结果。选择不同模型时，这些信息也会发送给绘图模型。绘图进程通过动态工具 `legato_board_update` 更新当轮画面，使用 `get_tool_detail` 按调用 ID 查询本轮缓存的结果。工具详情只在内存保留，无法重放。进度、耗时、审批和最终执行状态由 Legato 维护。绘图失败时保留已有画面，文字回复仍可在对话中查看。点击图中的建议只填入输入框。

同一轮的两次常规绘图默认至少间隔 1 秒启动。前一次绘图尚未结束时，新进展合并到下一次处理。第一次有有效信息时即可绘图，任务结束时可以立即整理最终画面。可在 Legato 数据目录（`LEGATO_HOME`，默认 `~/.legato-v2`）的 `run-board.json` 中写入 `{"cooldown_secs": 10}` 并重启服务。有效范围为 1 至 86400 秒。

## 本地渲染测试

从会话顶部进入「渲染测试」。页面只加载本地示例，使用独立的 WebView。退出该 Tab 后，编辑内容随页面一起销毁。示例中的「建议」只填入本地预览框，不发送消息。

选中「性能排查 → 定位瓶颈」，打开右上角的 JSON 面板，在「本步增量」中用下面的内容替换编辑框文字，点击「应用修改」。

```json
{"components":{"goal":{"data":{"value":60}}}}
```

目标会从 50 倍变成 60 倍。再用下面的增量把目标放到最上面，原先的文字、数值和关系图都会沿用。

```json
{
  "layout": {
    "column": [
      {"panel":"goal"},
      {"panel":{"column":["heading","topics"]}},
      {"panel":"flow"}
    ]
  }
}
```

「完整画面」展示合并后的 JSON。应用完整画面会替换当前场景。选择「还原示例」恢复当前阶段，切换阶段也会回到内置数据。左右方向键切换阶段，编辑时不拦截方向键。

## 渲染器约定

- `protocol.ts` 定义校验与合并。初始画面包含 `layout` 和 `components`，增量可省略其一。布局整体替换，数据按组件 ID 浅合并，数组整体替换。组件暂时离开布局后仍可重新引用。同一 ID 在画面中只能出现一次，增量更新时不得改变类型。
- `row` 和 `column` 组织横排与竖排，`panel` 让一个区域共享背景，`ratio` 为同一行各项提供相对宽度。窄窗口会自动换行。组件可以直接使用 ID，也可以嵌入容器。
- `components.ts` 与 `plots.ts` 实现 text、topics、checklist、metric、progress、chart、graph、callout、suggestions。chart 支持 bar、line、pie、ring。graph 按节点和边排版，环路或空间不足时显示节点及关系清单。
- `artwork.ts` 允许 html 组件在 `data.body` 中使用受限 HTML、内联样式和内联 SVG。绘图区域整块替换，不能加载脚本、外部资源或应用控件。可通过 `data.alt` 补充文字说明。
- `engine.ts` 的 `createBoard` 负责加载、增量更新、快照跳转、尺寸变化与动画。`lab.ts` 单独处理演示、字幕和编辑器。`examples.ts` 保存六个案例的各个阶段，切换案例时重置组件身份。示例中的执行状态和数值均为模拟数据。

## 验证

`npm test` 会校验协议、示例、回放与页面打包。设置环境变量 `LEGATO_CHROME` 指向 Chrome 可执行文件可加跑宽窄两种窗口的真实页面交互测试。Node 22.14 运行 TypeScript 需要开启类型擦除。

```sh
LEGATO_CHROME="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
  NODE_OPTIONS=--experimental-strip-types npm test
nsh test RenderLab.test.tsx
nsh test RunBoard.test.tsx
cargo test -p legato-daemon --lib board
cargo test -p legato-daemon --lib renderer_example_parity -- --ignored
```

真实模型测试需要已登录的 Codex CLI，会使用账号额度。下面的命令在临时工作区运行中途启用、离开白板后后台绘图、连续两轮独立画面、中途纠正、六个自主选图案例和普通对话不开启绘图。仅需验证中途纠正时，把过滤条件换成 `codex_board_live::live_correction`。

```sh
cargo test -p legato-daemon --test integration codex_board_live -- --ignored --nocapture --test-threads=2
```

可用 `LEGATO_DRAWING_MODEL` 指定真实绘图模型。可将 `LEGATO_BOARD_CAPTURE` 指向已有目录，保存每个案例的合并画面、时间和文字回复，便于核对模型表现。默认不保存测试产物。
