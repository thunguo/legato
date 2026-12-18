# Legato 产品文档 V1.0

2026 年 12 月 17 日　·　产品定义与验收基线

先读 [产品需求文档](PRD.md)。它定义了从一次普通对话到多工具协作、图执行、审批和后台自动化的完整体验。**V1.0 指文档版本。** [项目运行说明](../README.md) 包括 Native Shell 的 macOS 客户端及 [独立运行服务](architecture/runtime.md)。本文档不代表产品已经发布。

[当前客户端 0.21.0](macos.md) · [0.10 代码交付](product/v0.10.md) · [0.9 引用、审查与编辑器](product/v0.9.md) · [0.8 工作空间与验收](product/v0.8.md) · [0.4 工作流与验收](product/v0.4.md) · [0.5 上下文与记忆](product/v0.5.md) · [0.6 自动化与验收](product/v0.6.md)

## 如何使用

| 要回答的问题 | 阅读顺序 |
| --- | --- |
| 产品服务谁，边界在哪里 | [定位](product/vision.md) → [术语](product/glossary.md) → [信息架构](product/information-architecture.md) |
| 哪些行为已经确认 | [需求与验收](product/requirements.md) → [跨模块验收场景](product/acceptance.md) |
| 哪些问题还要决定或实验 | [产品决策与工程验证](product/decisions.md) |
| 普通聊天和协作如何衔接 | [会话](design/session.md) → [输入区](design/composer.md) → [工作流](design/workflow.md) |
| 首次启动、项目和后台任务 | [本地开始与项目](design/project.md) → [独立运行与自动化](architecture/runtime.md) |
| 不回原会话如何处理决定 | [收件箱](design/inbox.md) → [移动端](design/mobile.md) |
| macOS 用什么检验视觉与交互 | [视觉规范](design/design-system.md) → [窗口布局](design/layout.md) |
| 如何验证接入和交接 | [职责划分](architecture/overview.md) → [Harness 接入](architecture/harness.md) → [上下文](architecture/context.md) |
| 实时文字和工具调用怎么接 | [实时文字与工具](architecture/live.md) |
| Rust 和 Node.js 各自负责什么 | [架构决定与协议实验](architecture/sdk-bridge.md) |
| 执行状态、文件与设备如何协作 | [调度与交互信道](architecture/orchestration.md) → [工作区](architecture/workspace-sync.md) → [云端边界](architecture/cloud.md) |

## 状态与变更规则

- **已确认需求** 使用 R 编号。产品承诺以需求表为准，主文档提供情境和解释。R01–R18 保留原编号，新增 R19–R80 覆盖后续讨论。
- **待决问题** 使用 Q 编号。已解决部分保留来由，未决表只列剩余问题。建议默认值、画面位置和原型取舍不自动升级为已确认需求。
- **待实测假设** 使用 V 编号。交互演示、真实 Harness、本机后台及跨设备实测分别记录。在取得证据前不把候选接口当成完整兼容。
- **工程建议** 说明实现需保留的事实和验证边界。[ADR 001](architecture/sdk-bridge.md) 记录已确认的进程边界。具体数据模型、通信格式、同步与加密协议仍待验证。

## 0.21 对话与任务 · macOS 构建 34

[会话、多 Harness 与自然语言拟定](product/v0.21.md) · [本机使用说明](macos.md)

## 0.20 体验收敛 · macOS 构建 33

[产品走查与全局取舍](product/v0.20.md) · [六条验收路径](STORIES.md) · [界面用词建议](GLOSSARY.md)。

## 0.19 任务执行与成果交付 · macOS 构建 32

[版本说明与验收](product/v0.19.md)涵盖普通对话自动形成任务、项目级执行规范及对话、执行、交付三种深度。首条验收路径检查自主执行的真实回执能否用于逐项验收。见 [R78–R80](product/requirements.md)、[Q45–Q47 和 V50–V53](product/decisions.md) 与 [BG–BJ](product/acceptance.md)。

## 0.18 委派、决定与自主执行 · macOS 构建 31

[版本说明与验收结果](product/v0.18.md)说明主 Harness 如何委派、用户决定如何生效与替代，以及 Session 和 Workflow 共用的自主执行策略。对应 [R75–R77](product/requirements.md)、[Q42–Q44 和 V46–V49](product/decisions.md)、[验收 BC–BF](product/acceptance.md)。

## 0.17.1 跨执行者的任务接续 · macOS 构建 29

[版本说明与验收结果](product/v0.17.md)涵盖同一会话中的多个任务、选中对象自动引用、执行者按权限查回历史。对应 R72–R74、Q39–Q41 和[验收场景 AY–BB](product/acceptance.md)。

## 0.16.1 对话与工作台交互 · macOS 构建 27

