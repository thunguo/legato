# Legato

Legato 是一个以对话为中心的 AI 工作台，目标是在同一会话中切换多个 Harness、编排工作流并跨设备处理决策。

**[产品需求文档 V1.0](docs/PRD.md)** · [文档导航](docs/README.md) · [需求与验收](docs/product/requirements.md) · [产品决策与验证](docs/product/decisions.md) · [架构总览](docs/architecture/overview.md)

**[0.4 工作流与验收](docs/product/v0.4.md)** · **[macOS 客户端使用说明](docs/macos.md)** · [Runtime 终端](runtime/README.md) · [界面设计](docs/BRIEF.md)

**macOS 0.4.0** 支持从对话生成工作流、在画布上改图、并行运行多张图、比较与融合候选、在收件箱逐项决定。按 `⌘⇧W` 打开画布，或在输入框的执行者菜单里选择「编排工作流」。主会话和后台图可以同时工作。当前接入本机 Codex 和 Claude Code。

**从旧版升级前**，先在「本机」菜单停止旧服务并退出旧版。新版会在原数据目录备份旧库，再升级到 v4。启动应用不会发起推理。[升级与使用说明](docs/macos.md) · [真实窗口截图](docs/macos/GRAPH.png)

## 代码入口

- [画布](ui/graphCanvas.tsx)、[节点与版本界面](ui/workflow.tsx)、[工作流状态](ui/flow.ts) 连接 [Rust 工作流服务](runtime/src/workflow.rs)。[图校验](runtime/src/workflow/graph.rs)、[调度与证据](runtime/src/workflow/schedule.rs)、[写入队列与检查](runtime/src/workflow/writes.rs) 负责执行边界。
- [实例与候选界面](ui/team.tsx) 支持短答并排、长答标签、同组追问和收件箱决策。[轮次调度](runtime/src/rounds.rs) 与 [候选工作区](runtime/src/copies.rs) 管理发言顺序、独立执行、结果采纳和冲突检查。
- [App.tsx](App.tsx) 挂载 Native Shell 窗口。[会话与输入框](ui/chat.tsx)、[导航与系统菜单](ui/navigation.tsx)、[收件箱与运行中](ui/requests.tsx) 读取[界面状态](ui/client.ts)。[选项](ui/options.tsx) 管理本轮权限和模型配置，[工作面板](ui/panel.tsx) 查看实际输出或编辑文本。[项目工具](runtime/src/workspace.rs) 统一处理两种 CLI 的项目操作。
- [legato-native](ext/legato-native/src/lib.rs) 通过异步请求将本机操作投递到独立线程。[Rust 客户端](runtime/src/client.rs) 与终端共用一套 SQLite 存储和接口，执行只发生在持有服务锁的 Runtime 中。详见 [ADR 001](docs/architecture/sdk-bridge.md)。
- [nsh.json](nsh.json) 定义五端共用的 Native Shell 0.9.0 mixed 入口与应用 ID `com.legato.app`。本轮只交付 macOS 客户端，其他目标保留配置，尚未验收。iOS 与 Android 尚未接入远程服务。
- [窗口测试](App.test.tsx) 覆盖输入和导航。[集成测试](runtime/tests/local_cli.py) 用隔离的本地服务验证真实工具的调度。线形图标使用 [Lucide](ui/icons/LICENSE.lucide)，工具图标来自 [LobeHub](ui/icons/LICENSE.lobehub)。

## 应用图标

[nsh.json](nsh.json) 的 `icon` 为五个平台分别指定本地图标。macOS 和 iOS 使用从 [Legato.icns](assets/Legato.icns) 提取的 [1024 × 1024 PNG](assets/Legato-1024.png)，Windows、Linux 和 Android 使用[原始 PNG](assets/Legato.png)。修改原始 ICNS 后，可用 macOS 的 `iconutil` 解包并更新对应 PNG。

## 本地运行

按[官方安装说明](https://nsh.dev/zh-CN/docs/installation/)安装 NSH 0.9.0 和 [Rust 稳定版](https://rustup.rs/)，并准备下表中对应的系统工具。升级 CLI 时同步更新 Rust 模块中的 `nsh-core` 和 `nsh-base`。构建五端窗口无需 npm。独立的 Claude 适配器另需 Node.js 和 SDK。

在项目根目录运行以下命令。首次构建会下载并编译 Rust 依赖。开发期间修改 TSX 会热更新，修改 Rust 需重新构建相应程序。

```sh
cargo build --release --locked --manifest-path runtime/Cargo.toml
npm ci --prefix runtime/bridge --omit=optional --ignore-scripts --no-audit --no-fund
nsh check
nsh run
```

`nsh run` 默认启动当前系统的桌面窗口。指定平台时使用以下命令。

| 平台 | 启动命令 | 开发环境 |
| --- | --- | --- |
| macOS | `nsh run --target macos` | macOS 14+，Xcode 命令行工具 |
| Linux | `nsh run --target linux` | Linux，GTK 4.14+ 开发包、Clang、pkg-config，使用网页视图时还需 WebKitGTK 6.0 开发包 |
| Windows | `nsh run --target windows` | Windows 10 1809+ 或 11，Visual Studio C++ 桌面开发工具、Windows SDK、LLVM |
| iOS | `nsh run --target ios` | macOS，完整 Xcode，iOS 模拟器及对应 Rust 目标 |
| Android | `nsh run --target android` | JDK、Android SDK 35、Build Tools、Platform Tools、NDK、对应 Rust 目标和设备或模拟器 |

移动端按需添加 Rust 编译目标。以下 iOS 模拟器命令适用于 Apple 芯片的 Mac。

```sh
# iOS 模拟器和真机
rustup target add aarch64-apple-ios-sim aarch64-apple-ios

# Android
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
```

## 检查和构建

```sh
nsh check                 # 检查 Rust 和 TypeScript，生成类型声明
nsh test                  # 无界面运行测试
nsh test --target macos   # 在 macOS 原生窗口中测试
nsh build --release       # 构建发布版共享模块
```

Rust 导出的接口会生成到 `.nsh/types/legato-native.d.ts`。将 `nsh.lock` 和 Rust 模块的 `Cargo.lock` 随源码提交，忽略 `.nsh/` 和 `target/`。打包当前 Mac 本机开发版请用 `./scripts/package-macos.sh`，会将 Runtime 与 JS 桥一并放进 `.nsh/out/Legato.app`。详见 [macOS 构建与验证](docs/macos.md)。
