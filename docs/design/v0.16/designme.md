# Legato 0.16.1 · DesignMe 组件研究与取舍

[设计系统](foundations.md) · [反查 Legato 组件](components.md) · [动效](motion.md) · [验收](playground.md)

调研快照为 2026 年 12 月 17 日。按 [DesignMe 组件库](https://designme.dev/library)、[公开目录](https://designme.dev/llms.txt)与[站点地图](https://designme.dev/sitemap.xml)的顺序编排，逐项查看页面说明、示例代码、样式和交互脚本。每个名称链接到原始演示。表中最后一列是 Legato 的设计建议，尚未做原生实测。

**取舍**　47 项重点参考、7 项取局部、1 项储备，另有 3 个整页模板。重点表示设计价值，交付顺序以[组件阶段](components.md)为准。

## 先比较五个细节

1. 打开[深色 Studio 模型菜单](https://designme.dev/components/model-picker?style=studio&theme=dark)，移动指针后换方向键。观察悬停、已选勾与触发器文字分别在何时改变。
2. 对比 [Soft](https://designme.dev/components/composer?style=soft) 和 [Studio](https://designme.dev/components/composer?style=studio) 的工具行。观察附件失败、正文增高、菜单展开是否推动其他操作。
3. 在审批队列中处理一项。区分「这一行去了哪里」与「下一次回车会提交什么」。Legato 保留回执，下一项必须由用户主动选择。
4. 对照计划卡、并行执行和运行抽屉。小任务以对话内步骤为主，复杂任务再显示嵌套调用、时间和材料。
5. 用键盘和减少动态效果设置重复路径，参考[键盘及触控说明](https://designme.dev/docs/accessibility)。原库的文件树等场景仍需自行补足键盘验证。

## 对话与输入

| 编号与原始演示 | 取舍 | 重点观察 | Legato 用法与边界 |
| --- | --- | --- | --- |
| D01 [Live answer](https://designme.dev/components/live-answer) | 重点 | 正文流式增长，文内编号关联来源 | 会话正文留在主平面，工具活动折成一行。上翻时新片段不推走旧消息 |
| D02 [Composer](https://designme.dev/components/composer) | 重点 | 正文、附件、目标和操作条共享输入区域 | 弹层翻向避让字标，工具栏状态变化保留光标和发送按钮。附件读取失败就地重试 |
| D03 [Answer action bar](https://designme.dev/components/answer-action-bar) | 重点 | 版本、复制与后续动作共用一条横栏 | 复制图标原位变勾，重新生成保留版本。撤销文件放入带后果说明的操作 |
| D04 [Response versions](https://designme.dev/components/response-versions) | 重点 | 版本页码与正文一起更新，生成时保留高度 | 锚定提问行切换长短回答。翻页只查看，不恢复目录 |
| D05 [Model picker](https://designme.dev/components/model-picker) | 重点 | 当前模型和强度在入口可见，行内说明限制 | 单选看模型，多选看逐实例配置。能力缺失给原因，速度及价格缺少依据时省略 |
| D06 [Attachment tray](https://designme.dev/components/attachment-tray) | 重点 | 整块可拖放，文件行分开显示读取、结果和错误 | 同名文件标出上级目录。导入状态与本机材料来源一致，不能暗示已上传 |
| D07 [Feedback sheet](https://designme.dev/components/feedback-sheet) | 重点 | 快捷理由与补充说明在原位置展开 | 拒绝候选或请求修改时保留理由。取消回到同一回答，不自动发给外部服务 |

## 执行状态

| 编号与原始演示 | 取舍 | 重点观察 | Legato 用法与边界 |
| --- | --- | --- | --- |
| D08 [Thinking](https://designme.dev/components/thinking) | 重点 | 步骤沿一条线递进，重试和完成有不同标记 | 用真实执行事件更新当前行。成功收起，有阻塞保留解决入口 |
| D09 [Reasoning trail](https://designme.dev/components/reasoning-trail) | 重点 | 把计划、记录、来源、修改折在同一标题下 | 只呈现执行者公开的记录，区分计划与实际动作 |
| D10 [Parallel agents](https://designme.dev/components/parallel-agents) | 重点 | 独立轨道、交接方向与各自状态 | 全程保留 A 至 D。独立比较无交接线，真实传递时才标注交接对象 |
| D11 [Delegation tree](https://designme.dev/components/delegation-tree) | 重点 | 父任务可折叠，子任务保留独立状态 | 子执行者错误向父级汇总，多上游依赖仍在图中显示 |
| D12 [Approval queue](https://designme.dev/components/approval-queue) | 重点 | 审批、运行、完成状态变化时列表跟随对象 | 收件箱只计待用户处理的组。活动承接运行和完成，详情保留刚提交的回执 |
| D13 [Trace view](https://designme.dev/components/trace-view) | 重点 | 嵌套调用共享时间轴，可查看输入输出 | 放入执行详情，定位耗时工具。没有精确时间的数据用有序列表 |
| D14 [Web search](https://designme.dev/components/web-search) | 重点 | 检索词、打开的页面、引用形成可回查路径 | 仅在执行者报告时标注已读、跳过或改写。未报告时保留来源与链接 |
| D15 [Agent run timeline](https://designme.dev/components/agent-run-timeline) | 重点 | 不同步骤在同一时间轴呈现重叠与重试 | 工作流运行记录保留每次尝试，按节点定位失败。不得伪造并发跨度 |
| D16 [Context meter](https://designme.dev/components/context-meter) | 重点 | 小圆环打开分段占用和材料详情 | 显示各实例的估算、未知容量与压缩范围。固定材料归入原分类，避免重复计数 |
| D17 [Run cost](https://designme.dev/components/run-cost) | 局部 | 累计消耗与上限在一条刻度上比较 | 额度与 Token 分开。仅在工具提供相应数据和控制能力时显示费用或上限 |
| D18 [Toast stack](https://designme.dev/components/toast-stack) | 重点 | 新通知折叠成一叠，聚焦或悬停展开 | 后台事件按任务归组，展开不抢正文焦点。审批留在收件箱 |
| D19 [Toast](https://designme.dev/components/toast) | 重点 | 同一条提示随任务变化，失败可在原位修复 | 保存、导入和后台运行复用通知身份。持续错误在原对象也可找到 |
| D20 [Status pill](https://designme.dev/components/status-pill) | 重点 | 一个图标、一句状态，等待时可接一个动作 | 侧栏只露关键状态。变更文案时标题对齐，暂停与失败有独立文案 |
| D21 [Step loader](https://designme.dev/components/step-loader) | 重点 | 当前步和分段轨道可展开成完整清单 | 已知步骤才显示分母。任务清单、运行进度与验收证据分开展示 |
| D22 [Thinking states](https://designme.dev/components/thinking-states) | 重点 | 小型图形与稳定文字组合，提供多种候选表现 | 选定一种品牌运行标识。减少动态效果时只留图形与动词 |

## 审批与决策

| 编号与原始演示 | 取舍 | 重点观察 | Legato 用法与边界 |
| --- | --- | --- | --- |
| D23 [Plan review](https://designme.dev/components/plan-review) | 重点 | 可编辑的计划原位开始跟踪，已确认步骤保留位置 | 主执行者草案可改、跳过或转工作流。批准计划不替代写入授权 |
| D24 [Permission gate](https://designme.dev/components/permission-gate) | 重点 | 权限对象、范围、有效期与允许数量并列 | 按行标识工作目录及影响。逐项允许或拒绝，未选择的继续等待 |
| D25 [Decision prompt](https://designme.dev/components/decision-prompt) | 重点 | 多问逐题作答，最后展示选择摘要 | 保留上一步答案与补充文字。回车选择和提交决定分离，可在请求内追问 |
| D26 [Action cards](https://designme.dev/components/action-cards) | 重点 | 每张行动建议展示对象、后果和一项主要操作 | 验收缺证据时提示补测，审查失败时只重试缺席方。空白会话不铺建议卡 |
| D27 [Inline text diff](https://designme.dev/components/inline-text-diff) | 重点 | 改动落在原文位置，逐处出现处理工具 | 记忆和文案显示词级变化。代码按版本及差异块操作，保留与写入分离 |

## 来源与输出

| 编号与原始演示 | 取舍 | 重点观察 | Legato 用法与边界 |
| --- | --- | --- | --- |
| D28 [Terminal stream](https://designme.dev/components/terminal-stream) | 重点 | 命令、工作目录、退出码固定，长输出收起保留尾部 | 消息内展示日志摘录，能展开原文和首个错误。交互终端保留控制权与中断 |
| D29 [Citation hover card](https://designme.dev/components/citation-hover-card) | 重点 | 悬停、聚焦和点击都能查看原文片段，预览自动翻向 | 文件行、引用回答与证据统一预览。版本失效显示原版本与最新版本入口 |
| D30 [Source stack](https://designme.dev/components/source-stack) | 重点 | 来源合并为图标和计数，展开后按类别筛选 | 上下文和验收证据共用来源列表，过滤后仍保留正在看的对象 |

## 工作空间

| 编号与原始演示 | 取舍 | 重点观察 | Legato 用法与边界 |
| --- | --- | --- | --- |
| D31 [Tool rail](https://designme.dev/components/tool-rail) | 重点 | 工具按用途分组，方向键切换，当前工具独立标记 | 画布只保留选择、平移、连线等实际工具。编辑文字时停止画布快捷键 |
| D32 [Zoom bar](https://designme.dev/components/zoom-bar) | 重点 | 视图比例和适合窗口放在画布边缘 | 缩放围绕当前对象。图编辑撤销与对话撤销区分，禁用状态说明原因 |
| D33 [Run drawer](https://designme.dev/components/run-drawer) | 重点 | 可调高度的抽屉切换步骤、日志与数据 | 工作流区域内折叠为运行摘要，切页保留运行和节点。避免盖住独立终端 |
| D34 [Command palette](https://designme.dev/components/command-palette) | 重点 | 命令分组、匹配高亮、快捷键与显式提问入口 | ⌘K 稳定保留选中项。输入搜索本身不派发给执行者 |
| D35 [Team memory](https://designme.dev/components/team-memory) | 重点 | 每条记忆带来源，按类型过滤，在原位修订 | 标明生效层级与共享范围，用户级推断需确认。编辑可查原始依据 |
| D36 [Tools and connections](https://designme.dev/components/tool-connections) | 重点 | 连接、测试、权限和故障恢复聚在同一行 | 执行者、技能和 MCP 共享行布局。已安装、已登录、可调度分别标明 |
| D37 [Knowledge sources](https://designme.dev/components/knowledge-sources) | 重点 | 材料按来源展示准备进度、最近同步与失败修复 | 上下文资料区只显示真实材料状态。来源更新后明确选择旧快照或重新核对 |
| D38 [Recurring jobs](https://designme.dev/components/recurring-jobs) | 重点 | 触发条件、最近结果、下次运行与启停同列 | 定时规则显示下次时间，事件规则显示触发条件。暂停与补跑策略可查 |
| D39 [File explorer](https://designme.dev/components/file-explorer) | 重点 | 目录提示子项改动，文件以字母标示变化 | 文件、Diff 与 Git 统一路径和变更标志。支持只看修改及键盘展开 |

## 图表与数据

| 编号与原始演示 | 取舍 | 重点观察 | Legato 用法与边界 |
| --- | --- | --- | --- |
| D40 [Line chart](https://designme.dev/components/line-chart) | 局部 | 当前周期和对照周期共用刻度，指针读取具体值 | 已有统计面板按需比较，缺失时段留空。主会话省略常驻图表 |
| D41 [Health score](https://designme.dev/components/health-score) | 局部 | 总体结论可下钻到具体因素和处理动作 | 诊断展示安装、登录、能力和修复入口。验收靠逐项证据，避免主观总分 |
| D42 [Stat cards](https://designme.dev/components/stat-cards) | 局部 | 数字、单位、变化方向统一对齐，无操作的统计不出现按钮反馈 | 自动化或诊断摘要区显示已知实际计数，不引入新的首页仪表盘 |

## 日期与切换

| 编号与原始演示 | 取舍 | 重点观察 | Legato 用法与边界 |
| --- | --- | --- | --- |
| D43 [Date picker](https://designme.dev/components/date-picker) | 重点 | 快捷日期、键盘选日、文本输入互相对应 | 自动化时间选择显示本地时区和解读后的日期，歧义需确认 |
| D44 [Segmented control](https://designme.dev/components/segmented-control) | 重点 | 互斥选项共享一个随标签宽度移动的底块 | 强度、查看模式、工作流页签共享控件。多选名单仍使用逐行勾选 |
| D45 [Event calendar](https://designme.dev/components/event-calendar) | 储备 | 拖动日程，调整时间时保持刻度和归属 | 留作未来任务日历的参考，0.16 不新增日历 |
| D46 [Meeting card](https://designme.dev/components/meeting-card) | 局部 | 同一对象从即将开始到结束，阶段和主动作一起变化 | 提取状态转换用于定时任务，保留运行历史。无需引入会议场景 |

## 表单与输入

| 编号与原始演示 | 取舍 | 重点观察 | Legato 用法与边界 |
| --- | --- | --- | --- |
| D47 [Tooltip](https://designme.dev/components/tooltip) | 重点 | 首次停留后出现，连续扫过相邻按钮快速替换 | 图标说明写动作与快捷键，重要风险直接可见。可操作预览另开焦点区域 |
| D48 [Search input](https://designme.dev/components/search-input) | 重点 | 最近结果、作用域与动态筛选共用列表 | 项目、会话、消息分组。保留仍匹配的选项，旧查询不覆盖新结果 |
| D49 [Form](https://designme.dev/components/form) | 重点 | 标明哪些字段由执行者草拟，字段错误贴近输入处 | 自动化与验收表单保留人工修改，提交前展示生效范围，不自动启用 |

## 协作

| 编号与原始演示 | 取舍 | 重点观察 | Legato 用法与边界 |
| --- | --- | --- | --- |
| D50 [Banner](https://designme.dev/components/banner) | 局部 | 一个原因、主要行动和次要链接组织成窄提示 | 后台服务停止等全局情况给出恢复操作。普通完成消息不占据顶部 |
| D51 [Comments](https://designme.dev/components/comments) | 重点 | 评论固定在上下文对象下，回复缩进，解决后可回看 | 代码行评论绑定版本。换行或改版后保留旧位置，明确追问与请求修复 |
| D52 [Notifications](https://designme.dev/components/notifications) | 重点 | 更新按时间排列，未读标记与过滤独立 | 活动内查看进度和完成。全部已读不改变待处理计数 |
| D53 [Profile menu](https://designme.dev/components/profile-menu) | 重点 | 身份、工作空间和主题分组，退出恢复焦点 | 有第二个空间才显示切换入口。无账号可用，主题仍支持跟随系统 |
| D54 [Context menu](https://designme.dev/components/context-menu) | 重点 | 边缘翻向、快捷键、危险动作确认和子菜单 | 标准右键保留系统行为，业务菜单统一对齐与危险操作层级 |

## 限制设置

| 编号与原始演示 | 取舍 | 重点观察 | Legato 用法与边界 |
| --- | --- | --- | --- |
| D55 [Set limit](https://designme.dev/components/set-limit) | 局部 | 精确输入和拖动共用数值，明确触发上限的后果 | 用于修复轮次限制。实际额度不可控时不显示预算自动暂停 |

## 应用模板

| 编号与原始演示 | 取舍 | 重点观察 | Legato 用法与边界 |
| --- | --- | --- | --- |
| T01 [Sales CRM](https://designme.dev/templates/sales-crm) | 模板 | 列表选择、详情预览、草稿处理与局部回执 | 收件箱、项目和自动化保留筛选与滚动。窄屏切详情后可回原行 |
| T02 [Workflow editor](https://designme.dev/templates/workflow-editor) | 模板 | 节点属性、试运行、步骤日志、历史及版本一起联动 | 保留左侧主会话。工作面板内查看运行快照，编辑下一版时保留当前运行 |
| T03 [Whiteboard](https://designme.dev/templates/whiteboard) | 模板 | 平移缩放、对象定位、连线与跟随模式共享视野 | 从文件返回原节点，用户手动操作打断自动跟随。键盘可沿步骤定位 |

## 哪些地方必须自己设计

- 跨执行者交接涉及原文完整度、权限与文件版本。D05 和 D16 能解释能力与容量，接管前仍要核对尚在进行的动作。
- 查看、追问、采纳、融合、合入分别表达不同意图。D10 和 D27 共同服务比较界面，任何预览都不默认改写目录。
- 会话分支、历史检查点、终端控制、跨版本审查需要自己的恢复与回执规则。D04、D28、D51 只解决其中一部分展示问题。

## 使用方式

[主题说明](https://designme.dev/docs/theming)和[公共样式](https://designme.dev/components/assets/core.css)用于比较比例、颜色与层级。[共享交互脚本](https://designme.dev/components/assets/core.js)用于分析列表身份、焦点与尺寸变化。Web 演示中的模拟进度、指针和自动播放不进入产品。样板用 Native Shell 表达行为，保留 Legato 字标和已有图标来源。如后续采用第三方代码或素材，查阅对应的 [LICENSE](https://github.com/bydesignme/designme-dev/blob/main/LICENSE) 与 [NOTICE](https://github.com/bydesignme/designme-dev/blob/main/NOTICE.md)，分别记录使用范围。
