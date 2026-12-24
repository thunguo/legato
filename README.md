# Legato v2

> **One Thread × 4 Polymorphic Runs — Multi-Agent Studio & Engineering ADE**
> 一条主线 × 四态执行 · 面向普通用户、研发工程师与贡献者的现代多智能体开发环境

Legato v2 is built on a clean single Rust Workspace (`legatod` + 15-table SQLite WAL/FTS5) paired with a cross-platform Native Shell (`NSH` + `nsh-longbridge`) UI — zero polling, zero legacy sprawl, and first-class `zh-CN` / `en-US` bilingual UX from day one.

## Highlights / 核心亮点

- **Calm Studio ↔ Engineering ADE（渐进双层体验）**: Serene focus for everyday writing/research; unlock per-candidate Git Worktree / APFS CoW isolation, PR-grade `Patch & Verify`, Bidirectional DAG Canvas ↔ YAML, OSC-133 Login Terminal, and Minimal Git on demand.
- **Polymorphic `Run` Engine（四态统一执行）**:
  - `single` — 1 agent focused answer
  - `compare` — 2–4 agents in independent Worktree/CoW sandboxes → 1-click **Cross-Discuss** → **Adopt / Mix-by-File / 3rd-Agent Synthesize**
  - `discuss` — multi-perspective collaboration with role tags & 1-click **Save as Decision**
  - `dag` — parallel-layer declarative 3-node workflows (`agent` / `command` / `gate`) synced with `.legato/workflows/*.yaml`
- **Magpie-Style Neutral Onboarding & Live Context Spine（中立接入与神级交接）**: Auto-discovers local CLIs (`claude`, `codex`, `agy`, `opencode`, `kimi`, `dsh`, `pi`) and local auth; streams in-app install/OAuth setup; hot-resumes same-agent sessions (`native_bindings`), injects structured cross-agent handoff packets (`Rules & Memory` + `AGENTS.md`/`CLAUDE.md` + recent turns + live diff), and exposes `legato_context` MCP (`legato mcp`).
- **PR-Grade `Patch & Verify` & Linear Keyboard Inbox**: Hunk-level selective apply, inline review comments + 1-click `Dispatch Fix`, sandbox-protected inline editing, 1-click jump to Cursor / VS Code / Zed / Finder, and `j/k` / `⌘↵` / `⇧⌘↵` / `r` keyboard approvals.
- **Zero-Polling Push & Seamless Hot Upgrade**: UDS + optional Bearer-authenticated loopback WebSocket push stream, 32ms `PushEventBatcher`, and automatic protocol-version drain & hot upgrade handshake.

## Quick Start / 快速开始

```bash
# 1. Verify Rust workspace, strict Clippy, tests, perf, protocol sync & design/a11y audit
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p legato-cli -- export-types --check
node --test tests/*.test.mjs

# 2. Run legatod standalone (with optional loopback WebSocket) or MCP server
cargo run -p legato-daemon --bin legatod -- --ws-port 7337
cargo run -p legato-cli -- mcp

# 3. Launch NSH desktop app (requires `nsh` CLI >= 0.10.0)
python3 scripts/setup-nsh.py
nsh dev

# 4. Build macOS release bundle (supports CODESIGN_IDENTITY & NOTARY_PROFILE)
bash scripts/release-macos.sh
```

## SmallModel

SmallModel 默认使用 Gateway 配置的供应商。仅当供应商列表为空时，所有 SmallModel 任务都可以使用本机已登录 ChatGPT 的 Codex CLI。这包括非 Codex 会话的小标题、阶段摘要和记忆提取等后台任务，相关输入会发送给 Codex 并可能消耗账号额度。已配置的供应商即使全部停用或调用失败，也不会触发这个切换。

## Parallel sidebar / 并行模式

在侧栏顶部选择「并行」，即可按等待确认、失败、执行中或排队、已结束的顺序查看会话。发送首条消息后，新会话的卡片就会显示，当前会话会高亮。鼠标悬停时卡片内容继续更新，移开后重新排序。点击卡片切换主会话。旧会话缺少单独保存的用户原话时，气泡显示「—」。

有客户端处于并行模式时，后台通过 SmallModel 生成阶段摘要。它会接收截短的用户输入、最近动作和可见进度，可能使用与主会话不同的模型供应商。无可用摘要时展示会话标题。退出并行模式后，最后一个客户端的订阅解除，后台停止发起新的摘要请求。

同一会话的阶段摘要默认冷却 15 秒。仅在进度变化后更新，成功或失败时立即尝试生成最终摘要。可在 `$LEGATO_HOME/stage-summary.json`（默认 `~/.legato-v2/stage-summary.json`）中设置 `{"stage_summary_cooldown_secs": 30}`，重启守护进程后生效。

## Authoritative Documentation / 权威文档

1. [Architecture](docs/ARCHITECTURE.md) — Crates, 15-table SQLite schema, UDS/WS push, Live Context Spine, MCP, and 6 UI domain stores.
2. [Product Specification](docs/PRODUCT.md) — 6 Core Concepts, 4 Polymorphic Run shapes, Calm↔ADE progression, and UX guarantees.
3. [Contributing](docs/CONTRIBUTING.md) — Dev loop, `just` recipes, design/a11y audit gates, and release workflow.
