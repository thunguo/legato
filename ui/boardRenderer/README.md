# 白板渲染测试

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
```
