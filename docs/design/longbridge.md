# Legato 界面开发

Legato 和仓库内的 playground 都从 nsh-longbridge 导入基础控件。使用 NSH 0.10.0，具体组件库提交见 nsh.json 和 nsh.lock。升级组件库时同时更新 playground/nsh.json。

[逐组件核对清单](components.md) 列出主工程与本地 Gallery 的渲染组件、源码位置、依赖和需核对的场景。新增、移动或改名时同步更新。

## 设计系统分层（Legato Studio on Longbridge）

1. **主题 Token 层（`ui/theme.json` + `ui/design.ts`）**：所有通用控件与页面的配色、圆角、紧凑高度（`control-height: 30px`、`text-control: 13px`、`button-radius: 9px`）和深浅色对比全部由 `ui/theme.json` 定义，统一呈现 Legato 蓝灰工作室质感。局部密度或色域变化使用 `<ThemeScope>`，不复制或魔改基础控件。
2. **基础控件层（`nsh-longbridge`）**：先查 [Longbridge 组件目录](https://longbridge.github.io/nsh-longbridge/components)。普通操作用 `Button`，图标按钮使用 `iconOnly` 并提供 `accessibilityLabel`。操作菜单用 `DropdownMenu`。固定单选用 `Select`，少量平铺的表单选项用 `RadioGroup`。表单使用 `Field`、`FieldLabel` 和 `FieldError`。页面内切换视图用 `Tabs`，选择多个值用 `ToggleGroup` 或 `Checkbox`。
3. **业务组合层（`ui/`）**：组合已有组件沉淀 Legato 自己的界面模式（如主输入区、设置项行、模型选择器、审批卡、执行轨迹）。保留应用层事件与状态逻辑，视觉参数统一由 `ui/design.ts` 和 `ui/common.tsx` 提供。所有设置入口统一通过 `c.openSettings(section?)` 进入唯一的 `<Settings>` 页面，不再维护独立的 `<Hub>` 页面外壳。
4. **专用引擎与品牌绘制特区**：专用引擎沿用 NSH 的 `Editor`、`RichEditor`、`TextView`、`DiffView` 和 `Terminal`。画布缩放、拖拽手势、上下文容量环、执行者五线谱连音线（`ui/agentScore.tsx`）和刻度式额度条（`ui/agentChecks.tsx`）使用宿主 `Canvas`。品牌可视化所需的浅/深色对统一收口到 `ui/brandPalette.ts`，业务页面仍禁止直接写死色值或渐变，并由 `scripts/check-ui.py` 强制校验边界。

## 交互边界

- 选择器打开时固定当前选项。工具与项目在后台刷新时，指针下的操作保持原位。运行视图在宽度不足时折叠，并保留选中项。
- 命令面板跨会话、消息、文件与提交搜索，包含异步结果和范围菜单。由 Dialog 负责焦点与关闭，由 SearchPanel 负责输入法组合、范围菜单和重试。
- 工作流节点、拖向画布的材料、会话行、可拖动的引用和能用键盘删除的引用保留宿主事件。新增宿主按钮需在清单中注明对应功能，并核对 scripts/check-ui.py。
- 悬停、按下、选择、加载由控件自身反馈。检查执行轨迹时分别核对有进度和无总量两种情况。等待决定、失败与中断要能从文字识别。画布缩放、列表展开与浮层退出需要检查系统减少动态效果的设置。

## NSH 0.10.0 和 Longbridge 的响应式修复

首次运行或清理 .nsh 后执行 `python3 scripts/setup-nsh.py`。脚本优先使用 Cargo 和 NSH 的本地缓存。缓存缺失时，从 crates.io 和 GitHub 下载固定版本的 nsh-base 和 nsh-longbridge。它校验下载包与修复文件的 SHA-256，在 .nsh/fixes 内应用 [上游焦点修复](https://github.com/longbridge/nsh/commit/d71223dd1eb33e6971ecbdad321a1f7b1ad05f13) 中的 roving.rs 部分，并生成本工程的 .cargo/config.toml。已有其他配置时会停止，避免覆盖。不会改动全局注册表和警告级别。

修复把焦点组注册通知移到渲染之后，避免 Tabs、ToggleGroup 和 RadioGroup 在构造子项时写入父组件状态。应用内可从其他状态推导的默认值使用 computed 或 linkedSignal。显式的焦点、滚动和跨组件操作由事件或渲染后回调处理。

本地补丁还调整 InputGroupAddon 的注册与清理时机，并把 Select 打开后的保留标记、DiffView 和 Editor 内部的视图刷新与依赖收集分开。Editor 在同一个 effect 内比较行号栏的布局条件，避免首次读取惰性计算值时嵌套写入。自动路由切换时保持模型按钮挂载，避免工具栏反复销毁并重新创建控件。

升级到包含修复的 NSH 和 Longbridge 后，删除脚本生成的 Cargo 配置与本地副本，移除各入口的安装步骤，重新构建测试运行器并复查警告。

## 回归

在工程根目录运行以下检查。首次编译包含 Rust 组件和宿主程序，需要预留构建时间。

```sh
python3 scripts/setup-nsh.py
nsh check
python3 scripts/check-ui.py
node playground/components.mjs
node scripts/check-longbridge.mjs
nsh build
bash playground/run.sh check
bash playground/routes.sh check
bash playground/routes.sh native
LEGATO_TEST_SHOTS="$(mktemp -d)" bash playground/run.sh visual
```

check-ui.py 核对依赖版本、清单和宿主例外。check-longbridge.mjs 从 nsh.lock 定位本地安装的库，使用库提供的 checkUsage 核对组件属性和主题。检查器对 Icon、别名 Glyph 和 iconEnd 的图标值不做判断，需再核对 .nsh/types/nsh-longbridge.d.ts 中的 IconName 和 IconProps。

playground/routes.sh 会将应用页面复制到临时工程，并把运行服务替换为模拟数据。测试真实入口前为 LEGATO_HOME 创建独立目录，设置 LEGATO_RUNTIME 指向本地构建的可执行文件。用浅色、深色和窄窗口核对发送、输入法、附件、模型多选、审批、会话切换和工作区。确认关闭浮层不会发送消息，编辑状态下的 Escape 先处理输入法组合。

外部 legato-gallery 是单独发布的仓库。本地验证以本工程 playground 为准。发布前使用 playground/gallery-check.sh 核对共享文件，逐项审查差异。

## 本轮验收记录

- 源码清单覆盖 54 个 TSX 文件中的 219 个渲染组件和组合函数。原有路径记录了 165 项。其余 54 项逐个在独立的 NSH 无窗口测试中挂载，按源码路径和名称核对，合计 219 项均有运行记录。每项断言可见文案或控件，并对部分场景操作和检查状态变化。详见[逐项清单](components.md)。
- NSH 0.10.0 的 check、build 和 TypeScript 未使用变量检查通过。独立组件 54 项、主工程 46 项、本地 Gallery 17 项、模拟服务产品路径 32 项全部通过，四组共 149 项。另用 12 个最小 Editor 用例验证原生补丁，包含受控输入、只读、换行、行号、搜索与选择回调。以上调试运行日志均无响应式状态写入警告。
- 此前 macOS 原生路径分批验证。第一批更新测试入口后有 28 项通过，键盘选择触发重复悬停的问题修复后单独复测通过。另测外部工具表单、活动与自动化、分支与检查点 3 条路径。测试仅使用内存数据。
- 此前 Gallery 22 个场景各检查标准窗口、窄窗口的浅色和深色外观。系统窗口截图为空时 NSH 回退到进程内绘制。窄窗浅色审批截图出现偏移后，直接以 900 × 690 开窗重拍，并核对了菜单底部操作的裁切状态。
- 本轮新增的独立测试使用内存数据，未逐项进行截图审美验收。未进行五端真机验证、VoiceOver 全流程验证或发布包替换。
