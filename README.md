<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/Legato-Dark.svg">
    <img src="docs/readme/Legato-Light.svg" alt="Legato" width="204">
  </picture>
</p>

<h3 align="center">One conversation. Multiple&nbsp;AI&nbsp;agents.</h3>

<p align="center">
  Switch agents without starting over. Compare answers and build workflows on a visual canvas.
</p>

<p align="center">
  <a href="#get-started">Get started</a> &nbsp;·&nbsp;
  <a href="#inside-legato">Screenshots</a> &nbsp;·&nbsp;
  <a href="#faq">FAQ</a>
</p>

## How it works

Ask one agent to draft a launch plan and another to spot the risks. Switch back to the first and say **“Revise the timeline to address those risks.”** Legato carries the feedback across the conversation.

For a coding task, you can describe the whole workflow in one message.

> Ask #Codex to find out why the importer crashes on empty CSV files. Have #Claude Code and #Codex each write a fix and run the tests. Let me choose which patch to merge, then ask #Codex to review the final diff.

<p align="center">
  <picture>
    <source media="(max-width: 640px)" srcset="docs/readme/workflow-mobile.svg">
    <img src="docs/readme/workflow.svg" width="100%" alt="Codex finds the cause. Claude Code and Codex test separate fixes. You pick a patch and Codex reviews the diff.">
  </picture>
</p>

**Edit the plan.** Your chosen agent drafts the workflow. Legato checks it and starts read-only steps as soon as they’re ready. Press <kbd>⌘ ⇧ W</kbd> to reassign a step, add a check, or save a template.

**Compare the fixes.** Each agent works in a separate copy of the project. Inspect the patches and test results together. You can ask for a third version that combines ideas from both.

**Make the call.** Open the inbox with <kbd>⌘ I</kbd> to approve individual edits, ask a follow-up, or choose a patch. You confirm the merge separately. The reviewer sees the merged diff.

**Continue from the review.** Return to the conversation and ask Claude Code to “fix only the second issue.” Legato carries over the chosen result, applied diff, check results, decisions, and original review. Other candidates stay in the run history. Press <kbd>⌘ ⇧ I</kbd> to inspect what the next message can use or exclude an item for one turn.

## Inside Legato

<p align="center">
  <a href="docs/macos/DIFF.png"><img src="docs/macos/DIFF.png" width="49%" alt="Two candidate fixes in the conversation with a line-by-line diff on the right"></a>
  <a href="docs/macos/GRAPH.png"><img src="docs/macos/GRAPH.png" width="49%" alt="A conversation alongside a live workflow with an investigation, a fix, and a review"></a>
</p>

<p align="center">
  <a href="docs/macos/DIFF.png">Compare patches</a> &nbsp;·&nbsp;
  <a href="docs/macos/GRAPH.png">Follow a workflow</a> &nbsp;·&nbsp;
  <a href="docs/macos/GROUPED.png">Approve edits</a> &nbsp;·&nbsp;
  <a href="docs/macos/TIME.png">Revisit a run</a> &nbsp;·&nbsp;
  <a href="docs/macos/INSPECTOR.png">Inspect context</a> &nbsp;·&nbsp;
  <a href="docs/macos/AUTOHISTORY.png">Review a scheduled run</a>
</p>

## Get started

**Legato 0.11.4** targets Macs with Apple silicon and macOS 14 or later. The interface is currently in Simplified Chinese. You can write prompts in English.

Install and sign in to at least one supported agent on your Mac.

