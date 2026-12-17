<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/Legato-Dark.svg">
    <img src="docs/readme/Legato-Light.svg" alt="Legato" width="190">
  </picture>
</p>

<h3 align="center">Switch agents. Keep the thread.</h3>

<p align="center">
  Write a patch with Claude Code. Ask Codex to review it in the same conversation on&nbsp;your&nbsp;Mac.
</p>

<p align="center">
  <a href="#get-started">Get started</a> &nbsp;·&nbsp;
  <a href="#agents">Agents</a> &nbsp;·&nbsp;
  <a href="#workflows">Workflows</a> &nbsp;·&nbsp;
  <a href="#faq">FAQ</a>
</p>

<p align="center">
  <picture>
    <source media="(max-width: 640px)" srcset="docs/readme/handoff-mobile.svg">
    <img src="docs/readme/handoff.svg" width="100%" alt="Claude Code adds a fallback for missing profile names. Codex reviews the same change and spots that whitespace still produces a blank name.">
  </picture>
  <br>
  <sub>Illustrated handoff &nbsp;·&nbsp; <a href="#inside-legato">View screenshots</a></sub>
</p>

## Get started

**macOS 14 or later &nbsp;·&nbsp; Apple silicon &nbsp;·&nbsp; Simplified Chinese interface**

You can write prompts in English. One signed-in agent is enough to start. No Legato account is required.

### Build the Mac app