[版本说明](product/v0.16.md)涵盖输入区、执行者配置、分项决策、画布和终端。[设计基准](design/v0.16/foundations.md)与[原生验收路径](design/v0.16/playground.md)分别记录设计意图和实测边界。

## 0.15 代码审查与成果验收 · macOS 构建 25

[逐块保留与撤销、多方审查和任务验收标准](product/v0.15.md)对应 R69–R71。见[验收场景 AU–AX](product/acceptance.md)。[升级说明](macos.md)涵盖结构 15 和旧库备份。

## 0.14 任务连续性与可靠接力 · macOS 构建 23

[接管策略、多条消息排队和会话清单](product/v0.14.md)说明 R66–R68 的使用方式、执行边界与[验收场景 AQ–AT](product/acceptance.md)。升级前请阅读 [macOS 使用说明](macos.md)。

## 0.13 日常工程执行

[原生执行、命令授权与重新生成](product/v0.13.md)记录已确认的 R63–R65、建议默认行为和[验收场景 AM–AP](product/acceptance.md)。本机版的实际能力范围见 [macOS 使用说明](macos.md)。

## 0.12 日常会话

[输入、版本和执行者兼容范围](product/v0.12.md)涵盖运行中追加、历史编辑、上下文用量、附件与草稿恢复。见 R60–R62 和[验收场景 AI–AL](product/acceptance.md)。

## 0.11 交互设计

[会话与工作面板](product/v0.11.md)已接入 macOS 客户端，包括活动、收件箱分组、统一工作面板、会话详情和多实例推理强度。见 R57–R59 与[验收场景 AE–AH](product/acceptance.md)。

## 0.10 代码交付

已确认 R54–R56，涵盖 GitHub 与 GitLab 原生协作、Harness 的 Git 权限和终端双向接管。macOS 版本已接入，托管平台使用本机模拟接口验收，真实实例待联调。见[交互与授权范围](product/v0.10.md)和[验收场景 AB–AD](product/acceptance.md)。

## 0.9 引用、审查与编辑器

已确认 R51–R53，涵盖快照与动态引用、项目持续自动审查和轻量代码编辑器。参见[实现与验证](product/v0.9.md)和[验收场景 Y、Z、AA](product/acceptance.md)。macOS 客户端 0.9.0 包含上述能力。

## 0.8 工作空间与任务连续性

macOS 0.8.0 已实现 R45–R50 的本机部分，覆盖工作空间、多项目会话、三类分支、五层上下文、节点材料范围与增量检查点。详见[实现与验证](product/v0.8.md)和[验收场景 S–X](product/acceptance.md)。跨设备调度与云同步另行验收。

## 0.7 Harness 与验收

在设置中检查七类入口、添加本地 ACP、配置执行者、分配技能和 MCP、设置自动路由。见[各工具的接入状态与测试记录](product/v0.7.md)及[验收场景 P–R](product/acceptance.md)。

## 0.6 自动化与验收

2026 年 12 月 16 日确认 R39–R41。权限可按范围预授权，同一规则可沿用长期记忆和上次结果，错过触发的处理方式按规则配置。见[实现与验证](product/v0.6.md)和[验收场景 M–O](product/acceptance.md)。

## 0.5 上下文与记忆

2026 年 12 月 16 日确认 R36–R38。个人记忆默认经确认后才跨项目生效，工作流结果自动回到主会话，三个管理入口共用底层数据。详见[实现与验证](product/v0.5.md)与[验收场景 J–L](product/acceptance.md)。

## 0.4 规则补充

2026 年 12 月 16 日，Q03 和 Q10 已确认。详见[本版规则](product/v0.4.md)与[验收场景 H、I](product/acceptance.md)。

## 本次归并

本版以历轮产品讨论、实现前决策纪要和 Legato Studio 的逐项审批版为依据。早期建议与已确认需求冲突时，按最新决定更新本套文档。原型里的样例模型、设备、倒计时和文件均为演示数据。

| 原资料中的分歧 | V1.0 的处理 |
| --- | --- |
| 多选发送与工作流启动 | 固定独立并行、主持讨论、切换派发和只读自动执行规则 |
| 收件箱与写入 | 一组请求分项处理，批准与工作完成分别记录 |
| 项目指令与记忆 | 用户维护项目指令，所选 Harness 可提取并更新项目记忆，提供来源与撤销 |
| 账号、运行与自动化 | 本地无需账号，后台可独立运行，每次自动化有独立会话 |
| 普通写入与候选合入 | 普通获准写入当前工作区，竞争候选使用同一起点的独立副本 |

后续决定先更新需求编号、未决项和验收，再同步关联页面。验证记录附平台、工具版本、复现步骤和结果。
