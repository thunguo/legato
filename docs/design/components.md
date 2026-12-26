# Legato 组件核对清单

按源码中的渲染函数归类。每行列出直接使用的 Longbridge 组件和下一级组合。基础文字、布局、滚动和条件渲染省略。文件标题旁列出需核验的场景。源码核对与运行验收分开记录，表中的控件名称不代表已经在真机操作。

早期独立测试副本记录了 219 项组件挂载。挂载只说明测试进入过该组件，不能证明每个交互或平台均已验收。「独立」对应 [54 项独立渲染测试](../../playground/components.mjs)。每行末尾的场景是回归重点，部分需要额外人工检查。

## [App.tsx](../../App.tsx)

首启、侧栏收放、会话与工具分栏、错误提示

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [App](../../App.tsx#L19) | — | Sidebar、Header、Icon、IconButton、Button、Chat、MemoryPage、Desk、Inbox、Automation、Notifications、Running、Panel、Dock、Launcher、OutlinePanel、Window | 路径、主界面 |

## [ui/agentChecks.tsx](../../ui/agentChecks.tsx)

未安装、待登录、检查中、额度不足、重新检查

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Quiet](../../ui/agentChecks.tsx#L66) | Button | Icon | 主界面 |
| [Balance](../../ui/agentChecks.tsx#L87) | — | Canvas、brandPalette | 独立 · 额度窗口及过期时间、刻度式剩余额度条 |
| [Credits](../../ui/agentChecks.tsx#L105) | — | 主题排版与布局 | 独立 · 金额小数与币种、空余额 |
| [AgentRow](../../ui/agentChecks.tsx#L118) | Button | AgentMark、Balance、Credits、StatusMark、Icon | 主界面 |
| [ModelTags](../../ui/agentChecks.tsx#L166) | — | Quiet | 独立 · 模型名过长时的展开与复制 |
| [SetupMiniPty](../../ui/agentChecks.tsx#L194) | Badge、Button | Terminal、Icon | 应用内交互式安装与登录终端 |
| [Remedy](../../ui/agentChecks.tsx#L257) | Badge、Button、Input | Quiet、SetupMiniPty | 独立 · 原生登录、内联密钥与第三方 API 绑定 |
| [Logs](../../ui/agentChecks.tsx#L473) | Button | Quiet、AgentMark、Icon | 独立 · 连接日志展开、复制与重试 |
| [AgentChecks](../../ui/agentChecks.tsx#L528) | — | Quiet、AgentMark、StatusMark、Score、Icon、Remedy、ModelTags、Balance、Credits、Logs | 独立 · 多工具扫描、失败恢复和状态图标 |

## [ui/agentMark.tsx](../../ui/agentMark.tsx)

工具图标、未知工具回退、深色对比度

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [AgentMark](../../ui/agentMark.tsx#L14) | — | Icon、Image | 路径、主界面 |

## [ui/agentScore.tsx](../../ui/agentScore.tsx)

检查中、已完成、部分失败、五线谱与音符状态

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Score](../../ui/agentScore.tsx#L17) | — | Canvas、brandPalette | 独立 · 音乐五线谱连音线与品牌渐变 |
| [MiniLevels](../../ui/agentScore.tsx#L92) | — | Canvas | 主界面、Fleet 侧栏实时动态音量脉冲 |
| [LegatoSlur](../../ui/agentScore.tsx#L112) | — | Canvas、brandPalette | 跨执行者接力回执专属音乐连音弧 |
| [Levels](../../ui/agentScore.tsx#L144) | — | MiniLevels | 主界面、Gallery |
| [StatusMark](../../ui/agentScore.tsx#L150) | — | Canvas、Levels | 主界面、Gallery |

## [ui/assessment.tsx](../../ui/assessment.tsx)

独立审查、原文展开、选择意见、重新检查

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Reviewer](../../ui/assessment.tsx#L30) | — | Selector | 独立 · 审查者切换后显示正确名称 |
| [Raw](../../ui/assessment.tsx#L33) | Button | Icon、Note | 独立 · 原始审查内容展开与复制 |
| [Assessment](../../ui/assessment.tsx#L46) | Button、Textarea、Input、Checkbox | Icon、Button、IconButton、Note、Selector、Option、StateLine、Reviewer、Raw、Answer | 独立 · 多条意见勾选、补充要求和修复 |

## [ui/attentionCard.tsx](../../ui/attentionCard.tsx)

统一收件箱详情、权限审批、执行者提问、追问记录、补充说明、模型摘要与会话内同步待办卡

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [AttentionDetail](../../ui/attentionCard.tsx#L316) | Button、Input | Icon、ThreadLedgerSummary | 收件箱右侧详情 · 三层语义抬头、居中阅读流 + 底部固定决策坞、Menlo 代码证据区、追问与摘要重试 |
| [InlineAttentionCard](../../ui/attentionCard.tsx#L1257) | Button、Input | Icon | 会话内同步待办卡 · 轻细描边单步允许/拒绝与跳收件箱详情 |

## [ui/automation.tsx](../../ui/automation.tsx)

新建、暂停、事件规则、独立运行记录

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Help](../../ui/automation.tsx#L45) | — | 主题排版与布局 | 路径 |
| [Label](../../ui/automation.tsx#L48) | — | 主题排版与布局 | 路径、主界面 |
| [Background](../../ui/automation.tsx#L51) | — | Icon、Label、QuietButton、SwitchRow、Help | 路径、主界面 |
| [Notifications](../../ui/automation.tsx#L67) | Button | PageHeading、Button、Empty、Help、Icon、Background | 路径、主界面 |
| [RuleList](../../ui/automation.tsx#L92) | Button | PageHeading、Button、StateLine、Icon、Help、Background | 路径 |
| [RunHistory](../../ui/automation.tsx#L139) | Button | Label、Help、Icon、QuietButton | 路径 |
| [RuleDetail](../../ui/automation.tsx#L184) | — | Button、PageHeading、Help、Icon、Label、QuietButton、RunHistory | 路径 |
| [Editor](../../ui/automation.tsx#L223) | — | PageHeading、QuietButton、Button、FormEntry、Help、Label、Selector、SwitchRow | 路径 |
| [Automation](../../ui/automation.tsx#L374) | — | RuleList、RuleDetail、Editor | 路径 |

## [ui/autoRouting.tsx](../../ui/autoRouting.tsx)

统一执行槽位自动路由、任务分流规则、读写分级跨订阅接力链与实时冷却倒计时

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [AutoRoutingPanel](../../ui/autoRouting.tsx#L139) | Button、Field、FieldLabel、Input、Select、Switch | PageHeading、IconButton、AgentMark、Icon | 设置页 · 统一 md 表单尺寸的默认槽位、关键词分流规则、跨订阅接力链与实时 1 秒冷却倒计时 |

## [ui/budget.tsx](../../ui/budget.tsx)

未知容量、接近上限、超限压缩、按执行者切换

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [ContextButton](../../ui/budget.tsx#L38) | Button | CapacityRing | 路径、主界面 |
| [Budget](../../ui/budget.tsx#L47) | Card、Progress | 主题排版与布局 | 路径、主界面 |

## [ui/capabilities.tsx](../../ui/capabilities.tsx)

统一 Skills 与 MCP 能力中枢：原生能力只读检测与筛选批量导入、粘贴 README mcpServers JSON 实时自动解析、stdio 安全确认、OAuth 2.1 授权、逐工具审批与批量策略、Skill 校验/内置编辑器/脏状态保护/历史回滚与按执行者原生配置隔离

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [CapabilityMark](../../ui/capabilities.tsx#L248) | — | Icon | 设置页 · 与供应商页对齐的 28px/40px 语义图标块 |
| [ScopeSegment](../../ui/capabilities.tsx#L282) | ToggleGroup、ToggleGroupItem | 主题排版与布局 | 设置页 · 全局 / 仅当前工作区一步分段切换 |
| [CapabilityImportView](../../ui/capabilities.tsx#L321) | Badge、Button、Checkbox、Input、Select、ToggleGroup、ToggleGroupItem | Quiet | 设置页 · 按类型与来源筛选、搜索、智能默认勾选、顶部 stdio 门禁与条件显示冲突策略 |
| [McpInstallView](../../ui/capabilities.tsx#L810) | Button、Checkbox、Field、FieldLabel、Input、Select、Switch、Tabs、TabsContent、TabsList、TabsTrigger、Textarea、ToggleGroup、ToggleGroupItem | CapabilityMark、ScopeSegment、Quiet、Icon | 设置页 · 粘贴 JSON 220ms 实时自动解析、填入示例、分段协议选择与渐进展开高级选项 |
| [McpDetailView](../../ui/capabilities.tsx#L1452) | AlertDialog、AlertDialogCancel、AlertDialogContent、AlertDialogDescription、AlertDialogFooter、AlertDialogHeader、AlertDialogTitle、Button、Select、Switch | CapabilityMark、ScopeSegment、Quiet、Icon | 设置页 · 一步确认并测试连接、OAuth 2.1 授权/吊销、批量工具策略（全部自动/全部询问）、审计日志与底部危险区卸载确认 |
| [SkillInstallView](../../ui/capabilities.tsx#L2036) | Button、Field、FieldLabel、Input、Tabs、TabsContent、TabsList、TabsTrigger、Textarea | CapabilityMark、ScopeSegment、Quiet、Icon | 设置页 · 新建（实时 `$slug` 预览）/ Git URL 子目录 / 本地路径 / Zip 安装、脚本风险预览与分段范围选择 |
| [SkillDetailView](../../ui/capabilities.tsx#L2435) | AlertDialog、AlertDialogCancel、AlertDialogContent、AlertDialogDescription、AlertDialogFooter、AlertDialogHeader、AlertDialogTitle、Badge、Button、Input、Switch、Textarea | CapabilityMark、ScopeSegment、Quiet | 设置页 · 1-Click 多文件切换、未保存脏状态检测与还原、人性化版本历史回滚与底部危险区卸载确认 |
| [CapabilitiesPanel](../../ui/capabilities.tsx#L3213) | Badge、Button、Field、FieldContent、FieldDescription、FieldLabel、Input、Select、Switch、Tabs、TabsContent、TabsList、TabsTrigger | PageHeading、IconButton、Quiet、Icon、AgentMark、CapabilityMark、CapabilityImportView、McpInstallView、McpDetailView、SkillInstallView、SkillDetailView | 设置页 · 扁平列表、检测导入、内联筛选与 7 执行者原生配置隔离。MCP 渐进发现下方并列全局与当前工作区两项 Code Mode 开关，均开启时才可使用 `mcp_execute`。关闭全局开关保留各工作区的选择。 |

## [ui/chat.tsx](../../ui/chat.tsx)

输入法、附件、草稿、执行中、发送、停止、窄窗

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [ScrollEdgeFade](../../ui/chat.tsx#L78) | — | Canvas | 主界面 · 输入框上方 24px 透明渐隐柔化滚动边缘 |
| [ShapeTransitionDivider](../../ui/chat.tsx#L92) | — | 主题排版与布局 | 主界面 · 四态跨形态切换极轻发丝线章节标尺 |
| [ComposerModeRibbon](../../ui/chat.tsx#L108) | Button | Icon、WhisperTip | 路径、主界面 |
| [ComposerStatus](../../ui/chat.tsx#L152) | — | Button、IconButton、QuietButton | 路径、主界面 |
| [Composer](../../ui/chat.tsx#L266) | Button、InputGroup、InputGroupAddon | MissionBar、Goals、Organizer、Choices、Icon、IconButton、Button、Proposal、StateLine、Attachments、References、Picker、DrawingPicker、WorkspaceDock、ContextButton、ComposerModeRibbon、ComposerField、ComposerStatus、SeatChips | 路径、主界面 |
| [Copy](../../ui/chat.tsx#L337) | — | IconButton | 路径 |
| [TerminalMessage](../../ui/chat.tsx#L350) | — | Body | 路径 |
| [Body](../../ui/chat.tsx#L363) | — | TextView | 路径 |
| [OperationEntry](../../ui/chat.tsx#L368) | — | OperationLine | 路径 |
| [OperationBurst](../../ui/chat.tsx#L377) | Button | Icon、OperationEntry | 路径 |
| [ReplyStream](../../ui/chat.tsx#L401) | — | Body、OperationEntry、OperationBurst | 路径 |
| [CodexTime](../../ui/chat.tsx#L442) | — | 主题排版与布局 | 独立 · 长任务耗时文本与对齐 |
| [InProgress](../../ui/chat.tsx#L599) | — | Recovery、StateLine、FailureDetail、Button | 会话内任务状态 · 并发排位与上限、槽位冷却与自动重试时间、取消排队 |
| [Conversation](../../ui/chat.tsx#L704) | Badge、Button | Icon、IconButton、FlowCards、InlineAttentionCard、Request、Button、Versions、RoundView、ResultSummary、Body、UserBody、ReplyStream、TerminalMessage、TurnActions、Copy、Pin、Source、ExecutionToggle、CodexTime、ActivityTrail、InProgress、ReviewCard、List | 路径 |
| [Chat](../../ui/chat.tsx#L1163) | — | Segments、ChatConversation | 切换对话和实时执行白板 |
| [ChatConversation](../../ui/chat.tsx#L1182) | — | Conversation、RunBoard、Composer、HarnessCallout、Image | 对话和白板共享输入框与草稿 |
| [ActivityTrail](../../ui/chat.tsx#L849) | Button | Segments、Icon、StatusIcon、Pin、Source | 路径 |

### [ui/boardRenderer/Host.tsx](../../ui/boardRenderer/Host.tsx)

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [RenderLab](../../ui/boardRenderer/Host.tsx#L10) | — | WebView、Button | 通过[独立测试入口](../../RenderLab.fixture.tsx)加载本地渲染示例 |
| [LiveBoard](../../ui/boardRenderer/Host.tsx#L33) | — | WebView、Button | 渲染当轮完整画面，点击建议仅填入草稿 |

## [ui/composerInput.tsx](../../ui/composerInput.tsx)

富文本草稿、提及标签与联想替换

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [ComposerField](../../ui/composerInput.tsx#L57) | — | RichEditor、ChipView | 路径、主界面 |
| [ComposerField.ChipView](../../ui/composerInput.tsx#L66) | — | AgentMark、Icon、WhisperTip | 路径、主界面 |

## [ui/common.tsx](../../ui/common.tsx)

禁用、加载、焦点、长文本、无障碍名称及快捷键

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Icon](../../ui/common.tsx#L25) | Icon | Image | 路径、主界面、Gallery |
| [Hint](../../ui/common.tsx#L60) | Tooltip、Kbd | 主题排版与布局 | 路径、主界面、Gallery |
| [IconButton](../../ui/common.tsx#L70) | Button | Hint、Icon | 路径、主界面、Gallery |
| [Button](../../ui/common.tsx#L78) | Button | Hint、Icon | 路径、主界面、Gallery |
| [Empty](../../ui/common.tsx#L88) | Empty、EmptyHeader、EmptyMedia、EmptyTitle、EmptyDescription | Icon | 路径、主界面 |

## [ui/concurrency.tsx](../../ui/concurrency.tsx)

设置 → 安全护栏 → 并发任务数。全局和每个工作区的上限一起保存，立即生效。

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [ConcurrencySettings](../../ui/concurrency.tsx#L13) | Field、FieldLabel、NumberInput、FieldError、Button | PolicyGuardrailsPanel、SectionEyebrow | 实时用量、正整数与上限关系校验、保存失败保留编辑、读取失败重试 |

## [ui/continuity.tsx](../../ui/continuity.tsx)

队列调整、恢复、策略与任务切换

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Recovery](../../ui/continuity.tsx#L25) | Input | Button、Selector | 独立 · 切换恢复执行者时保留补充要求 |
| [Policy](../../ui/continuity.tsx#L68) | — | Selector、Button | 独立 · 备用派发策略与手动覆盖 |
| [Tasks](../../ui/continuity.tsx#L85) | Input、Button | Button、IconButton | 独立 · 步骤新增、排序及焦点 |
| [EditEntry](../../ui/continuity.tsx#L127) | Textarea | Selector、Button | 独立 · 编辑排队消息时同步模型和强度 |
| [Queue](../../ui/continuity.tsx#L146) | Button | Button、Icon、IconButton、Selector、EditEntry | 独立 · 取消、重排及修改排队项 |
| [Organizer](../../ui/continuity.tsx#L222) | Button | IconButton、TaskEditor、Queue、TaskSteps、Tasks、Policy、Button | 路径、主界面 |

## [ui/controls.tsx](../../ui/controls.tsx)

响应式折叠、键盘选择、固定预览和焦点恢复

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Segments](../../ui/controls.tsx#L13) | ToggleGroup、ToggleGroupItem、Tabs、TabsList、TabsTrigger | Selector | 路径、主界面、Gallery |
| [ObjectPreview](../../ui/controls.tsx#L58) | HoverCard、Button | Icon | Gallery |

## [ui/deliveryControls.tsx](../../ui/deliveryControls.tsx)

长选项、状态变化、表单尺寸

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Option](../../ui/deliveryControls.tsx#L7) | Button | Icon | 独立 · 交付选项的选中与禁用反馈 |
| [Note](../../ui/deliveryControls.tsx#L15) | — | 主题排版与布局 | 独立 · 长说明和等宽代码换行 |

## [ui/desk.tsx](../../ui/desk.tsx)

空间、项目、分支、检查点和消息搜索

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Spaces](../../ui/desk.tsx#L49) | Button、Field、FieldLabel、Input、Select | Icon、IconButton | Golden Gate 分组列表与可折叠自定义新建 |
| [Projects](../../ui/desk.tsx#L467) | Button | Icon | Golden Gate 项目分组列表 |
| [Branch](../../ui/desk.tsx#L644) | Button | PageHeading、Selector、Icon、FormEntry、Button | 路径 |
| [History](../../ui/desk.tsx#L786) | — | PageHeading、FormEntry、Button、StateLine、DiffView | 路径 |
| [Search](../../ui/desk.tsx#L916) | Button、Input | Icon | 独立 · 键盘提交项目或会话检索 |
| [Desk](../../ui/desk.tsx#L1011) | Button | Segments、Spaces、Projects、Search、Branch、History | 路径 |

## [ui/dispatch.tsx](../../ui/dispatch.tsx)

检查命令、项目规则、权限与恢复执行

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Checks](../../ui/dispatch.tsx#L16) | Input | SwitchRow、Selector、Button、IconButton | 独立 · 命令、执行目录和验收条件绑定 |
| [ProjectRules](../../ui/dispatch.tsx#L57) | — | Selector、SwitchRow、Checks、Button | 独立 · 项目规范编辑与重置 |
| [ResumeDelivery](../../ui/dispatch.tsx#L82) | Input | Button、Selector、Checks、SwitchRow | 独立 · 恢复交付时保留修复上限 |
| [Summary](../../ui/dispatch.tsx#L118) | Card | Button | 独立 · 交付卡片中的结果与操作 |

## [ui/editor.tsx](../../ui/editor.tsx)

可折叠工作区文件树与模糊过滤、未保存关闭、查找替换、`Cmd+S` 保存、`mtime_ms` 外部冲突检测、文件切换与选中范围

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [CloseFile](../../ui/editor.tsx#L63) | — | IconButton、Layer | 路径 |
| [Files](../../ui/editor.tsx#L75) | Button、Input | IconButton、CloseFile、Selector、Icon、BufferView | 路径 |
| [BufferView](../../ui/editor.tsx#L219) | Input、Button | HeadMenu、IconButton、Button、Icon、FootMenu、Editor | 路径 |

## [ui/executionView.tsx](../../ui/executionView.tsx)

活动、失败、重试、证据展开和复制

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [StatusIcon](../../ui/executionView.tsx#L9) | Spinner | Icon | 路径 |
| [ExecutionToggle](../../ui/executionView.tsx#L16) | Button | Icon | 路径 |
| [OperationLine](../../ui/executionView.tsx#L45) | Button | StatusIcon、Icon | 路径 |
| [Code](../../ui/executionView.tsx#L58) | — | IconButton、Transcript | 路径 |
| [ExecutionRecord](../../ui/executionView.tsx#L49) | — | Code | 路径 |
| [ExecutionLog](../../ui/executionView.tsx#L64) | Button | StatusIcon、Icon、ExecutionRecord | 路径 |
| [Evidence](../../ui/executionView.tsx#L103) | Button | Icon、ExecutionRecord | 路径 |
| [FailureDetail](../../ui/executionView.tsx#L119) | Button | Icon、Code | 路径 |

## [ui/forge.tsx](../../ui/forge.tsx)

主机、令牌遮罩、仓库、CI、评论和补丁

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Forge](../../ui/forge.tsx#L14) | Input、Textarea | Note、Button、Option、IconButton、DiffView | 独立 · 自建实例、访问令牌字段和评论 |

## [ui/formControls.tsx](../../ui/formControls.tsx)

长标签、选中态、禁用态和键盘焦点

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [QuietButton](../../ui/formControls.tsx#L15) | Button | 主题排版与布局 | 路径、主界面 |
| [FormEntry](../../ui/formControls.tsx#L22) | Field、FieldLabel、Input、Textarea | 主题排版与布局 | 路径、主界面 |

## [ui/goals.tsx](../../ui/goals.tsx)

任务标题、步骤、编辑与切换

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [TaskEditor](../../ui/goals.tsx#L15) | Input | Selector、Button | 独立 · 任务名称编辑、合并目标选择 |
| [TaskSteps](../../ui/goals.tsx#L56) | — | Button | 独立 · 步骤列表与状态变化 |
| [Goals](../../ui/goals.tsx#L74) | Button | Selector、Button、IconButton | 路径、主界面 |

## [ui/graphCanvas.tsx](../../ui/graphCanvas.tsx)

拖动、缩放、连线、选中、失败与等待

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [MoveNode](../../ui/graphCanvas.tsx#L32) | — | NodeFace | 路径 |
| [GraphCanvas](../../ui/graphCanvas.tsx#L56) | Button | MoveNode、IconButton、Button、Canvas | 路径 |

## [ui/graphCanvasV2.tsx](../../ui/graphCanvasV2.tsx)

v2 真交互式空间多代理编排画布：模板工作室启动页（自然语言拟图 / RPI 三段流 / 已保存模板库）、TB/LR 双方向拓扑布局、滚轮缩放与平移、端口拖拽实时贝塞尔连线与失败自愈虚线环路、交互式缩略导航图、撤销重做、Rust 实时校验、Wave 3 回滚返工 / 借用排查 / 行内评注与 YAML 双向同步

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [CanvasStudioLaunchpad](../../ui/graphCanvasV2.tsx#L168) | Badge、Button、Input | Icon、IconButton | 主界面 · 模板工作室启动页、自然语言生成、RPI 模板与模板库管理 |
| [CanvasNodeCard](../../ui/graphCanvasV2.tsx#L417) | — | AgentMark、MiniLevels、Icon | 主界面 · 拖拽节点卡、输入/输出/自愈端口手柄、子代理计数与只读标记 |
| [GraphCanvasV2](../../ui/graphCanvasV2.tsx#L636) | Badge、Button、Field、FieldLabel、Input、Select、Switch | CanvasStudioLaunchpad、CanvasNodeCard、MetricPill、AgentMark、Icon、IconButton、Canvas、TextView、LivingPlanSourcePanel、WorkflowStepPanel | 主界面 · 全功能空间编排画布、缩略图、跟随执行与 Wave 3 返工/借用/评注抽屉 |

## [ui/harnessCallout.tsx](../../ui/harnessCallout.tsx)

紧凑窗口、配置入口、关闭与减少动态效果

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [HarnessCallout](../../ui/harnessCallout.tsx#L20) | Card、Button | Icon、AgentMark | 独立 · 外部工具状态提示和恢复入口 |

## [ui/hub.tsx](../../ui/hub.tsx)

本机执行者发现、健康检查、应用内登录与自定义 ACP 入口

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Agents](../../ui/hub.tsx#L12) | — | AgentList、AgentChecks | 主界面 |
| [AgentList](../../ui/hub.tsx#L20) | — | PageHeading、Quiet、AgentRow | 主界面 |
| [HubSection](../../ui/hub.tsx#L34) | — | Agents | 设置页 · 本机执行者管理 |

## [ui/imageViewer.tsx](../../ui/imageViewer.tsx)

苹果毛玻璃全屏图片查看器、外侧点击退出、键盘切换与关闭按钮

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [ImageViewer](../../ui/imageViewer.tsx#L9) | Button | Overlay、Image、Icon | 主界面 |

## [ui/interaction.tsx](../../ui/interaction.tsx)

单选、多选、追问、合并与逐项审批

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Request](../../ui/interaction.tsx#L30) | — | External、Questions | 路径 |
| [External](../../ui/interaction.tsx#L36) | Card、Button、Field、FieldLabel、Input、RadioGroup、RadioGroupItem、FieldDescription、FieldError | Icon、Button | 路径 |
| [Questions](../../ui/interaction.tsx#L141) | Card、Button、Input、Textarea | Icon、OptionRow、Button、DiffView | 路径 |

## [ui/launcher.tsx](../../ui/launcher.tsx)

全局搜索、命令、空结果、Escape 与输入法

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Launcher](../../ui/launcher.tsx#L7) | Dialog、DialogContent | SearchPanel | 主界面 |

## [ui/memory.tsx](../../ui/memory.tsx)

统一「规则与记忆」页面（个人 / 工作区分段、规则始终生效 / 记忆按需想起、AGENTS.md 团队共享 / 仅自己、首次只读导入、撤销与版本回滚、显式 CLI 导出）与精简检查器

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [CopyText](../../ui/memory.tsx#L96) | — | 主题排版与布局 | 路径 |
| [Section](../../ui/memory.tsx#L112) | — | 主题排版与布局 | 路径 |
| [MemoryDetailView](../../ui/memory.tsx#L121) | Button、Field、FieldLabel、Select、Textarea | Quiet、PageHeading、Icon | Golden Gate 独立新建/编辑子视图、统一 md 表单、AGENTS.md 托管存储选择与版本恢复 |
| [MemoryRow](../../ui/memory.tsx#L412) | Button | MemoryKindDot、WhisperTip、IconButton、Icon | Golden Gate 扁平发丝线行、悬停渐显快速转换/可撤销删除、整行点击进入详情编辑 |
| [MemoryImportView](../../ui/memory.tsx#L557) | Button、Checkbox | Quiet、PageHeading | 独立首次只读导入子视图、全选与整行勾选 |
| [MemoryCliExportView](../../ui/memory.tsx#L700) | Button、Field、FieldLabel、Select | Quiet、PageHeading、Icon | 独立手动导出到 CLI 子视图（先备份再写入独立托管区块） |
| [UnifiedMemoryView](../../ui/memory.tsx#L878) | Button、Input、Select、Tabs、TabsList、TabsTrigger | PageHeading、Quiet、Icon、IconButton、MemoryDetailView、MemoryRow、MemoryImportView、MemoryCliExportView、MemorySuggestionBar | Golden Gate 主列表与三子视图、单基线范围标签与搜索、克制导入提示条、待确认与撤销条 |
| [MemoryPage](../../ui/memory.tsx#L1818) | Button | Settings、UnifiedMemoryView、Icon、Button、CopyText、QuietButton、ProjectRules、Section、ReviewSettings、ThreadLedgerSummary | 统一规则与记忆入口 + 精简项目主页（移除项目指令/记忆子标签） |
| [Material](../../ui/memory.tsx#L1421) | Button | Icon、QuietButton、CopyText | 路径 |
| [Inputs](../../ui/memory.tsx#L1465) | — | Icon、CopyText、Button、Section、Material、Budget、DecisionPanel、QuietButton | 实时本轮注入预览、本轮排除、固定本轮原文 |
| [Inspector](../../ui/memory.tsx#L1661) | — | Inputs、CopyText、Section、Material、Button | 路径、主界面 |

## [ui/memoryCapture.tsx](../../ui/memoryCapture.tsx)

工作流内随手记（`& ` / `/记住` / 选中即记）、每轮「用到 N 条记忆」标签与本轮排除、执行者提议条与冲突替换提示

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [MemoryKindDot](../../ui/memoryCapture.tsx#L35) | — | 主题排版与布局 | 规则（实心圆点）/ 记忆（空心圆环）几何状态点 |
| [MemoryCaptureSheet](../../ui/memoryCapture.tsx#L53) | Button、Textarea、ToggleGroup、ToggleGroupItem | Icon、IconButton、Quiet | macOS 透明毛玻璃浮层、智能默认规则/记忆推断、单色主按钮一步保存 |
| [MemoryUsageChip](../../ui/memoryCapture.tsx#L286) | Button | Icon、IconButton、MemoryKindDot | 每轮回复头部「用到 N 条记忆」胶囊、展开本轮规则与记忆明细、本轮不用与跳转编辑 |
| [MemorySuggestionBar](../../ui/memoryCapture.tsx#L469) | Button | Icon、IconButton | 左侧细色条提议卡、冲突替换提示、单色一键采纳为工作区/个人或先编辑 |

## [ui/mission.tsx](../../ui/mission.tsx)

目标策略、授权、决定变更、暂停与恢复

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Settings](../../ui/mission.tsx#L20) | Card、Input | Selector、IconButton、Button、Checks、SwitchRow | 路径 |
| [MissionCard](../../ui/mission.tsx#L111) | Card、Input | Button、Icon、ResumeDelivery、RunViews | 独立 · 运行卡片和追问入口 |
| [MissionBar](../../ui/mission.tsx#L205) | — | Button、IconButton、Selector、MissionCard、Settings | 路径、主界面 |
| [DecisionCard](../../ui/mission.tsx#L253) | Card、Input | Button | 独立 · 编辑、替代和撤销决定 |
| [DecisionPanel](../../ui/mission.tsx#L288) | Input | Button、DecisionCard | 路径、主界面 |

## [ui/mixed.tsx](../../ui/mixed.tsx)

多种变更、补丁预览和审批

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Mixed](../../ui/mixed.tsx#L11) | Card | Button、Option、Note、DiffView | 独立 · 混合修改的差异与确认 |

## [ui/navigation.tsx](../../ui/navigation.tsx)

空间切换、项目、折叠、会话拖拽、右键、活动入口

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Sidebar](../../ui/navigation.tsx#L145) | Button | IconButton、Icon、NavigationMenu、NavItem、History、Segments、ParallelSidebar | 模式切换、工作空间入口 |
| [Sidebar.NavItem](../../ui/navigation.tsx#L192) | Button、Kbd、Badge | Icon | 路径、主界面 |
| [Sidebar.History](../../ui/navigation.tsx#L207) | ContextMenu、DropdownMenuItem | Icon | 路径、主界面 |
| [Header](../../ui/navigation.tsx#L489) | Button、Input | IconButton、Segments、Icon、NavigationMenu、Outline | 路径、主界面 |

## [ui/navigationMenu.tsx](../../ui/navigationMenu.tsx)

上翻、嵌套、选中、键盘、关闭与焦点归还

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [NavigationMenu](../../ui/navigationMenu.tsx#L28) | Button | Icon、Divider、Item、Overlay | 路径、主界面、Gallery |
| [NavigationMenu.Item](../../ui/navigationMenu.tsx#L106) | Button | Hint、Icon | 路径、主界面、Gallery |
| [NavigationMenu.Divider](../../ui/navigationMenu.tsx#L132) | Separator | 主题排版与布局 | 路径、主界面、Gallery |
| [FixedChoice](../../ui/navigationMenu.tsx#L173) | Select | Icon | 路径 |
| [Selector](../../ui/navigationMenu.tsx#L193) | DropdownMenu、Button、DropdownMenuLabel、DropdownMenuItem、DropdownMenuShortcut | FixedChoice、Icon | 路径、主界面、Gallery |
| [commandMenu.Layer](../../ui/navigationMenu.tsx#L240) | — | NavigationMenu | 路径 |

## [ui/options.tsx](../../ui/options.tsx)

7 Harness + 自定义 ACP 原生权限透传单面板弹窗、Codex 双维微调、Pi 工具集勾选、能力说明、智能风控辅助开关及主工作区/Worktree 分作用域记忆

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Permission](../../ui/options.tsx#L105) | Popover、Button、Select、Field、FieldLabel、Checkbox、Switch | AgentMark、Icon、Button | 路径 · 单面板原生权限透传、高危二次确认、中英文标签与主工作区/Worktree 独立默认 |

## [ui/outline.tsx](../../ui/outline.tsx)

大纲、过滤、键盘跳转和关闭

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Outline](../../ui/outline.tsx#L9) | Button | Icon | 路径 |
| [OutlinePanel](../../ui/outline.tsx#L27) | Dialog、DialogContent、Input、Button | Icon、List | 独立 · 大纲筛选、焦点陷阱、键盘定位与退出 |

## [ui/panel.tsx](../../ui/panel.tsx)

工具切换、文件选择、返回与放大

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Changes](../../ui/panel.tsx#L26) | Button、Checkbox | Empty、IconButton、Button、DiffView | 独立 · 按文件选择修改并送审 |
| [Log](../../ui/panel.tsx#L73) | — | Button、ExecutionLog | 路径 |
| [Contents](../../ui/panel.tsx#L118) | Button | Icon、NavigationMenu、IconButton、SessionOverviewPanel、DiscussionRoomPanel、LivingPlanSourcePanel、WorkflowStepPanel、Inspector、Results、Changes、ComparisonPanel、CompareDetailPanel、Empty、Button、Log、Files、Git、DiffView | 路径、主界面 |
| [Panel](../../ui/panel.tsx#L135) | — | Contents、Window | 路径、主界面 |

## [ui/runBoard.tsx](../../ui/runBoard.tsx)

| 组件 | Longbridge | 其他组件 | 用途 |
|---|---|---|---|
| [RunBoard](../../ui/runBoard.tsx#L201) | Button | Icon、List、CodexRound、BoardDiagram | 按轮展示用户消息和独立画板，按需加载历史，回到对话处理确认 |
| [CodexRound](../../ui/runBoard.tsx#L352) | — | UserBody、LiveBoard、Text | 展示主任务的实际进度、耗时与独立绘图状态，无图时显示文字回答 |
| [BoardDiagram](../../ui/runBoard.tsx#L125) | — | Canvas、Text、Fact | 展示执行动作和标明来源的原理示意 |
| [Fact](../../ui/runBoard.tsx#L94) | Button | Text | 展示动作与真实状态，切换依据 |
| [Evidence](../../ui/runBoard.tsx#L106) | — | Button、Scroll、Text | 查看依据和对应文件差异 |

## [ui/parallelSidebar.tsx](../../ui/parallelSidebar.tsx)

并行模式平铺会话并高亮当前会话，展示原话、阶段摘要、当前动作和耗时。悬停时暂停重排，移开后按最新顺序移动卡片。

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [ParallelSidebar](../../ui/parallelSidebar.tsx#L32) | Button | Icon、List、View、Text | 预览、切换会话、悬停排序、减少动态效果 |

## [ui/patterns.tsx](../../ui/patterns.tsx)

选择、状态、节点缩放、开关与长输出

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [OptionRow](../../ui/patterns.tsx#L7) | Button | Icon | 路径 |
| [Identity](../../ui/patterns.tsx#L20) | Badge | Icon | 路径 |
| [NodeFace](../../ui/patterns.tsx#L28) | — | Icon | 路径 |
| [SwitchRow](../../ui/patterns.tsx#L42) | Switch | 主题排版与布局 | 路径 |
| [Transcript](../../ui/patterns.tsx#L46) | — | 主题排版与布局 | 路径 |

## [ui/policyGuardrails.tsx](../../ui/policyGuardrails.tsx)

声明式硬护栏设置页（与规则记忆物理隔离）、工作流严苛安全门禁开关、补丁路径/命令/MCP 参数条件规则管理与内置底线说明

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [PolicyGuardrailsPanel](../../ui/policyGuardrails.tsx#L109) | Button、Field、FieldLabel、Input、Select、Switch | InsetGroup、PageHeading、SectionEyebrow、Icon、IconButton | 设置页 · 独立安全护栏分区、统一 md 表单、拒绝优先于询问与放行、工作区严苛工作流门禁 |

## [ui/proposal.tsx](../../ui/proposal.tsx)

拟定、编辑、确认、取消与草稿保护

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Proposal](../../ui/proposal.tsx#L24) | Textarea | Button、IconButton | 路径、主界面 |

## [ui/providers.tsx](../../ui/providers.tsx)

第三方与非官方 API 服务商管理（云端 API / Coding Plan / 本地模型三分组预设）、主从详情配置、容灾池与按执行者隔离绑定

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [ProviderMark](../../ui/providers.tsx#L289) | — | Icon | 设置页 · 服务商品牌图标与缩写徽章 |
| [ProviderDetailView](../../ui/providers.tsx#L331) | Button、Field、FieldLabel、Input、InputGroup、InputGroupAddon、InputGroupPasswordToggle、Select | ProviderMark、Quiet、Icon、NavigationMenu、AgentMark | 设置页 · 统一 md 表单尺寸、密钥显隐切换、分组预设模板、可搜索模型选择与一步绑定 |
| [FailoverPoolView](../../ui/providers.tsx#L834) | Button、Field、FieldLabel、Input、Select | Quiet、Icon | 设置页 · 统一 md 表单尺寸的多服务商容灾池编排 |
| [AgentSourceRow](../../ui/providers.tsx#L975) | Button | AgentMark、Icon、NavigationMenu | 设置页 · 单行按执行者来源切换及菜单内显式本机 CLI 同步与恢复 |
| [ProvidersPanel](../../ui/providers.tsx#L1174) | Badge、Button、Switch | PageHeading、IconButton、Quiet、Icon、ProviderMark、ProviderDetailView、FailoverPoolView、AgentSourceRow | 设置页 · 云端 API / Coding Plan / 本地模型（无需 Key）三分组预设与渐进式容灾池 |

## [ui/recipients.tsx](../../ui/recipients.tsx)

单选、多选、重复实例、模型、统一强度、覆盖和撤销

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [DrawingPicker](../../ui/recipients.tsx#L37) | Button | Icon、NavigationMenu | 白板输入框的独立 Codex 绘图模型及推理强度选择 |
| [Mark](../../ui/recipients.tsx#L28) | — | AgentMark、Icon | 路径、主界面 |
| [composerPicker.Picker](../../ui/recipients.tsx#L312) | Button | Triggers、Icon | 路径、主界面 |
| [composerPicker.Triggers](../../ui/recipients.tsx#L323) | Button | Mark、Icon、Models | 路径、主界面 |
| [composerPicker.Models](../../ui/recipients.tsx#L352) | Button | Icon、SheetShield、HarnessList、ModelList、TeamSummary、Levels、ModeList、Overlay | 路径、主界面 |
| [composerPicker.HarnessList](../../ui/recipients.tsx#L391) | Button | Button、Icon、Mark | 路径、主界面 |
| [composerPicker.ModeList](../../ui/recipients.tsx#L495) | Button | Icon | 路径、主界面 |
| [composerPicker.SearchHeader](../../ui/recipients.tsx#L511) | Button、Input | Icon | 路径、主界面 |
| [composerPicker.ModelList](../../ui/recipients.tsx#L532) | Button | SearchHeader、Icon | 路径、主界面 |
| [composerPicker.Levels](../../ui/recipients.tsx#L558) | Button | Icon | 路径、主界面 |
| [composerPicker.TeamSummary](../../ui/recipients.tsx#L578) | — | Mark | 路径 |

## [ui/references.tsx](../../ui/references.tsx)

拖放、固定快照、预览、移除及恢复焦点

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Pin](../../ui/references.tsx#L20) | — | Icon | 路径 |
| [References](../../ui/references.tsx#L40) | Button | IconButton、Button、Sheet、Icon | 路径、主界面 |
| [Attachments](../../ui/references.tsx#L81) | Button | Icon、NavigationMenu、IconButton、Button、Image、DiffView | 路径 |
| [UserBody](../../ui/references.tsx#L402) | — | SentImages、TextView | 对话与白板共用用户原文、图片和附件 |
| [SentImages](../../ui/references.tsx#L371) | Button | Icon、Image | 独立 · 历史图片预览和加载失败 |

## [ui/repository.tsx](../../ui/repository.tsx)

历史、暂存、差异、分支与敏感操作确认

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Git](../../ui/repository.tsx#L16) | — | Selector、Repository | 独立 · 多个项目间切换仓库 |
| [Repository](../../ui/repository.tsx#L25) | Button、Input、Spinner | IconButton、Button、Note、Icon、Option、Selector、DiffView、InsetGroup、MetricPill | 独立 · 实时内联 Diff 预览、一键全暂存、结构化 Worktree 列表与提交推送确认 |

## [ui/requests.tsx](../../ui/requests.tsx)

应用级收件箱（待我处理 / 动态）、跨工作空间筛选、同运行权限折叠、快捷键审批与后台任务

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Inbox](../../ui/requests.tsx#L53) | Button | ReceiptBanner、AttentionDetail、ThreadLedgerSummary、Empty、Icon、IconButton、Button、Segments | 路径、主界面 · 双栏收件箱、单行分栏头、三层轻盈列表排版与同运行分组页签（工作空间筛选与历史/已读收敛至顶栏） |
| [Inbox.ReceiptBanner](../../ui/requests.tsx#L204) | — | Icon、IconButton | 路径 |
| [Running](../../ui/requests.tsx#L836) | Card、Button | Empty、Icon、Button、ThreadLedgerSummary | 路径、主界面 |

## [ui/results.tsx](../../ui/results.tsx)

文件树展开、差异、行内意见与长路径

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [ResultSummary](../../ui/results.tsx#L19) | Button | Icon | 路径 |
| [Results](../../ui/results.tsx#L75) | Button | Selector、Summary、Assessment、DiffReader | 路径 |
| [FileTree](../../ui/results.tsx#L129) | Button | Icon、List | 独立 · 目录折叠及定位到已写入的指定文件 |
| [DiffReader](../../ui/results.tsx#L158) | Button、Textarea | Selector、IconButton、FileTree、Icon、Button、Note、DiffView | 路径 |

## [ui/review.tsx](../../ui/review.tsx)

审查策略、选择与逐条处理意见

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [ReviewSettings](../../ui/review.tsx#L12) | Card、Checkbox | Button、Selector、IconButton | 独立 · 命令预授权与自动修复的独立勾选 |
| [ReviewCard](../../ui/review.tsx#L63) | Card、Button、Textarea | Icon、Button | 独立 · 审查结果、反馈输入和重试 |

## [ui/runResume.tsx](../../ui/runResume.tsx)

收件箱动态与会话共用的中断任务续跑操作

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [RunResumeAction](../../ui/runResume.tsx#L8) | Button | AttentionDetail、Chat | 单次点击从保存的进度继续，按运行代次校验，显示进行中与可重试错误，续跑后移除对应动态 |

## [ui/runViews.tsx](../../ui/runViews.tsx)

时序、展开、多状态、重试和执行记录

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [PhaseMark](../../ui/runViews.tsx#L32) | Badge、Spinner | 主题排版与布局 | Gallery |
| [RunViews](../../ui/runViews.tsx#L40) | Button | Segments、Icon、PhaseMark | Gallery |

## [ui/searchPanel.tsx](../../ui/searchPanel.tsx)

分组、输入法、键盘导航、错误和重试

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [SearchPanel](../../ui/searchPanel.tsx#L41) | Input、Button、Kbd | Icon、IconButton、Selector、Button、AgentMark、Result | 主界面、Gallery · 品牌执行者图标、Kbd 键帽与作用域筛选 |
| [SearchPanel.Result](../../ui/searchPanel.tsx#L85) | — | Hint、Icon | 主界面、Gallery |

## [ui/seats.tsx](../../ui/seats.tsx)

多人席位点名与快捷插入

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [SeatChips](../../ui/seats.tsx#L7) | Button | Icon | 路径、主界面 |

## [ui/threadLedger.tsx](../../ui/threadLedger.tsx)

项目会话、运行中列表与收件箱按会话读取最新脉络。同一会话的并发读取共用请求，后续推送更新显示。

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [ThreadLedgerSummary](../../ui/threadLedger.tsx#L11) | — | LedgerDetails | 列表展示阻塞原因、验收标准条数及首条预览，悬停查看完整内容 |
| [LedgerDetails](../../ui/threadLedger.tsx#L38) | — | View、Text | 会话脉络与收件箱详情显示完整阻塞原因和逐条验收标准，缺失或空白时隐藏对应项 |

## [ui/sessionOverview.tsx](../../ui/sessionOverview.tsx)

会话脉络侧栏：实时 ThreadLedger 目标、已拍板决议、红线与坑点、代码锚点及四态产物索引

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [SessionOverviewPanel](../../ui/sessionOverview.tsx#L114) | Button | AgentMark、Empty、Icon、LedgerDetails | 主界面 · Layer 1 线程脉络（Goal/Decisions/Pitfalls/Anchors）与讨论/对比/工作流/文件产物一键跳转 |

## [ui/settings.tsx](../../ui/settings.tsx)

外观、快捷键、搜索、存储与关于

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Option](../../ui/settings.tsx#L38) | Switch | 主题排版与布局 | 路径、主界面 |
| [ThemePreviewCanvas](../../ui/settings.tsx#L301) | — | Canvas 高保真微缩窗口主题预览（斜切系统双态/浅色/深色） | 路径、主界面 |
| [LayoutPreviewCanvas](../../ui/settings.tsx#L337) | — | Canvas 高保真微缩工作台布局预览（工程三栏+终端+画布 / 专注宽屏） | 路径、主界面 |
| [Appearance](../../ui/settings.tsx#L350) | Button | ThemePreviewCanvas、SectionEyebrow | 路径、主界面 |
| [General](../../ui/settings.tsx#L384) | Button、Switch | PageHeading、Appearance、LayoutPreviewCanvas、InsetGroup、SectionEyebrow、Option | 路径、主界面 |
| [Shortcuts](../../ui/settings.tsx#L140) | Kbd | PageHeading | 路径 |
| [About](../../ui/settings.tsx#L152) | — | PageHeading | 路径 |
| [Settings](../../ui/settings.tsx#L172) | — | General、HubSection、ProvidersPanel、CapabilitiesPanel、AutoRoutingPanel、Shortcuts、About | 路径、主界面 · 单侧栏切入模式（导航集成至 Sidebar） |

## [ui/suggestions.tsx](../../ui/suggestions.tsx)

光标、命令过滤、键盘选取与取消

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [suggestions.Choices](../../ui/suggestions.tsx#L177) | Button | AgentMark、Icon、References | 路径、主界面 |

## [ui/surfaces.tsx](../../ui/surfaces.tsx)

点击拦截、弹出方向、容量环和等待状态

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [SheetShield](../../ui/surfaces.tsx#L7) | — | Overlay | 路径、主界面 |
| [Sheet](../../ui/surfaces.tsx#L11) | — | SheetShield、Overlay | 主界面 |
| [WhisperTip](../../ui/surfaces.tsx#L42) | — | Overlay | 路径、主界面 |
| [CapacityRing](../../ui/surfaces.tsx#L98) | — | Canvas | 路径、主界面、Gallery |
| [StateLine](../../ui/surfaces.tsx#L114) | Spinner | Icon | 路径、Gallery |
| [PageHeading](../../ui/surfaces.tsx#L128) | — | Icon | 路径、主界面、Gallery |
| [SectionEyebrow](../../ui/surfaces.tsx#L139) | — | — | 全站统一 11px 眉标原语 |
| [InsetGroup](../../ui/surfaces.tsx#L147) | — | SectionEyebrow | macOS 27 Golden Gate 极细线分组表面 |
| [MetricPill](../../ui/surfaces.tsx#L160) | — | — | 等宽数字状态与指标微胶囊 |
| [RiskBadge](../../ui/surfaces.tsx#L173) | — | Icon | 收件箱四级风险影响指示灯 |
| [TokenBudgetBar](../../ui/surfaces.tsx#L185) | — | — | 规则与记忆上下文 Token 预算进度条 |

## [ui/team.tsx](../../ui/team.tsx)

多候选、协作讨论、融合、选择与代码比较

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Tabs](../../ui/team.tsx#L23) | — | Segments | 路径 |
| [Answer](../../ui/team.tsx#L31) | — | TextView | 路径 |
| [ActionInput](../../ui/team.tsx#L37) | Textarea | 主题排版与布局 | 独立 · 多行追问输入 |
| [Discussion](../../ui/team.tsx#L43) | — | Icon、Answer、QuietButton、Button、ActionInput | 独立 · 讨论介入、继续或停止 |
| [Compare](../../ui/team.tsx#L94) | Card、Button | QuietButton、Answer、Tabs、Identity、FailureDetail、Evidence、Icon、InlineDiff、Button、Pin、Mixed、ActionInput | 路径 |
| [InlineDiff](../../ui/team.tsx#L263) | — | DiffView | 独立 · 内嵌代码差异的行号和选区 |
| [RoundView](../../ui/team.tsx#L271) | — | QuietButton、Icon、Discussion、Compare | 路径 |
| [ComparisonPanel](../../ui/team.tsx#L296) | Button | QuietButton、Tabs、DiffView | 路径 |

## [ui/terminal.tsx](../../ui/terminal.tsx)

停靠、拆窗、常驻隐藏保活、明暗自适应 ANSI 调色板、控制权、输出授权与中断

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Dock](../../ui/terminal.tsx#L41) | — | ProjectConsole、Window | 路径、主界面 |
| [ProjectConsole](../../ui/terminal.tsx#L83) | Button | Icon、IconButton、Button、ShellPtyPane | 路径 |
| [ShellPtyPane](../../ui/terminal.tsx#L315) | Badge | Icon、Button、Terminal | 路径 |

## [ui/turnActions.tsx](../../ui/turnActions.tsx)

恢复前差异、分叉和重新生成

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [TurnActions](../../ui/turnActions.tsx#L13) | Button | IconButton、Button、Icon、DiffView | 路径 |

## [ui/versions.tsx](../../ui/versions.tsx)

编辑原提问、路径切换与冲突提示

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Versions](../../ui/versions.tsx#L9) | Textarea | IconButton、Button | 路径 |

## [ui/workflow.tsx](../../ui/workflow.tsx)

编排、分支、节点、人工决定、运行中修改与版本

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Body](../../ui/workflow.tsx#L22) | — | 主题排版与布局 | 路径 |
| [Source](../../ui/workflow.tsx#L25) | — | Icon | 路径 |
| [FlowCards](../../ui/workflow.tsx#L37) | Card、Button | Body、Icon、FailureDetail、Pin、QuietButton | 路径 |
| [Human](../../ui/workflow.tsx#L79) | Card | Icon、QuietButton、Body、FormEntry、Button | 独立 · 工作流人工节点追问与确认 |
| [Actor](../../ui/workflow.tsx#L100) | — | QuietButton、Selector、FormEntry | 独立 · 节点模型与推理强度联动 |
| [Inspector](../../ui/workflow.tsx#L117) | — | FormEntry、QuietButton、Selector、Actor、IconButton、Body | 独立 · 节点表单、项目与输入材料 |
| [Evidence](../../ui/workflow.tsx#L214) | — | QuietButton、Pin、Button、Body、FailureDetail、RoundView、TextView | 路径 |
| [Timeline](../../ui/workflow.tsx#L255) | Button | QuietButton、Icon、Body | 路径 |
| [Impact](../../ui/workflow.tsx#L287) | — | StateLine、Body、Button | 路径 |
| [Library](../../ui/workflow.tsx#L312) | Card | Body、FormEntry、Button | 独立 · 保存模板时的名称与可用状态 |
| [Proposal](../../ui/workflow.tsx#L334) | — | Body、Button | 独立 · 执行图提案确认与进入编辑 |
| [Controls](../../ui/workflow.tsx#L350) | — | QuietButton、FailureDetail、Button、StateLine、FormEntry | 路径、主界面 |
| [FlowPanel](../../ui/workflow.tsx#L394) | Button | Selector、IconButton、Controls、Icon、Button、GraphCanvas、QuietButton、Evidence、Body、Inspector、Impact、Library、Timeline、Proposal | 路径、主界面 |

## [ui/compareView.tsx](../../ui/compareView.tsx)

并行对比验货矩阵、未决提醒条、并排 Diff、Hunk 精细混选与验证驱动语义融合

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [CompareMatrixCard](../../ui/compareView.tsx#L53) | Badge、Button、Spinner | AgentMark、Icon | 主会话内 2–3 候选验货矩阵与三出口（采纳/融合/放弃）及就差异讨论 |
| [CompareLimboBar](../../ui/compareView.tsx#L276) | Button | Icon | D12 未决态温和并行提醒条，不阻塞主对话继续发送 |
| [CompareDetailPanel](../../ui/compareView.tsx#L349) | Button、Checkbox、Textarea | Segments、AgentMark、Empty、Icon、DiffView | 右侧工作面板并排 Diff、重新验货、Hunk 混选与 D9 主厨语义融合 |

## [ui/discussionRoom.tsx](../../ui/discussionRoom.tsx)

多 Harness 讨论室缩略卡、右侧 2A 空间排布讨论室、争议黑板、代码证据锚点与实时插话抢占

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [DiscussionCompactCard](../../ui/discussionRoom.tsx#L67) | Button、Spinner | AgentMark、Icon | 主会话实时讨论缩略卡、右侧展开时动态退让为紧凑锚点与一键权衡拍板 |
| [DiscussionRoomPanel](../../ui/discussionRoom.tsx#L385) | Button、Textarea | AgentMark、Button、Empty、Icon、Canvas | 右侧 2A 讨论室（AI 居左带主持/锚点、人居右抢占）、底部滚动柔化渐变、折叠争议黑板与实时插话 |

## [ui/flowControls.tsx](../../ui/flowControls.tsx)

实时结构化活动流、沙盒自动放行切换、静默排队胶囊、回合事后升级三连与三态回滚

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [LiveActivityStrip](../../ui/flowControls.tsx#L30) | Button、Spinner | Icon | 去盒化折叠实时活动流与 D11 沙盒自动放行一键切换 |
| [SilentQueueBar](../../ui/flowControls.tsx#L167) | Button | IconButton | D7 静默排队连体托盘行与「立即引导」/移除 |
| [TurnEscalationBar](../../ui/flowControls.tsx#L273) | Button | Icon | D2 回合底部升级入口与 D13 三态回滚（活跃前沿常驻、历史静默悬停显露） |
| [AutoMemoryToast](../../ui/flowControls.tsx#L497) | Button | Icon、IconButton | D14 后台静默记住微提示行（连体托盘内 1 键撤销 / 查看） |
| [IntentShapeBar](../../ui/flowControls.tsx#L583) | Button | IconButton | D1 极轻内联形态建议行（连体托盘内自然语言 + 个人编排习惯记忆） |
| [ComposerAttachedTray](../../ui/flowControls.tsx#L735) | — | AutoMemoryToast、IntentShapeBar、SilentQueueBar | 输入框顶部单一连体附属托盘，收敛底部多条独立横幅 |

## [ui/livingPlan.tsx](../../ui/livingPlan.tsx)

自然语言活计划草案卡、工作流折叠进度条与单步产物下钻及断点续跑

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [LivingPlanCard](../../ui/livingPlan.tsx#L72) | Button、Input | AgentMark、Icon、IconButton | D10 会话流内活计划卡：原地编辑步骤名、新增/移除步骤、换执行者、一步确认开跑与画布展开 |
| [WorkflowCompactProgress](../../ui/livingPlan.tsx#L204) | Button、Spinner | Icon | 主会话内工作流折叠进度条与单步下钻入口 |
| [WorkflowStepPanel](../../ui/livingPlan.tsx#L514) | Button | Empty、Icon、TextView | 右侧工作流步骤产物（NodeArtifact）下钻与一键断点续跑 |
| [LivingPlanSourcePanel](../../ui/livingPlan.tsx#L868) | Button、Textarea | AgentMark、Icon、IconButton | 4A 活计划可视化拓扑与双向同步 YAML 源码编辑器 |

## [ui/workspaceDock.tsx](../../ui/workspaceDock.tsx)

输入框底舱托盘：项目切换、Git 分支与官方状态图标、工作树与权限

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [GitBranchMark](../../ui/workspaceDock.tsx#L12) | — | Icon | 路径、主界面 |
| [ProjectControl](../../ui/workspaceDock.tsx#L46) | Button | Icon、Sheet | 路径、主界面 |
| [BranchControl](../../ui/workspaceDock.tsx#L115) | Button、Input | GitBranchMark、Icon、IconButton、Sheet | 路径、主界面 |
| [WorktreeControl](../../ui/workspaceDock.tsx#L214) | Button | Icon、Sheet | 路径、主界面 |
| [WorkspaceDock](../../ui/workspaceDock.tsx#L280) | — | ProjectControl、BranchControl、WorktreeControl、Permission | 路径、主界面 |

## [playground/App.tsx](../../playground/App.tsx)

搜索、外观、宽度、状态与重置

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Sidebar](../../playground/App.tsx#L39) | Input、Button | Icon、IconButton、Window、Playground、Image | Gallery |
| [Choice](../../playground/App.tsx#L85) | — | Segments | Gallery |
| [Toggle](../../playground/App.tsx#L90) | Switch | 主题排版与布局 | Gallery |
| [Events](../../playground/App.tsx#L98) | — | Icon | Gallery |
| [Playground](../../playground/App.tsx#L118) | Button | Sidebar、Icon、Choice、IconButton、QuietMotion.Provider、Preview、Events、Button、Toggle | Gallery |

## [playground/ControlSamples.tsx](../../playground/ControlSamples.tsx)

菜单、模型、引用、审批、容量与版本

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [MenuSample](../../playground/ControlSamples.tsx#L16) | Button | Icon、NavigationMenu | Gallery |
| [Menus](../../playground/ControlSamples.tsx#L40) | — | MenuSample、Button、Overlay | Gallery |
| [Strips](../../playground/ControlSamples.tsx#L63) | — | Segments、Icon | Gallery |
| [Reference](../../playground/ControlSamples.tsx#L85) | — | IconButton、ObjectPreview、Button | Gallery |
| [Search](../../playground/ControlSamples.tsx#L105) | Button | Icon、Button、SearchPanel | Gallery |
| [Composition](../../playground/ControlSamples.tsx#L165) | InputGroup、Textarea、InputGroupAddon | Segments、Icon、CapacityRing、StateLine | Gallery |
| [Approvals](../../playground/ControlSamples.tsx#L185) | — | PageHeading、StateLine、Button | Gallery |
| [Versions](../../playground/ControlSamples.tsx#L206) | — | PageHeading、StateLine、Button | Gallery |
| [ControlSamples](../../playground/ControlSamples.tsx#L222) | — | Menus、Strips、Reference、Composition、Approvals、Versions、Search | Gallery |

## [playground/Preview.tsx](../../playground/Preview.tsx)

主题色板、状态示例、画布与预览背景

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Palette](../../playground/Preview.tsx#L14) | — | 主题排版与布局 | Gallery |
| [Example](../../playground/Preview.tsx#L35) | — | Icon、StatusMark、Button、IconButton | Gallery |
| [Preview](../../playground/Preview.tsx#L77) | — | ControlSamples、Palette、Specimens、Example、Canvas | Gallery |

## [playground/Specimens.tsx](../../playground/Specimens.tsx)

工作流、执行状态、审批控件与差异预览

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [Specimens](../../playground/Specimens.tsx#L29) | Input、Button | Icon、PhaseMark、Modes、RunViews、Segments、Identity、OptionRow、Button、NodeFace、Transcript、SwitchRow、DiffView | Gallery |
| [Specimens.Modes](../../playground/Specimens.tsx#L35) | — | Segments | Gallery |

## [ui/rollback.tsx](../../ui/rollback.tsx)

从已完成轮次的回滚菜单进入。确认前核对预览，完成后使用实际回执。窗口级弹框在删除轮次或切换到分支会话后保留结果。

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [RollbackDialog](../../ui/rollback.tsx#L70) | AlertDialog、AlertDialogContent、AlertDialogHeader、AlertDialogTitle、AlertDialogDescription、AlertDialogFooter、AlertDialogCancel、AlertDialogAction | TurnEscalationBar、ExternalActions | 三种模式、取消、错误重试、确认和回执 |
| [ExternalActions](../../ui/rollback.tsx#L36) | — | Scroll、Text | 列出无法自动撤回的外部操作，标明结果未确认及无记录状态 |

## [ui/mergeVerification.tsx](../../ui/mergeVerification.tsx)

合入验证在「设置 → 安全护栏」按工作区保存。会话差异显示独立任务的补丁，失败时保留原有选择并展示可复制的验证日志。工作流在收件箱与对话中提供相同的决定，强制合入需要再次确认。取消确认会返回原有选项，取消合入才会拒绝工作流请求。

| 组件 | Longbridge | 业务组件与宿主 | 本轮核对 |
|---|---|---|---|
| [MergeVerificationSetting](../../ui/mergeVerification.tsx#L24) | Field、FieldContent、FieldLabel、FieldDescription、Switch、Button | PolicyGuardrailsPanel | 按工作区读取、保存、读取失败重试 |
| [MergeLog](../../ui/mergeVerification.tsx#L70) | — | Scroll、Text | 多行纯文本、选择复制、空日志 |
| [MergeGateActions](../../ui/mergeVerification.tsx#L88) | Button、AlertDialog | AttentionDetail、InlineAttentionCard | 取消、AI 修复、强制合入二次确认 |
| [PatchMergeRecovery](../../ui/mergeVerification.tsx#L137) | AlertDialog、Button | MergeLog | 候选采纳、补丁与片段的原始范围、独立修复 |
| [SessionPatchPreview](../../ui/mergeVerification.tsx#L208) | Checkbox、Button | DiffView、Scroll | 显示完整差异、选择代码片段、应用补丁 |