Legato pairs a native [TSX interface](ui) with a local [Rust runtime](runtime). Install Xcode Command Line Tools, [Rust](https://rustup.rs/), [Node.js with npm](https://nodejs.org/en/download), and [Native Shell 0.10.0](https://nsh.dev/docs/installation/).

The app and its local component gallery share [nsh-longbridge](https://github.com/longbridge/nsh-longbridge). Run `python3 scripts/setup-nsh.py` before using the NSH CLI directly. This applies project-local focus and reactive state fixes for NSH 0.10.0 and the pinned Longbridge controls. See [UI development and regression checks](docs/design/longbridge.md).

```sh
git clone https://github.com/thunguo/legato.git
cd legato
./scripts/package-macos.sh
open .nsh/out/Legato.app
```

> [!NOTE]
> **Upgrading?** Let pending tasks finish, stop the local service from the bottom-left menu, and quit the old app before opening the new build.

### Try a handoff

1. **Connect an agent.** Sign in to [Codex CLI](https://developers.openai.com/codex/cli/) or [Claude Code](https://code.claude.com/docs/en/quickstart) on your Mac. Press <kbd>⌘ ,</kbd> in Legato, search for the agent’s name, and check its connection.
2. **Start a conversation.** Open a trusted project with <kbd>⌘ O</kbd>. Ask *“Trace the sign-in flow and point out one edge case. Leave the files unchanged.”*
3. **Get a second opinion.** If you have both agents, switch with <kbd>⌘ 1</kbd> for Codex or <kbd>⌘ 2</kbd> for Claude Code. Ask *“What test would catch that?”* If you’re using one agent, press <kbd>⌥ M</kbd> to see its available models.

In conversations you start in Legato, the next agent receives completed messages and relevant tool results. Press <kbd>⇧ ⌘ I</kbd> to inspect the context or leave something out for one turn.

[Legato 0.21.0](docs/product/v0.21.md) lets you leave parallel answers open, invite another Harness to answer, or adopt a branch later. Use **＋** for files and references. Enter sends ordinary text to your current selection. Choose **根据输入拟定…** beside Send to have the selected Harness draft a workflow, automation, instruction, review policy or memory. Check the draft before saving it.

Before upgrading, finish active work, stop the previous Runtime and quit the old app. Version 0.21 uses the same database schema (18) as 0.19 and 0.20. See the [macOS guide](docs/macos.md) for older versions.

[Legato 0.17](docs/product/v0.17.md) keeps multiple tasks in one conversation. Open **… → 任务与进度…** to group finished turns or workflows. Each task has its own draft. Codex and Claude Code can retrieve permitted originals after compression.

[Legato 0.16](docs/product/v0.16.md) brings model and effort controls into the composer, shows context usage for each recipient and keeps approval decisions separate. The [native Playground](docs/design/v0.16/playground.md) runs on synthetic data in a separate app.

[Code review and acceptance in 0.15](docs/product/v0.15.md) lets you keep or undo individual changes, ask several agents to review the same revision, and check an editable set of acceptance criteria against project evidence. Click the file count below a reply to get started.

[Task continuity in 0.14](docs/product/v0.14.md) lets you arrange several messages before sending, edit a shared checklist, or transfer pending steps to a workflow. Open **＋ → 安排消息…** to queue a task. If an agent stops, review what it did before you choose who should continue. Automatic handoff requires explicit authorization and is limited to eligible read-only attempts.

[Project work in 0.13](docs/product/v0.13.md) explains how to approve commands, retry a turn with a different agent, and undo selected changes without overwriting later edits.

[Daily conversations](docs/product/v0.12.md) covers adding a message while an agent works, editing a question into a new branch, attaching images, and checking context usage.

## Agents

Legato uses each tool’s own login and configuration. **Requests may incur charges on your account.** A detected desktop app still needs a callable entry point.

| Agent | Local connection |
| --- | --- |
| Codex | Codex CLI, standalone or bundled with a supported ChatGPT for Mac installation |
| Claude Code | Claude Code CLI and Node.js |
| Antigravity | `agy acp` |
| OpenCode | `opencode acp` |
| DeepSeek Harness | `dsh --profile acp` |
| Kimi Code | `kimi acp` |
| Pi | Pi RPC, read-only chat with tools and extensions disabled |
| Custom agent | A local executable that speaks ACP over standard input and output |

**Compare answers.** Select up to four agents in the composer. Duplicate a selection to try two configurations of the same agent. Press <kbd>⌥ M</kbd> to set models and reasoning effort individually, or apply one effort level to all compatible models. Pick a reply to continue with its author.

**Run a discussion.** Choose discussion mode to let the first agent moderate. You can step in, pick the next speaker, or end the discussion.

**Route a request.** Choose Auto to preview a recommendation before sending. Set routing rules and manage shared skills and MCP servers in Settings. [Agent compatibility and test results](docs/product/v0.7.md)

## Workflows

Describe the job in a regular conversation. Your selected agent drafts the graph. Legato checks the plan and schedules each step.

> Ask #Codex to find out why the importer crashes on empty CSV files. Have #Claude Code and #Codex each write a fix and run the tests. Let me choose a patch, then ask #Codex to review the final diff.

<p align="center">
  <picture>
    <source media="(max-width: 640px)" srcset="docs/readme/workflow-mobile.svg">
    <img src="docs/readme/workflow.svg" width="100%" alt="Codex finds the cause. Claude Code and Codex test separate fixes. You choose a patch and Codex reviews the diff.">
  </picture>
</p>

1. **Edit the plan** with <kbd>⇧ ⌘ W</kbd>. Reassign a step, add a check, or save a template. Read-only steps can start as soon as their dependencies finish.
2. **Compare the patches.** Each candidate gets a separate copy of the project. Review the diffs and tests side by side or request a version that combines both ideas.
3. **Decide in the inbox** with <kbd>⌘ I</kbd>. Ask a follow-up, approve edits individually, and choose a patch. Confirm the merge separately.
4. **Continue in the same thread.** Ask Claude Code to *“fix only the second review finding.”* It can see the applied diff, checks, decisions, and review. The other candidates stay in the run history.

## Inside Legato

Use <kbd>⌘ K</kbd> to find a command, session, or commit. Open [Settings](docs/readme/settings.png) with <kbd>⌘ ,</kbd> to find a shortcut or choose whether the composer shows models and reasoning effort.

<p align="center">
  <a href="docs/macos/DIFF.png"><img src="docs/macos/DIFF.png" width="49%" alt="Candidate patches in the conversation with a line-by-line diff on the right"></a>
  <a href="docs/macos/GRAPH.png"><img src="docs/macos/GRAPH.png" width="49%" alt="A conversation alongside a running workflow on the canvas"></a>
  <br>
  <sub>Mac screenshots in Simplified Chinese &nbsp;·&nbsp; <a href="docs/macos/DIFF.png">Compare patches</a> &nbsp;·&nbsp; <a href="docs/macos/GRAPH.png">Follow a workflow</a></sub>
</p>

| Task | How to do it |
| --- | --- |
| [Inspect a handoff](docs/macos/INSPECTOR.png) | Press <kbd>⇧ ⌘ I</kbd> to check the next message’s context. Attach a snapshot with `@` or make it a live reference to refresh it when you send. |
| [Answer a request](docs/macos/GROUPED.png) | Open the inbox with <kbd>⌘ I</kbd>. Activity collects progress and completion notices. |
| [Revisit a run](docs/macos/TIME.png) | Open the workflow history to inspect the graph version, node results, and decisions for that run. |
| [Schedule a review](docs/macos/AUTOHISTORY.png) | Type `/auto` to draft a rule. Try it once with read-only access before enabling the schedule. |
| [Check a change](docs/product/v0.9.md) | Open a file with <kbd>⌘ P</kbd> or jump to a finding. Continuous review is opt-in and can use extra credits. |
| [Prepare a commit](docs/product/v0.10.md) | Press <kbd>⇧ ⌘ G</kbd> to inspect the working tree, stage changes, or open GitHub and GitLab collaboration tools. |

## FAQ

<details>
<summary><strong>How much context survives a switch?</strong></summary>

Legato can pass original messages and relevant tool results with their sources. Claude Code reads the history as attributed text. Private agent state stays with the original agent. When the next model’s context window is too small, Legato can shorten older material, label the change, and keep the original record on your Mac.

</details>

<details>
<summary><strong>Where does my data go?</strong></summary>

Legato stores conversations, unsent drafts, attachments, tool output, and patches locally without application-level encryption under `~/Library/Application Support/com.legato.app`. Removing a draft image releases the local copy once no other draft, message, or task references it. The original file stays on disk. Your chosen agent can send prompts, context, and project content to its provider using your existing configuration. Share only the terminal output you want the agent to see. GitHub and GitLab access tokens stay in memory until you disconnect or quit.

</details>

<details>
<summary><strong>How do I keep projects and memories separate?</strong></summary>

Create a second workspace in Settings to reveal the workspace switcher. Each workspace has its own queue, defaults, and memories. You can share individual personal preferences. In a multi-project conversation, choose a target project for each workflow step and add reference projects explicitly.

Open a project to manage its instructions and memories. Automatic extraction is off by default. Enabling it adds an agent request after eligible turns. Project notes can be saved with a source you can inspect. Inferred personal preferences need confirmation before use across projects. [Memory and context](docs/product/v0.5.md)

</details>

<details>
<summary><strong>What protects my local edits?</strong></summary>

Ordinary tasks with write access can edit your project directly. When you merge a parallel candidate, Legato checks the affected files against their starting versions. If a file changed, the merge stops and preserves your edit.

Choose read-only, ask, or one-turn full access in the composer. For supported commands, approve once, for the current conversation, or for this project. Legato checks the working directory, arguments and tracked scripts again before running a saved command. Approve only scripts you trust. They can run other programs and access the network.

Open the retry control below a reply to keep the current files or preview a rollback. You can undo individual edits to tracked text files. Overlapping manual changes stay in place. Command side effects, staged changes and Git history require separate review.

Branch from a reply to continue in the same folders, an independent copy, or a matching checkpoint. Checkpoints cover eligible UTF-8 text files up to 192 KiB each. Preview the diff before restoring. [Workspaces and recovery](docs/product/v0.8.md)

</details>

<details>
<summary><strong>Can I close the window during a run?</strong></summary>

Yes. Legato’s local service starts on your first message and can keep working while your Mac is awake. Reopen the app to check progress or answer a request. The bottom-left menu lets you stop the service after current tasks finish.

Automations can run on a schedule, after a local commit, or when watched files change. Each run gets its own conversation and can incur charges. Rules start read-only. Require approval for changes or preapprove specific directories and checks in a trusted project. Preapproved checks can read local files. They cannot write to the project or access the network. [Local automation](docs/product/v0.6.md)

</details>

---

<p align="center">
  <a href="docs/macos.md">Mac guide</a> &nbsp;·&nbsp;
  <a href="docs/product/v0.4.md">Workflow guide</a> &nbsp;·&nbsp;
  <a href="runtime/README.md">CLI guide</a> &nbsp;·&nbsp;
  <a href="docs/README.md">All docs</a>
  <br>
  <sub>Guides in Simplified Chinese &nbsp;·&nbsp; Icons by <a href="ui/icons/LICENSE.lucide">Lucide</a> and <a href="ui/icons/LICENSE.lobehub">LobeHub</a></sub>
</p>