- **[Codex CLI](https://developers.openai.com/codex/cli/)** as a standalone tool or bundled with a supported version of ChatGPT for Mac.
- **[Claude Code CLI](https://code.claude.com/docs/en/quickstart)** with Node.js.

- **Antigravity, OpenCode, DeepSeek Harness, Kimi Code and Pi** via their command-line protocols. Choose **设置 → 执行者与扩展** to check a connection or register a local ACP executable. A desktop app may be visible without a callable entry point.

Choose **自动** in the composer to see a local recommendation before sending. You can set a project preference, ask a specific agent to classify the draft, or pick another agent yourself. Configure shared skills and local MCP servers in Settings. Review the [agent compatibility and test results](docs/product/v0.7.md) before using a new tool.

Open the agent picker and choose **多选** in the top-right corner. Pick up to four recipients. Use the copy icon on a selected row to add another instance, then choose **完成** to apply. Escape cancels the changes.

Use **⌥M** or **模型** in the composer to pick a model and reasoning effort. With multiple agents, set each row independently or use **统一强度** for the models that support the chosen level. The panel labels the agents whose settings stayed unchanged.

One agent is enough to start. You can even run two instances of the same agent side by side. Each request uses your existing account and may incur charges.

### Work across projects

Use **设置 → 工作空间** to create a second workspace. Each local workspace has its own queue, defaults, and memories. You can share individual personal preferences. The workspace picker appears after you create the second space.

Open the session menu to link folders or save a checkpoint. In the workflow inspector, choose a target project for each node. Select reference projects and upstream answers separately. The branch icon below a reply continues from that message in the current folders, an independent copy, or a matching historical checkpoint.

Checkpoints cover eligible UTF-8 text up to 192 KiB per file. Preview the diff before restoring. Legato preserves unrecognized edits and lets you open a historical branch to compare them. See [coverage and local data handling](docs/product/v0.8.md).

### From references to a verified fix

Press **+** in the composer or type `@` to bring in a session, file, or result. Each reference starts as a snapshot. Select **动态引用** to pick up changes at dispatch. The original input remains in the receipt.

Under **项目 → 持续审查**, choose the reviewer, the agent that will fix issues, an optional check, and a limit. Review is off by default. Enabling it can incur additional usage. Fixes require approval unless you explicitly allow automatic edits to files the originating task already changed under automatic access.

Open a finding to view the exact file and line. In the editor, use tabs, folding, find and replace, and selection-based questions. Legato keeps unsaved edits separate from the version on disk. See the [0.9 guide](docs/product/v0.9.md) for scope and limitations.

### Deliver changes

Open **Git** with ⇧⌘G to inspect the working tree, stage a patch, review history or set project grants. The **协作** tab connects a GitHub or GitLab repository over HTTPS. Access tokens stay in memory until you disconnect or quit. Check the target account, branch and commit before publishing.

Use **⌘K** to find commands, sessions and commits, or **⌘P** for files. The terminal opens from the title bar. Paste only the output you want to share. An agent may propose a single supported check for your approval. [Delivery guide and verification limits](docs/product/v0.10.md)

### Build the Mac app

Install Xcode Command Line Tools, [Rust](https://rustup.rs/), [Node.js with npm](https://nodejs.org/en/download), and [Native Shell 0.9.0](https://nsh.dev/docs/installation/).

> [!NOTE]
> **Upgrading from an earlier version?** Finish pending work, stop the local service from the bottom-left menu, and quit the old app. Version 0.11 uses the 0.10 database schema. Upgrading from an older schema creates a local backup before migration.

```sh
git clone https://github.com/thunguo/legato.git
cd legato
./scripts/package-macos.sh
open .nsh/out/Legato.app
```

### Try a read-only task

1. Open a project you trust with <kbd>⌘ O</kbd>. Choose an agent below the message box.
2. Ask *“Where does this app start? Walk me through the first three calls.”*
3. If you have Codex and Claude Code, switch with <kbd>⌘ 1</kbd> for Codex or <kbd>⌘ 2</kbd> for Claude Code. Ask *“Which of those calls would you test first?”*

## FAQ

<details>
<summary><strong>What carries over when I switch agents?</strong></summary>

Legato passes along completed messages and relevant tool results from conversations you start here. Claude Code receives history as text with the source marked. Private agent state stays with the original agent. If older history needs to be shortened, Legato labels it and keeps the original record on your Mac.

</details>

<details>
<summary><strong>What can Legato remember across conversations?</strong></summary>

Click a project name to manage its instructions and memories. Use <kbd>⌘ ,</kbd> for personal preferences. Automatic extraction is off by default. If you enable it for a project, the agent you choose makes an extra request after each eligible conversation turn. Project notes can be saved automatically with a source you can check. Inferred personal preferences wait for your confirmation before use.

</details>

<details>
<summary><strong>Can I run a review in the background?</strong></summary>

Open **自动化** in the sidebar or type `/auto` followed by your request. Review the trigger, agent or workflow, and permissions. Save a draft and run it once before enabling it. Each run can cost credits. A rule can run on a schedule, on local commits, or when watched files change. Each run has its own conversation. Reports appear in **通知** and decisions in **收件箱**.

The local service keeps working after you close the window. Your Mac needs to be awake for live execution. You can opt in to login startup and system notifications. Rules start with read-only access. You can require approval for each action or preapprove specific directories and checks in a trusted project. Preapproved checks can read local files and are restricted from writing to the project or accessing the network.

</details>

<details>
<summary><strong>Where does my data go?</strong></summary>

Legato stores conversations, tool output, and patches in plain text on your Mac under `~/Library/Application Support/com.legato.app`. You do not need a Legato account. The agent you choose can send prompts, context, and project content to its provider using your existing configuration.

</details>

<details>
<summary><strong>Can I close the window during a run?</strong></summary>

Yes. The local service starts on your first message and can keep working while the window is closed. Reopen Legato to check progress or answer a request. To stop the service after current tasks finish, use the menu in the bottom-left corner.

</details>

<details>
<summary><strong>What happens if my files change while agents are working?</strong></summary>

Before merging a candidate, Legato checks the affected files against the versions the agents started from. If a file changed, the merge stops and your local edit stays in place. Ordinary tasks with write access can edit the project directly.

</details>

---

<p align="center">
  <a href="docs/macos.md">Mac guide</a> &nbsp;·&nbsp;
  <a href="docs/product/v0.8.md">Workspaces and recovery</a> &nbsp;·&nbsp;
  <a href="docs/product/v0.4.md">Workflow guide</a> &nbsp;·&nbsp;
  <a href="docs/product/v0.7.md">Agents, extensions and routing</a> &nbsp;·&nbsp;
  <a href="docs/product/v0.6.md">Local automation</a> &nbsp;·&nbsp;
  <a href="docs/product/v0.5.md">Memory and context</a> &nbsp;·&nbsp;
  <a href="runtime/README.md">CLI guide</a>
  <br>
  <sub>Guides in Simplified Chinese &nbsp; · &nbsp; Icons by <a href="ui/icons/LICENSE.lucide">Lucide</a> and <a href="ui/icons/LICENSE.lobehub">LobeHub</a></sub>
</p>
