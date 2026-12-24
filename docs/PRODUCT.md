# Legato v2 Product Specification

## Six Core Concepts

Legato v2 distills multi-agent collaboration and software engineering into six clear concepts:

1. **Workspace & Project**: Directory or Git repository with explicit default isolation (`direct_snapshot`, `worktree_cow`, `read_only`).
2. **Thread**: The single linear timeline holding conversation messages, runs, handoff receipts, patches, and approvals.
3. **Run (Polymorphic)**: One unified execution primitive covering all 4 modes:
   - `single` — focused single-agent execution
   - `compare` — 2–4 agents in isolated Worktrees/APFS CoW sandboxes preventing anchoring bias, seamlessly flowing into `run.cross_discuss`, `run.invite_agent`, and `run.fuse` (`adopt_candidate` / `mix_by_file` / `agent_synthesize`)
   - `discuss` — multi-perspective collaboration with optional role tags, synthesis, and 1-click `rule.promote_from_run`
   - `dag` — declarative 3-node-kind (`agent` / `command` / `gate`) parallel-layer workflows with bidirectional Canvas ↔ YAML editing and `.legato/workflows/*.yaml` Git sync
4. **Patch & Verify**: Unified PR-grade diff review desk with Hunk-level keep/revert checkboxes, verification command runner, inline review comments + 1-click `Dispatch Fix`, sandbox-protected inline file editing, and 1-click jump to Cursor / VS Code / Zed / Finder.
5. **Approval Queue**: Linear-grade keyboard-first unified inbox (`j/k`, `⌘↵`, `⇧⌘↵` approve similar in thread, `r`, `Esc`) showing clean `workspace_label` badges (never raw temp paths).
6. **Rules & Memory**: 3-layer (`global | project | thread`) instructions, preferences, confirmed decisions, and facts coexisting automatically with repo `AGENTS.md` / `CLAUDE.md` and exposed via `legato_context` MCP.

## Non-Negotiable UX & Engineering Guarantees

- **Progressive Disclosure**: `Calm Studio` stays serene for everyday users (hiding Git, Worktree, and Terminal chrome); `Engineering ADE` unlocks full developer workflows in the same kernel.
- **Zero CLI Wall (Magpie Style)**: Auto-probes local CLIs and existing auth; hides onboarding automatically when a ready CLI is present; offers 1-click in-app install/OAuth sign-in with streaming logs & clickable auth URLs plus built-in Studio Demo when no CLI is ready.
- **Click-First & Safe Input**: Agent/model/effort selection lives inside click-first Popovers (zero hover-only traps). Plain Enter submits prose cleanly in any language; only explicitly picked `@` items become removable entity chips (`#include`, `$PATH`, `@types/node`, and emails are never chipified).
- **Safe Path & Secret Discipline**: Explicitly allows `.github/**`, `.gitignore`, `.eslintrc*`, `.prettierrc*`, `.cargo/**`, `.legato/**`, and `.env.example`, while strictly blocking `.git/**`, `.env*`, and private keys. Terminal troubleshooting automatically redacts API keys, Bearer tokens, and secret env vars in both commands and output.
- **Automated Design & A11y Guardrails**: Enforced in CI via `tests/design_audit.test.mjs` — zero `setInterval` polling, zero raw hex colors in UI screens, locked 4px spacing grid / 5 font sizes / 3 font weights, zero hover-only traps, and mandatory `accessibilityLabel` on form controls.
- **Native Bilingual i18n**: 100% key parity between `zh-CN` and `en-US` plus full backend `ErrorCode` translation coverage verified in CI.

## SmallModel data and usage

Internal text and JSON tasks can use enabled Gateway models across workspaces. A task may send the same instruction and input to multiple providers, including a different provider from the active chat. Each attempt may consume quota or incur charges, including attempts on larger models. Saving a provider updates the local candidate list without submitting a prompt.

内部文本和 JSON 任务共用已启用的 Gateway 模型。任务会优先尝试轻量模型。遇到失败或结果无效时，同一份指令和输入可能发往多家供应商，包括当前对话以外的供应商。每次尝试都可能消耗额度或产生费用，也可能使用价格更高的大模型。保存供应商配置只会更新本地候选列表，不会触发推理。

With no Gateway providers registered, SmallModel can use the local Codex CLI signed in to ChatGPT for any task, including titles, stage summaries and memory extraction. This can send input from other harnesses and background jobs to Codex and consume account quota. Registering even a disabled provider prevents this fallback.

Gateway 的供应商列表为空时，SmallModel 可通过本机已登录 ChatGPT 的 Codex CLI 处理所有任务，包括会话小标题、阶段摘要和记忆提取。其他执行器的会话内容和后台任务输入也可能发送给 Codex，消耗该账号额度。只要列表里有供应商，即使全部停用或不可用，SmallModel 也不会改用 Codex。

New chats can receive a short title in the background. The first message's text, limited to 1,000 characters after filtering common credential patterns, may go to the selected Codex account or to multiple configured providers. File attachments and reference bodies are excluded. Manual names are saved and take precedence over generated titles.

新会话会在后台尝试生成一次标题。系统会过滤常见密钥格式，最多将首条消息的 1,000 个字符发送给上述 Codex 账号或已配置的模型供应商。降级时可能调用多家供应商。附件和引用的正文不会用于生成标题。手动设置的标题会保存，并始终优先。
