# Legato v2 Product Specification

## Six Core Concepts

Legato v2 eliminates overlapping legacy concepts (`team`, `arena`, `forge`, `desk`, `pipeline`) in favor of six clear, composable concepts:

1. **Workspace / Project**: Top-level directory or Git repository with explicit default isolation (`direct_snapshot`, `worktree_cow`, `read_only`).
2. **Thread**: The single container for conversation history, runs, patches, and approvals.
3. **Run (Polymorphic)**: One execution record whose shape adapts cleanly to the task:
   - `single`: 1 agent focused answer
   - `compare`: 2–4 agents running in parallel side-by-side
   - `discuss`: 2–4 agents sharing perspectives followed by synthesis
   - `dag`: Declarative YAML workflow composed strictly of 3 node kinds (`agent`, `command`, `gate`)
4. **Patch & Verify**: Diff summary, inline review comments, verification logs, and apply/revert status in one focused workspace tab.
5. **Approval Queue**: Unified 1-click inbox for permissions, questions, human DAG gates, and candidate picks — always tagged with human-readable `workspace_label` badges (never raw temporary folder paths).
6. **Rules & Memory**: Scoped context (`global`, `project`, `thread`) categorized as `instruction`, `preference`, `decision`, or `fact`.

## Non-Negotiable UX Guarantees

- **Progressive Complexity**: `Calm Studio` keeps the canvas serene for everyday tasks; `Engineering ADE` reveals workspace badges, right-hand `Patch & Verify`, and `DAG / YAML` editing.
- **Zero CLI Wall**: First launch auto-probes local CLIs (`claude`, `codex`, `agy`, `opencode`, `kimi`, `dsh`, `pi`) and offers an instant built-in streaming demo alongside copyable install/login commands.
- **Click-First Composer**: Agent and model selection lives in a click/keyboard-accessible `Popover` (never hover-only). Plain Enter submits prose naturally without Chinese/English keyword regex hijacking, and code tokens (`#include`, `$PATH`, `@types/node`, emails) are never destructively chipified.
- **Design Discipline**: Strict 4px spacing grid, 5 font sizes (`11/12/13/15/20`), 3 font weights (`400/500/600`), semantic `ui/theme.json` tokens, and Markdown rendering with clickable links and inline images enabled.
- **Bilingual by Default**: Full `zh-CN` and `en-US` UI copy synchronized with `nsh-longbridge`'s translator and structured backend `ErrorCode` definitions.
