# Harness 发现与接入验证

[文档首页](../README.md) · [输入框](../design/composer.md) · [上下文交接](context.md) · [验证清单](../product/decisions.md)

**已确认目标**　R03–R06、R17、R35。目标覆盖七类工具，用户只装客户端或只装 CLI 都应能被识别。优先复用已经安装且可授权的入口。尽可能保留原生能力，不要求配置新的供应商密钥。

## 0.7 接入状态

2026 年 12 月 16 日，macOS 版将七类入口与用户添加的 ACP 执行者放在同一个本机注册表。发现只查找程序，点击「检查连接」才启动对应的协议检查。可以在[版本验收记录](../product/v0.7.md)逐项核对安装样本、会话创建和在线推理的区别。

## 额度来源

「重新检测」只查找本机入口。打开内置工具详情时会检查过期的连接信息，也可点「重新检查」立即刷新。额度最多显示三分钟，单个周期到达重置时间后会提前隐藏。查不到额度时列表留空，具体原因见「检查日志」。额度查询失败不改变连接结果。

| 工具 | 查询条件 | 可显示的数据 |
| --- | --- | --- |
| Codex | ChatGPT 登录，App Server 支持 `account/rateLimits/read` | 套餐周期和独立限额组 |
| Claude Code | Claude 订阅，SDK 与 CLI 支持 `get_usage` | 五小时、每周、各模型和额外用量的剩余比例 |
| Antigravity | Google 登录，[agy usage --json](https://antigravity.google/docs/cli/commands/usage/) 可用 | 各模型组共享的五小时和每周额度 |
| OpenCode | Go 订阅，`OPENCODE_GO_API_KEY` 或 `OPENCODE_API_KEY` | Go 的五小时、每周和每月额度 |
| Kimi Code | `KIMI_CODE_API_KEY`，默认使用 `api.kimi.com`，国际站可设 `KIMI_CODE_BASE_URL=https://api.kimi.ai/coding/v1` | 账户提供的周期和月度总额度 |
| DSH | `DEEPSEEK_API_KEY` | [DeepSeek 余额](https://api-docs.deepseek.com/api/get-user-balance)，按人民币或美元分别显示 |
| Pi | `get_state` 指向上面三个 API 服务之一，地址及对应密钥可用 | 当前服务商的额度或余额 |

API 查询使用 Legato 进程已有的环境变量，只请求对应的官方地址。详情标注密钥所属服务，密钥对应的账户可能与 CLI 登录账户不同。Legato 不从浏览器或本地认证文件提取密钥，也不会根据聊天记录估算剩余额度。

## 早期证据与缺口

2026 年 12 月 15 日在 macOS arm64 上，七类工具、八个入口均返回协议响应。四类工具使用隔离安装样本。模拟服务验证了 Claude Code 与 Codex 的短原文往返、测试 PNG 传递及问答回传。Claude Code 与 Codex 已通过短文本在线往返。其余工具的在线行为、客户端单装、分发授权与其他平台仍待验证。见 [进程架构及验证范围](sdk-bridge.md)。

| 目标 | 可从哪条官方路径开始 | 优先排除的风险 |
| --- | --- | --- |
| Codex / ChatGPT | [Codex App Server](https://learn.chatgpt.com/docs/app-server) 涵盖线程、轮次、审批和事件 | 分别验证独立 CLI 与客户端所提供的可用入口。识别到 ChatGPT 并不意味着能操控任意 ChatGPT 聊天 |
| Claude Code | [会话与恢复](https://code.claude.com/docs/en/agent-sdk/sessions) 与 [官方认证说明](https://code.claude.com/docs/en/legal-and-compliance) | 验证实际安装下的授权方式、历史追加、权限请求、长会话压缩和暂停期间追问 |
| Antigravity | [agy acp](https://antigravity.google/docs/cli/acp/) 在隔离环境握手成功，建会要求认证 | 单次运行退出后如何继续、如何中断、是否支持双向请求，单装桌面版能否调用 |
| OpenCode | [OpenCode API](https://opencode.ai/docs/build/api) 提供会话、派发消息和分支操作 | 服务发现与认证、版本差异、项目目录归属和交互事件 |
| Pi | [RPC Mode](https://docs.pi.dev/latest/rpc) 说明如何经标准输入输出驱动常驻子进程 | 验证执行完成边界、能力扩展、重连后的历史恢复和取消 |
| DSH | 本版按 [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness) 评估，官方仓库给出 `dsh` 及插件体系 | 确认目标发行版与入口，验证事件、权限、历史与插件差异，避免同名命令误判 |
| Kimi Code | [新版 Kimi Code CLI ACP](https://moonshotai.github.io/kimi-code/en/reference/kimi-acp) 可双向通信，隔离样本建会要求认证 | 分开检查 CLI 协议版本、用户交互事件和仅安装桌面客户端的路径 |

## 建议发现流程

1. 按操作系统枚举常规应用安装位置、已登记应用和可执行搜索路径。支持用户手动指定位置。移动端优先查询授权电脑报告的目标。
2. 先读取身份和版本信息，识别别名、符号链接及客户端内置入口。未经确认的未知文件不直接执行。发现阶段不扫描用户历史对话或读取令牌。
3. 以「设备 + Harness 家族」合并重复来源，保留每个候选版本与来源。仅在有受支持接口时探测协议和授权状态。可配置来源优先级仍待设计。
4. 首次实际使用前核验当前入口和目标任务是否匹配。设备离线、登录失效、更新或来源切换后刷新能力。未验证的能力显示未知。
5. 切换来源会改变权限、执行位置或上次会话可见性时先展示变化，不自动跳到另一台机器。

## 适配器应该回答什么

| 能力 | 需要返回的事实 | 不能满足时的表现 |
| --- | --- | --- |
| 发现与连接 | 家族、来源、版本、设备、协议和连接状态 | 区分未发现、已发现但连接受限、需登录和设备离线 |
| 原生配置 | 可列出的模型、参数、技能、命令、工具及权限能力 | 未知项不伪造默认支持，原生专属配置不跨目标照搬 |
| 上下文 | 能否恢复线程、传入原始角色、工具结果与附件，是否能估计容量 | 对仅文本载入和缺失内容作明确说明 |
| 任务控制 | 流式事件、原生轮次、最终结果、中断和恢复 | 无回执时保留未知状态，不能显示「已停止」 |
| 人工交互 | 问题类型、可选项、原生请求标识、答复方式和暂停中追问能力 | 无法结构化答复时明确限制，不把普通文字当作审批 |
| 文件能力 | 实际目录、读取或写入范围、隔离机制和产物引用 | 不支持隔离时阻止有冲突的并行写入 |

## 接入验收记录建议

每个组合记录系统与架构、工具版本、安装来源、登录前后、所选模型、接口版本、实际事件、失败原因和证据日期。分别报告**发现、可调用、原文交接、工具交互、工作区写入、重连**，不用一个勾覆盖全部能力。

[Runtime 0.1 在线验收](runtime.md) 已验证 Claude Code → Codex → Claude Code 三轮短对话。切回后能够同时引用原线程和中间一轮的信息。未登录的设备要能解释如何恢复连接，另一台机器已登录不能成为复制凭证的理由。
