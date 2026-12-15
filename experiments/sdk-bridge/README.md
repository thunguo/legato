# Legato 适配器进程实验

对应 [ADR 001](../../docs/architecture/sdk-bridge.md)。这是独立的协议实验，不参与五端应用构建。

在 Legato 项目根目录执行以下命令。需要 Rust 2024 edition 工具链及 PATH 上的 Node.js。首次获取测试用的 Rust 依赖后可加 --offline。无需 npm 安装或真实账号。

```sh
cargo test --locked --manifest-path experiments/sdk-bridge/Cargo.toml
```

[状态机](src/lib.rs) 为每个待处理请求保存连接代次、运行尝试和请求 ID。Rust [集成测试](tests/transport.rs) 启动 [模拟 SDK 子进程](tests/fixture.mjs)，通过标准输入输出交换 UTF-8 JSON Lines。用例不调用模型、不修改项目文件。模拟工具的 completed 和 declined 只是协议终态。

- 并行任务复用原生请求编号，先拒绝 B 后批准 A。错投或重复答复在 Rust 侧被拦截。
- 等待审批时取消，收到终态前保留正在停止的状态。
- 发出决定后模拟进程退出。结果待核实，旧请求在新连接上无法继续作答。
- 已收到答复回执仍不能推断任务成功。失联后保留未知状态。

生产环境仍需持久化、跨进程重启对账、真正的 SDK 回调与写入前权限控制。当前状态机只覆盖上述场景。
