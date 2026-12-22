import { open, test, expect } from "nsh/test";
import type {
  CapabilityScanResult,
  McpDiscoveryConfig,
  McpServerView,
  ProviderPresetInfo,
  PushEvent,
  ResourceGuardSnapshot,
  Run,
  RunWaitingReason,
  SkillView,
  Workspace,
} from "./generated/protocol.ts";

function makeWorkspace(): Workspace {
  return {
    id: "ws_1",
    name: "Legato",
    root_path: "/tmp/legato",
    mode: "engineering",
    default_isolation: "worktree_cow",
    created_at: 1,
    updated_at: 1,
  };
}

function makePresets(): ProviderPresetInfo[] {
  return [
    {
      id: "openrouter",
      name: "OpenRouter",
      protocol: "openai_chat",
      base_url: "https://openrouter.ai/api/v1",
      default_models: ["anthropic/claude-sonnet-4.6", "openai/gpt-5.4"],
      docs_hint: "All major models, one key",
    },
    {
      id: "deepseek",
      name: "DeepSeek",
      protocol: "openai_chat",
      base_url: "https://api.deepseek.com/v1",
      default_models: ["deepseek-reasoner", "deepseek-chat"],
      docs_hint: "DeepSeek official API",
    },
    {
      id: "anthropic-relay",
      name: "Anthropic / Relay",
      protocol: "anthropic",
      base_url: "https://api.anthropic.com",
      default_models: ["claude-sonnet-4-6"],
      docs_hint: "Anthropic Messages",
    },
    {
      id: "openai-relay",
      name: "OpenAI / Responses",
      protocol: "openai_responses",
      base_url: "https://api.openai.com/v1",
      default_models: ["gpt-5.4"],
      docs_hint: "Responses API",
    },
    {
      id: "gemini",
      name: "Google Gemini",
      protocol: "gemini",
      base_url: "https://generativelanguage.googleapis.com",
      default_models: ["gemini-2.5-pro"],
      docs_hint: "Gemini API",
    },
    {
      id: "kimi-coding",
      name: "Kimi Code (Coding Plan)",
      protocol: "openai_chat",
      base_url: "https://api.kimi.com/coding/v1",
      default_models: ["kimi-for-coding"],
      docs_hint: "Kimi Coding Plan",
    },
    {
      id: "glm-coding",
      name: "智谱 GLM Coding Plan",
      protocol: "anthropic",
      base_url: "https://open.bigmodel.cn/api/anthropic",
      default_models: ["glm-5.4"],
      docs_hint: "GLM Coding Plan",
    },
    {
      id: "ark-coding",
      name: "火山方舟 Coding Plan",
      protocol: "openai_chat",
      base_url: "https://ark.cn-beijing.volces.com/api/coding/v3",
      default_models: ["doubao-seed-code"],
      docs_hint: "Ark Coding Plan",
    },
    {
      id: "minimax-coding",
      name: "MiniMax Coding Plan",
      protocol: "anthropic",
      base_url: "https://api.minimax.io/anthropic",
      default_models: ["MiniMax-M4"],
      docs_hint: "MiniMax Coding Plan",
    },
    {
      id: "ollama",
      name: "Ollama (Local)",
      protocol: "openai_chat",
      base_url: "http://127.0.0.1:11434/v1",
      default_models: [],
      docs_hint: "No API Key required",
    },
    {
      id: "lmstudio",
      name: "LM Studio (Local)",
      protocol: "openai_chat",
      base_url: "http://127.0.0.1:1234/v1",
      default_models: [],
      docs_hint: "No API Key required",
    },
  ];
}

function createCapabilityMockDaemon(granted = false, waiting?: RunWaitingReason) {
  const resources: ResourceGuardSnapshot = {
    global_limit: 6, workspace_limit: 3, global_running: 2, process_tree_rss_mb: 128,
    rss_limit_mb: 2048, rss_paused_runs: [], caffeinate_active: false, active_holds: [],
  };
  const queued: Run = {
    id: "run_1", thread_id: "thr_1", shape: "single", status: "queued", run_epoch: 1,
    waiting_reason: waiting, isolation_mode: "worktree_cow", prompt: "Review PR #42 and run the tests",
    primary_agent_id: "codex", workflow_def_id: null, base_snapshot_id: null, summary_md: null,
    error_code: null, error_detail: null, started_at: null, finished_at: null, created_at: 10, updated_at: 30,
  };
  const calls: { method: string; params: Record<string, unknown> }[] = [];
  const workspaces = [makeWorkspace()];
  let strictHarnesses: string[] = [];

  const skills: SkillView[] = [
    {
      id: "sk_review",
      slug: "code-review-checklist",
      name: "Code Review Checklist",
      description: "逐项核查边界条件、错误处理、并发安全与回归测试覆盖。",
      root_path: "/Users/macbook/.legato/skills/code-review-checklist",
      skill_md_path: "/Users/macbook/.legato/skills/code-review-checklist/SKILL.md",
      source_kind: "git",
      source_harness: null,
      source_path: null,
      git_url: "https://github.com/legato-dev/skills.git",
      git_ref: "main",
      git_subdir: "skills/code-review",
      git_commit: "a1b2c3d4e5f6",
      content_hash: "sha256:1111",
      sync_state: "both_synced",
      source_diverged: false,
      scope: "global",
      workspace_ids: [],
      harnesses: [],
      enabled: true,
      scripts: [
        {
          relative_path: "scripts/lint_diff.sh",
          absolute_path: "/Users/macbook/.legato/skills/code-review-checklist/scripts/lint_diff.sh",
          kind: "shell",
          executable: true,
          size_bytes: 512,
        },
      ],
      files_count: 2,
      validation_warnings: [],
      revision_count: 2,
      created_at: Date.now() - 86_400_000,
      updated_at: Date.now() - 3_600_000,
    },
    {
      id: "sk_perf",
      slug: "rust-perf-audit",
      name: "Rust Perf Audit",
      description: "分析热路径锁竞争、异步阻塞与 SQLite WAL 写入吞吐。",
      root_path: "/Users/macbook/.legato/skills/rust-perf-audit",
      skill_md_path: "/Users/macbook/.legato/skills/rust-perf-audit/SKILL.md",
      source_kind: "created_in_legato",
      source_harness: null,
      source_path: null,
      git_url: null,
      git_ref: null,
      git_subdir: null,
      git_commit: null,
      content_hash: "sha256:2222",
      sync_state: "legato_only",
      source_diverged: false,
      scope: "workspace",
      workspace_ids: ["ws_1"],
      harnesses: [],
      enabled: true,
      scripts: [],
      files_count: 1,
      validation_warnings: [],
      revision_count: 1,
      created_at: Date.now() - 7_200_000,
      updated_at: Date.now() - 1_800_000,
    },
  ];

  const skillContents = new Map<string, string>([
    [
      "sk_review",
      "---\nname: Code Review Checklist\ndescription: 逐项核查边界条件、错误处理、并发安全与回归测试覆盖。\n---\n\n# Code Review\n\n1. Verify error handling.\n2. Run regression tests.\n",
    ],
    [
      "sk_perf",
      "---\nname: Rust Perf Audit\ndescription: 分析热路径锁竞争、异步阻塞与 SQLite WAL 写入吞吐。\n---\n\n# Rust Perf Audit\n\nCheck lock contention and SQLite WAL checkpoints.\n",
    ],
  ]);

  let discovery: McpDiscoveryConfig = {
    mode: "auto", progressive_threshold: 40,
    code_mode_enabled: false, code_mode_workspace_ids: ["ws_other"],
  };
  const servers: McpServerView[] = [
    {
      id: "mcp_github",
      name: "GitHub",
      slug: "github",
      description: "GitHub official MCP server",
      transport: "streamable_http",
      command: null,
      args: [],
      cwd: null,
      env: {},
      secret_env_keys: [],
      url: "https://api.githubcopilot.com/mcp/",
      headers: {},
      secret_header_keys: [],
      oauth: {
        enabled: true,
        scopes: ["repo", "read:org"],
        has_client_secret: false,
      },
      oauth_status: "authorized",
      instance_policy: "global",
      direct_mode: false,
      scope: "global",
      workspace_ids: [],
      harnesses: [],
      enabled: true,
      timeout_ms: 30_000,
      source_kind: "pasted_json",
      source_harness: null,
      source_path: null,
      content_hash: "sha256:mcp1",
      pinned_version: "v0.6.2",
      latest_known_version: null,
      default_tool_approval: "auto",
      sampling_policy: "ask",
      stdio_confirmed: true,
      health: "ready",
      health_error: null,
      protocol_version: "2025-03-26",
      server_version: "0.6.2",
      tools: [
        {
          name: "search_repositories",
          namespaced_name: "github__search_repositories",
          description: "Search repositories across GitHub",
          enabled: true,
          approval: "auto",
          pinned: false,
          input_schema_json: "{}",
          risk_class: "read",
          quarantined: false,
          schema_hash: "sha256:search_repositories",
        },
        {
          name: "create_pull_request",
          namespaced_name: "github__create_pull_request",
          description: "Open a pull request in a repository",
          enabled: true,
          approval: "ask",
          pinned: false,
          input_schema_json: "{}",
          risk_class: "write",
          quarantined: false,
          schema_hash: "sha256:create_pull_request",
        },
      ],
      resources: [],
      prompts: [],
      running_instances: 1,
      created_at: Date.now() - 3_600_000,
      updated_at: Date.now() - 60_000,
    },
    {
      id: "mcp_fs",
      name: "Filesystem",
      slug: "filesystem",
      description: "Workspace filesystem MCP",
      transport: "stdio",
      command: "npx",
      args: ["-y", "@modelcontextprotocol/server-filesystem@0.6.2", "/tmp/legato"],
      cwd: null,
      env: {},
      secret_env_keys: [],
      url: null,
      headers: {},
      secret_header_keys: [],
      oauth: {
        enabled: false,
        scopes: [],
        has_client_secret: false,
      },
      oauth_status: "none",
      instance_policy: "workspace",
      direct_mode: false,
      scope: "workspace",
      workspace_ids: ["ws_1"],
      harnesses: [],
      enabled: true,
      timeout_ms: 30_000,
      source_kind: "imported",
      source_harness: "codex",
      source_path: "/Users/macbook/.codex/config.toml",
      content_hash: "sha256:mcp2",
      pinned_version: "0.6.2",
      latest_known_version: null,
      default_tool_approval: "auto",
      sampling_policy: "ask",
      stdio_confirmed: false,
      health: "needs_confirmation",
      health_error: null,
      protocol_version: null,
      server_version: null,
      tools: [],
      resources: [],
      prompts: [],
      running_instances: 0,
      created_at: Date.now() - 1_200_000,
      updated_at: Date.now() - 1_200_000,
    },
  ];

  let scanResult: CapabilityScanResult = {
    mcp_entries: [
      {
        name: "linear",
        harness_id: "claude",
        source_path: "/Users/macbook/.claude/settings.json",
        is_project_level: false,
        sync_state: "native_only",
        legato_server_id: null,
        draft: {
          name: "linear",
          transport: "streamable_http",
          command: null,
          args: [],
          cwd: null,
          env: {},
          secret_env_keys: [],
          url: "https://mcp.linear.app/mcp",
          headers: {},
          secret_header_keys: [],
          suggested_instance_policy: "global",
          pinned_version: null,
          requires_stdio_confirmation: false,
          content_hash: "sha256:lin1",
        },
      },
    ],
    skill_entries: [
      {
        name: "macOS Golden Gate Design",
        slug: "macos-golden-gate-design",
        description: "Design and audit native macOS 27 Golden Gate interfaces.",
        harness_id: "claude",
        source_path: "/Users/macbook/.claude/skills/macos-golden-gate-design",
        is_project_level: false,
        content_hash: "sha256:gg1",
        sync_state: "native_only",
        legato_skill_id: null,
        scripts: [],
        validation_issues: [],
      },
      {
        name: "NSH Longbridge UI",
        slug: "nsh-longbridge",
        description: "Build NSH desktop screens with nsh-longbridge components.",
        harness_id: "codex",
        source_path: "/Users/macbook/.codex/skills/nsh-longbridge",
        is_project_level: false,
        content_hash: "sha256:lb1",
        sync_state: "both_diverged",
        legato_skill_id: null,
        scripts: [
          {
            relative_path: "scripts/verify.sh",
            absolute_path: "/Users/macbook/.codex/skills/nsh-longbridge/scripts/verify.sh",
            kind: "shell",
            executable: true,
            size_bytes: 256,
          },
        ],
        validation_issues: [],
      },
    ],
    unimported_mcp_count: 1,
    unimported_skill_count: 1,
    diverged_mcp_count: 0,
    diverged_skill_count: 1,
  };

  let pushedHandoff = false;

  const agentsList = [
    {
      id: "claude",
      display_name: "Claude Code",
      binary_name: "claude",
      availability: "ready",
      version: "2.1.328",
      auth_source: "subscription",
      default_model: "claude-sonnet-4-6",
      models: ["claude-sonnet-4-6"],
      model_catalog: [
        {
          id: "claude-sonnet-4-6",
          label: "Claude Sonnet 4.6",
          is_default: true,
          efforts: ["medium", "high"],
          default_effort: "medium",
          context_window: 200000,
        },
      ],
      reasoning_efforts: ["medium", "high"],
      auth_methods: [],
      active_binding: { mode: "native_official" },
      capabilities: {
        streaming: true,
        native_session_resume: true,
        tool_permissions: true,
        structured_diff: true,
        vision: true,
        cost_reporting: true,
      },
      install_hint: null,
      login_hint: null,
      diagnostics: null,
    },
    {
      id: "codex",
      display_name: "Codex CLI",
      binary_name: "codex",
      availability: "ready",
      version: "0.98.0",
      auth_source: "subscription",
      default_model: "gpt-5.4",
      models: ["gpt-5.4"],
      model_catalog: [
        {
          id: "gpt-5.4",
          label: "GPT-5.4",
          is_default: true,
          efforts: ["medium", "high"],
          default_effort: "medium",
          context_window: 200000,
        },
      ],
      reasoning_efforts: ["medium", "high"],
      auth_methods: [],
      active_binding: { mode: "native_official" },
      capabilities: {
        streaming: true,
        native_session_resume: true,
        tool_permissions: true,
        structured_diff: true,
        vision: true,
        cost_reporting: true,
      },
      install_hint: null,
      login_hint: null,
      diagnostics: null,
    },
  ];

  const modules = {
    "legato-native": {
      "Daemon.subscribe": () =>
        JSON.stringify({ ok: true, data: { subscription_id: "sub_cap" } }),
      "Daemon.unsubscribe": () => JSON.stringify({ ok: true, data: { ok: true } }),
      "Daemon.nextEvent": () => {
        if (!pushedHandoff) {
          pushedHandoff = true;
          const push: PushEvent = waiting ? { event: "run_updated", data: queued } : {
            event: "handoff_prepared",
            data: {
              run_id: "run_1",
              thread_id: "thr_1",
              from_agent_id: "claude",
              to_agent_id: "codex",
              mode: "cross_agent_packet",
              rules_count: 3,
              memory_ids: [],
              diff_files_count: 2,
              summary_preview:
                "Claude Code 触发 5 小时限额，已携带 3 条工作区规则、2 个变更文件与当前 Skills/MCP 能力集无感交接给 Codex CLI 继续完成单元测试。",
              created_at: Date.now() - 5_000,
            },
          };
          return JSON.stringify({ ok: true, data: { closed: false, seq: 11, push } });
        }
        return JSON.stringify({ ok: true, data: { closed: true } });
      },
      "Daemon.call": (...rawArgs: unknown[]) => {
        const method = String(rawArgs[0] ?? "");
        const paramsJson = typeof rawArgs[1] === "string" ? rawArgs[1] : "";
        const params = paramsJson ? (JSON.parse(paramsJson) as Record<string, unknown>) : {};
        calls.push({ method, params });

        const ok = (data: unknown) => JSON.stringify({ ok: true, data });
        const err = (code: string, detail: string) =>
          JSON.stringify({ ok: false, error: { code, jsonrpc_code: -32000, detail } });

        switch (method) {
          case "daemon.hello":
            return ok({
              status: {
                daemon_version: "2.0.0-test",
                protocol_version: 2,
                pid: 4242,
                socket_path: "/tmp/test.sock",
                db_path: "/tmp/test.db",
                ready_agents: 2,
                active_runs: 0,
                latest_event_seq: 11,
              },
              protocol_version: 2,
              server_time: Date.now(),
            });
          case "workspace.list":
            return ok({ workspaces });
          case "workspace.create":
            return err("IO_ERROR", "Could not register this folder");
          case "agent.list":
          case "agent.probe":
            return ok({ agents: agentsList });
          case "thread.list":
            return ok({
              threads: [
                {
                  id: "thr_1",
                  workspace_id: "ws_1",
                  project_id: null,
                  title: "重构网关容灾与能力中枢",
                  mode: "engineering",
                  active_run_id: waiting ? queued.id : null,
                  archived: false,
                  last_agent_id: "codex",
                  created_at: 1,
                  updated_at: 100,
                },
              ],
            });
          case "thread.get":
            return ok({
              thread: {
                id: "thr_1",
                workspace_id: "ws_1",
                project_id: null,
                title: "重构网关容灾与能力中枢",
                mode: "engineering",
                active_run_id: waiting ? queued.id : null,
                archived: false,
                last_agent_id: "codex",
                created_at: 1,
                updated_at: 100,
              },
              messages: waiting ? [{
                id: "m1", thread_id: queued.thread_id, run_id: queued.id, node_id: null,
                role: "user", agent_id: null, content_md: queued.prompt, tag: null, created_at: 10,
              }] : [
                {
                  id: "m1",
                  thread_id: "thr_1",
                  run_id: "run_1",
                  node_id: null,
                  role: "user",
                  agent_id: null,
                  content_md: "使用 @mcp:github 和 $code-review-checklist 排查 PR #42 回归并补齐测试",
                  tag: null,
                  created_at: 10,
                },
                {
                  id: "m2",
                  thread_id: "thr_1",
                  run_id: "run_1",
                  node_id: "node_1",
                  role: "assistant",
                  agent_id: "codex",
                  content_md: "已接管上下文并通过 `github__search_repositories` 核对变更，全部 61 项单测通过。",
                  tag: null,
                  created_at: 20,
                },
              ],
              // The earlier snapshot must not erase a newer run_updated queue position.
              runs: waiting ? [{ ...queued, waiting_reason: null, updated_at: 10 }] : [
                {
                  id: "run_1",
                  thread_id: "thr_1",
                  workspace_id: "ws_1",
                  shape: "single",
                  isolation: "worktree_cow",
                  status: "succeeded",
                  prompt: "使用 @mcp:github 和 $code-review-checklist 排查 PR #42 回归并补齐测试",
                  created_at: 10,
                  finished_at: 20,
                },
              ],
              nodes: [
                {
                  id: "node_1",
                  run_id: "run_1",
                  node_key: "main",
                  kind: "agent",
                  label: "Codex CLI",
                  agent_id: "codex",
                  model: "gpt-5.4",
                  status: waiting ? "pending" : "succeeded",
                  deps: [],
                  worktree_path: null,
                  input_text: "",
                  output_md: waiting ? "" : "已接管上下文并通过 `github__search_repositories` 核对变更，全部 61 项单测通过。",
                  error_message: null,
                  started_at: waiting ? null : 11,
                  finished_at: waiting ? null : 20,
                },
              ],
              patches: [],
            });
          case "attention.list":
            return ok({ items: [], actionable_count: 0, unread_activity_count: 0 });
          case "events.replay":
            return ok({ events: [], latest_seq: 11, needs_snapshot: false });
          case "workflow.templates":
            return ok({ templates: [] });
          case "memory.list":
            return ok({ items: [] });
          case "rule.list":
            return ok({ rules: [] });
          case "provider.presets":
            return ok({ presets: makePresets() });
          case "provider.list":
            return ok({ providers: [], health: [] });
          case "routing.list":
            return ok({ groups: [] });
          case "gateway.status":
            return ok({
              running: true,
              listen_url: "http://127.0.0.1:43123",
              providers_count: 0,
              routing_groups_count: 0,
              health: [],
            });
          case "auto_routing.preview":
            return ok({ slot: { agent_id: "codex", label: "Codex" }, reason: "匹配本机测试规则" });
          case "auto_routing.get":
            return ok({
              config: {
                default_slot: {
                  id: "claude::native_official",
                  label: "Claude Code · 官方登录",
                  agent_id: "claude",
                  binding: { mode: "native_official" },
                  model: null,
                  enabled: true,
                },
                rules: [
                  {
                    id: "rule_review",
                    name: "架构评审",
                    keywords: ["review", "架构", "评审"],
                    access_filter: "read_only",
                    target: {
                      id: "claude::native_official",
                      label: "Claude Code · 官方登录",
                      agent_id: "claude",
                      binding: { mode: "native_official" },
                      model: null,
                      enabled: true,
                    },
                    enabled: true,
                  },
                ],
                failover_chain: [
                  {
                    id: "claude::native_official",
                    label: "Claude Code · 官方登录",
                    agent_id: "claude",
                    binding: { mode: "native_official" },
                    model: null,
                    enabled: true,
                  },
                  {
                    id: "codex::native_official",
                    label: "Codex CLI · 官方登录",
                    agent_id: "codex",
                    binding: { mode: "native_official" },
                    model: null,
                    enabled: true,
                  },
                ],
                failover_policy: "smart_tiered",
              },
              cooldowns: [
                {
                  slot_key: "claude::native_official",
                  state: "cooling_down",
                  failure_kind: "quota_exhausted",
                  cooldown_remaining_secs: 285,
                  consecutive_failures: 1,
                  last_error: "5h quota limit reached",
                },
              ],
            });
          case "skill.list":
            return ok({ skills });
          case "skill.read": {
            const id = String(params.skill_id || "");
            const sk = skills.find((s) => s.id === id) ?? skills[0];
            const content = skillContents.get(id) ?? "";
            return ok({
              skill: sk,
              skill_md: content,
              file_path: String(params.relative_path || "SKILL.md"),
              file_content: content,
              files: [
                {
                  relative_path: "SKILL.md",
                  absolute_path: "/Users/macbook/.legato/skills/code-review-checklist/SKILL.md",
                  size_bytes: 180,
                  is_script: false,
                  is_binary: false,
                },
                {
                  relative_path: "scripts/lint_diff.sh",
                  absolute_path: "/Users/macbook/.legato/skills/code-review-checklist/scripts/lint_diff.sh",
                  size_bytes: 512,
                  is_script: true,
                  is_binary: false,
                },
              ],
            });
          }
          case "skill.history":
            return ok({
              revisions: [
                {
                  revision_id: "rev_2",
                  note: "补充并发安全核对清单",
                  content_hash: "sha256:1111",
                  size_bytes: 180,
                  created_at: Date.now() - 3_600_000,
                },
                {
                  revision_id: "rev_1",
                  note: "初始安装快照",
                  content_hash: "sha256:0000",
                  size_bytes: 140,
                  created_at: Date.now() - 86_400_000,
                },
              ],
            });
          case "skill.save": {
            const id = String(params.skill_id || "");
            skillContents.set(id, String(params.content || ""));
            const sk = skills.find((s) => s.id === id);
            if (!sk) return err("NOT_FOUND", "skill missing");
            return ok({
              skill: sk,
              revision: {
                revision_id: "rev_3",
                note: "已保存",
                content_hash: "sha256:3333",
                size_bytes: 200,
                created_at: Date.now(),
              },
              validation_issues: [],
            });
          }
          case "skill.delete": {
            const id = String(params.skill_id || "");
            const force = Boolean(params.force);
            if (!force) {
              return ok({
                deleted: false,
                warnings: [{ workflow_id: "wf_ci", workflow_name: "PR 审查工作流", matched_text: "$code-review-checklist" }],
              });
            }
            const idx = skills.findIndex((s) => s.id === id);
            if (idx >= 0) skills.splice(idx, 1);
            return ok({ deleted: true, warnings: [] });
          }
          case "mcp.list":
            return ok({ servers, strict_harnesses: strictHarnesses });
          case "mcp.parse_json":
            return ok({
              drafts: [
                {
                  name: "postgres",
                  transport: "stdio",
                  command: "npx",
                  args: ["-y", "@modelcontextprotocol/server-postgres@0.6.2", "postgresql://localhost/db"],
                  cwd: null,
                  env: {},
                  secret_env_keys: ["DATABASE_URL"],
                  url: null,
                  headers: {},
                  secret_header_keys: [],
                  suggested_instance_policy: "workspace",
                  pinned_version: "0.6.2",
                  requires_stdio_confirmation: true,
                  content_hash: "sha256:pg",
                },
              ],
            });
          case "mcp.import_json": {
            const created: McpServerView = {
              id: "mcp_pg",
              name: "postgres",
              slug: "postgres",
              description: "",
              transport: "stdio",
              command: "npx",
              args: ["-y", "@modelcontextprotocol/server-postgres@0.6.2"],
              cwd: null,
              env: {},
              secret_env_keys: ["DATABASE_URL"],
              url: null,
              headers: {},
              secret_header_keys: [],
              oauth: {
                enabled: false,
                scopes: [],
                has_client_secret: false,
              },
              oauth_status: "none",
              instance_policy: "workspace",
              direct_mode: false,
              scope: "global",
              workspace_ids: [],
              harnesses: [],
              enabled: true,
              timeout_ms: 30_000,
              source_kind: "pasted_json",
              source_harness: null,
              source_path: null,
              content_hash: "sha256:pg",
              pinned_version: "0.6.2",
              latest_known_version: null,
              default_tool_approval: "auto",
              sampling_policy: "ask",
              stdio_confirmed: Boolean(params.confirm_stdio),
              health: params.confirm_stdio ? "ready" : "needs_confirmation",
              health_error: null,
              protocol_version: null,
              server_version: null,
              tools: [],
              resources: [],
              prompts: [],
              running_instances: 0,
              created_at: Date.now(),
              updated_at: Date.now(),
            };
            servers.push(created);
            return ok({ servers: [created] });
          }
          case "mcp.confirm_stdio": {
            const srv = servers.find((s) => s.id === params.server_id);
            if (!srv) return err("NOT_FOUND", "missing server");
            srv.stdio_confirmed = true;
            srv.health = "ready";
            return ok(srv);
          }
          case "orchestration.resource_status":
            return ok(resources);
          case "orchestration.set_concurrency_limits":
            resources.global_limit = Number(params.global_limit);
            resources.workspace_limit = Number(params.workspace_limit);
            return ok(resources);
          case "patch.merge_settings":
            return ok({ workspace_id: params.workspace_id, enabled: params.enabled ?? true });
          case "policy.list":
            return ok({ rules: [], strict_workflow_safety: false });
          case "policy.list_session_grants":
            return ok({ rules: granted && params.thread_id === "thr_1" ? [{
              id: "session-1", name: "Allow cargo test", enabled: true, effect: "allow",
              scope: { kind: "session", thread_id: "thr_1" }, origin: "session_allow_similar",
              target: { kind: "command_exec", harness_id: "claude", command_pattern: "cargo test*", cwd_glob: "/Users/demo/Legato" },
              created_at: 1, updated_at: 1,
            }] : [], strict_workflow_safety: false });
          case "policy.revoke":
            if (params.rule_id !== "session-1") return err("NOT_FOUND", "unknown grant");
            granted = false;
            return ok({ deleted: true });
          case "policy.upsert":
            return ok({ ...params, id: "rule-1", created_at: 1, updated_at: 1 });
          case "mcp.discovery_config_get":
            return ok(discovery);
          case "mcp.discovery_config_set": {
            const config = params.config as McpDiscoveryConfig;
            // The daemon returns sorted workspace IDs. Keep the original request for assertions.
            discovery = { ...config, code_mode_workspace_ids: [...config.code_mode_workspace_ids].sort() };
            return ok(discovery);
          }
          case "mcp.set_tool_policy": {
            const srv = servers.find((s) => s.id === params.server_id);
            if (!srv) return err("NOT_FOUND", "missing server");
            const tool = srv.tools.find((t) => t.name === params.tool_name);
            if (tool && params.approval) tool.approval = params.approval as "auto" | "ask" | "deny";
            if (tool && typeof params.pinned === "boolean") tool.pinned = params.pinned;
            if (tool && typeof params.enabled === "boolean") tool.enabled = params.enabled;
            return ok(srv);
          }
          case "mcp.set_strict_mode": {
            const hid = String(params.harness_id || "");
            if (params.strict) {
              strictHarnesses = [...new Set([...strictHarnesses, hid])];
            } else {
              strictHarnesses = strictHarnesses.filter((x) => x !== hid);
            }
            return ok({ strict_harnesses: strictHarnesses });
          }
          case "mcp.audit_list":
            return ok({
              entries: [
                {
                  id: "aud_1",
                  server_id: "mcp_github",
                  server_name: "GitHub",
                  tool_name: "search_repositories",
                  namespaced_name: "github__search_repositories",
                  harness_id: "codex",
                  run_id: "run_1",
                  approval_outcome: "auto_allowed",
                  is_error: false,
                  duration_ms: 142,
                  created_at: Date.now() - 25_000,
                },
              ],
            });
          case "capability.scan":
            return ok(scanResult);
          case "capability.import":
            scanResult = {
              ...scanResult,
              unimported_mcp_count: 0,
              unimported_skill_count: 0,
              diverged_mcp_count: 0,
              diverged_skill_count: 0,
            };
            return ok({
              imported_mcps: [],
              imported_skills: [],
              skipped: [],
            });
          default:
            return ok({});
        }
      },
    },
  };

  return { modules, calls };
}

test("Capabilities Hub, 3-Group Providers, Auto-Routing Cooldowns, and Handoff Receipt work end-to-end", async () => {
  const mock = createCapabilityMockDaemon();
  const app = await open("../App.tsx", {
    width: 1240,
    height: 820,
    platform: "macos",
    modules: mock.modules,
  });

  // 1. Open the thread from sidebar, verify automatic failover handoff receipt card & inline expansion
  await app.waitFor("id:session-1");
  await app.press("id:session-1");
  await app.waitFor("id:handoff-receipt-1");
  expect(app.shows("id:handoff-receipt-1")).toBe(true);
  await app.press("id:handoff-toggle-1");
  await app.waitFor("id:handoff-inspect-ctx-1");

  // 2. Open Settings -> Skills & MCP unified capability hub
  await app.waitFor("id:settings");
  await app.press("id:settings");
  await app.waitFor("id:hub-Skills 与 MCP");
  await app.press("id:hub-Skills 与 MCP");
  await app.waitFor("id:capabilities-panel");

  // Verify native detection banner & batch import flow
  await app.waitFor("id:capabilities-detected-banner");
  await app.press("id:capabilities-open-import-btn");
  await app.waitFor("id:capability-import-view");
  await app.press("id:cap-import-submit");
  await app.waitUntil(() => mock.calls.some((c) => c.method === "capability.import"));

  // Open Skill Detail -> verify editor & workflow warning uninstall dialog
  await app.waitFor("id:skill-open-code-review-checklist");
  await app.press("id:skill-open-code-review-checklist");
  await app.waitFor("id:skill-detail-view");
  await app.waitFor("id:skill-editor-textarea");
  await app.press("id:skill-delete-trigger");
  await app.waitFor("id:skill-confirm-delete-btn");
  // First click hits force: false -> workflow warning appears and dialog remains open!
  await app.press("id:skill-confirm-delete-btn");
  await app.waitUntil(() => mock.calls.some((c) => c.method === "skill.delete" && c.params.force === false));
  expect(app.shows("id:skill-confirm-delete-btn")).toBe(true);
  // Second click confirms force: true
  await app.press("id:skill-confirm-delete-btn");
  await app.waitUntil(() => mock.calls.some((c) => c.method === "skill.delete" && c.params.force === true));

  // Switch to MCP tab -> verify JSON paste preview + stdio confirm + per-Harness strict mode
  await app.waitFor("id:cap-tab-mcp");
  await app.press("id:cap-tab-mcp");
  await app.waitFor("id:mcp-row-github");
  await app.press("id:capabilities-add-btn");
  await app.waitFor("id:mcp-install-view");
  await app.type(
    "id:mcp-json-input",
    '{"mcpServers":{"postgres":{"command":"npx","args":["-y","@modelcontextprotocol/server-postgres@0.6.2"]}}}',
  );
  await app.press("id:mcp-json-parse-btn");
  await app.waitFor("id:mcp-json-confirm-stdio");
  await app.press("id:mcp-json-confirm-stdio");
  await app.press("id:mcp-json-import-btn");
  await app.waitUntil(() => mock.calls.some((c) => c.method === "mcp.import_json" && c.params.confirm_stdio === true));

  // Open GitHub MCP Detail -> view audit log
  await app.waitFor("id:mcp-open-github");
  await app.press("id:mcp-open-github");
  await app.waitFor("id:mcp-detail-view");
  await app.press("id:mcp-tool-pin-search_repositories");
  await app.waitUntil(() => mock.calls.some(({method, params}) =>
    method === "mcp.set_tool_policy" && params.pinned === true && params.tool_name === "search_repositories"));
  await app.press("id:mcp-tool-argrule-create_pull_request");
  await app.waitFor("id:mcp-tool-argrule-form-create_pull_request");
  await app.press("id:mcp-audit-toggle");
  await app.waitUntil(() => mock.calls.some((c) => c.method === "mcp.audit_list"));
  await app.press("id:mcp-detail-back");

  // Toggle strict mode for Claude Code
  await app.waitFor("id:capabilities-strict-toggle");
  await app.press("id:capabilities-strict-toggle");
  await app.waitFor("id:strict-mode-claude");
  await app.press("id:strict-mode-claude");
  await app.waitUntil(() => mock.calls.some((c) => c.method === "mcp.set_strict_mode" && c.params.harness_id === "claude"));

  // 3. Switch to Providers & Gateway -> verify 3 preset groups (Cloud API / Coding Plan / Local Models)
  await app.press("id:settings-providers");
  await app.waitFor("id:providers-panel");
  await app.waitFor("id:preset-group-cloud");
  await app.waitFor("id:preset-group-coding-plan");
  await app.waitFor("id:preset-group-local");
  expect(app.shows("id:quick-preset-openrouter")).toBe(true);
  expect(app.shows("id:quick-preset-kimi-coding")).toBe(true);
  expect(app.shows("id:quick-preset-ollama")).toBe(true);

  // 4. Switch to Auto-Routing -> verify failover chain & cooldown display
  await app.press("id:hub-自动路由");
  await app.waitFor("id:auto-routing-panel");
  await app.waitFor("id:failover-slot-row-0");
  expect(app.shows("id:reset-all-cooldowns-btn")).toBe(true);
}, 30000);


test("Code Mode preserves other workspaces and discovery options across independent switches", async () => {
  const mock = createCapabilityMockDaemon();
  const app = await open("../App.tsx", {
    width: 1320, height: 960, platform: "macos", modules: mock.modules,
    storage: { "legato.v2.locale": "zh-CN" },
  });
  await app.waitFor("id:settings");
  await app.press("id:settings");
  await app.press("id:hub-Skills 与 MCP");
  await app.waitFor("id:cap-tab-mcp");
  await app.press("id:cap-tab-mcp");
  const saves = () => mock.calls.filter(c => c.method === "mcp.discovery_config_set");
  const toggle = async (scope: "global" | "workspace") => {
    const count = saves().length;
    const id = `id:mcp-code-mode-${scope}`;
    await app.waitUntil(() => app.enabled(id));
    await app.press(id);
    await app.waitUntil(() => saves().length === count + 1);
  };
  await app.waitFor("在「Legato」中启用 Code Mode");
  await toggle("global");
  await toggle("workspace");
  await toggle("global");
  await toggle("workspace");
  const options = { mode: "auto", progressive_threshold: 40 };
  expect(saves().map(c => c.params.config)).toEqual([
    { ...options, code_mode_enabled: true, code_mode_workspace_ids: ["ws_other"] },
    { ...options, code_mode_enabled: true, code_mode_workspace_ids: ["ws_other", "ws_1"] },
    { ...options, code_mode_enabled: false, code_mode_workspace_ids: ["ws_1", "ws_other"] },
    { ...options, code_mode_enabled: false, code_mode_workspace_ids: ["ws_other"] },
  ]);
}, 20000);

test("Code Mode never opts another workspace in for an unregistered project folder", async () => {
  const mock = createCapabilityMockDaemon();
  const app = await open("../App.tsx", {
    width: 1240, height: 820, platform: "macos",
    storage: { "legato.v2.locale": "en-US" },
    modules: { "legato-native": {
      ...mock.modules["legato-native"],
      "Daemon.pickFolder": () => JSON.stringify({ ok: true, data: { path: "/tmp/unregistered" } }),
    } },
  });
  // The picker still returns the selected path when workspace.create fails.
  await app.waitFor("id:select-project");
  await app.press("id:select-project");
  await app.press("id:open-folder");
  await app.waitFor("unregistered");
  expect(mock.calls.some(c => c.method === "workspace.create")).toBe(true);
  await app.waitFor("id:settings");
  await app.press("id:settings");
  await app.press("id:hub-Skills 与 MCP");
  await app.waitFor("Select a workspace first.");
  await app.waitUntil(() => app.enabled("id:mcp-code-mode-global"));
  expect(app.enabled("id:mcp-code-mode-workspace")).toBe(false);
  expect(mock.calls.some(c => c.method === "mcp.discovery_config_set")).toBe(false);
}, 20000);

test("MCP discovery blocks writes after a failed read and retries a failed Code Mode save", async () => {
  const mock = createCapabilityMockDaemon();
  const native = mock.modules["legato-native"];
  const call = native["Daemon.call"];
  const failOnce = new Set(["mcp.discovery_config_get", "mcp.discovery_config_set"]);
  native["Daemon.call"] = (...args) => failOnce.delete(String(args[0]))
    ? JSON.stringify({ ok: false, error: { code: "IO_ERROR", jsonrpc_code: -32000, detail: "offline" } })
    : call(...args);
  const app = await open("../App.tsx", {
    width: 1240, height: 820, platform: "macos", modules: mock.modules,
    storage: { "legato.v2.locale": "en-US" },
  });
  await app.waitFor("id:settings");
  await app.press("id:settings");
  await app.press("id:hub-Skills 与 MCP");
  await app.waitFor("id:mcp-discovery-reload");
  expect(app.enabled("id:mcp-code-mode-global")).toBe(false);
  expect(app.enabled("id:mcp-code-mode-workspace")).toBe(false);
  await app.press("id:mcp-discovery-reload");
  await app.waitUntil(() => app.enabled("id:mcp-code-mode-global"));
  await app.press("id:mcp-code-mode-global");
  await app.waitFor("Couldn’t save MCP settings. Try again.");
  await app.press("id:mcp-code-mode-global");
  const saved = () => mock.calls.find(c => c.method === "mcp.discovery_config_set");
  await app.waitUntil(() => !!saved());
  expect(saved()!.params.config).toEqual({
    mode: "auto", progressive_threshold: 40, code_mode_enabled: true, code_mode_workspace_ids: ["ws_other"],
  });
}, 20000);

test("Guardrails require complete argument conditions and preserve workspace scope", async () => {
  const mock = createCapabilityMockDaemon();
  const app = await open("../App.tsx", {
    width: 1320, height: 960, platform: "macos", modules: mock.modules,
    storage: { "legato.v2.locale": "zh-CN" },
  });
  await app.waitFor("id:session-1");
  await app.press("id:session-1");
  await app.press("id:settings");
  await app.waitFor("id:settings-guardrails");
  await app.press("id:settings-guardrails");
  await app.waitFor("id:guardrails-add-toggle");
  const mergeCalls = () => mock.calls.filter(c => c.method === "patch.merge_settings");
  await app.waitUntil(() => app.enabled("id:guardrails-merge-verify-switch"));
  expect(mergeCalls()[0]!.params).toEqual({ workspace_id: "ws_1" });
  await app.press("id:guardrails-merge-verify-switch");
  await app.waitUntil(() => mergeCalls().some(c => c.params.enabled === false));
  expect(mergeCalls().at(-1)!.params).toEqual({ workspace_id: "ws_1", enabled: false });
  await app.press("id:guardrails-add-toggle");
  await app.press("id:guardrails-select-target");
  await app.press("MCP 工具与参数条件");
  await app.waitFor("id:guardrails-input-arg-path");
  await app.type("id:guardrails-input-name", "URL filter");
  await app.type("id:guardrails-input-arg-path", "url");
  await app.press("id:guardrails-submit");
  await app.waitFor("id:guardrails-error");
  expect(mock.calls.some((c) => c.method === "policy.upsert")).toBe(false);
  await app.type("id:guardrails-input-arg-value", "private.example");
  await app.press("id:guardrails-submit");
  await app.waitUntil(() => mock.calls.some((c) => c.method === "policy.upsert"));
  const saved = mock.calls.find((c) => c.method === "policy.upsert")!.params;
  expect(saved.scope).toEqual({ kind: "workspace", workspace_id: "ws_1" });
  expect(saved.target).toEqual({ kind: "mcp_tool", server_id: "*", tool_pattern: "*",
    arg_conditions: [{json_path:"url", op:"contains", value:"private.example"}] });
}, 20000);


test("Auto routing stays available when a real harness is ready", async () => {
  const mock = createCapabilityMockDaemon();
  const app = await open("../App.tsx", {
    width: 1320, height: 960, platform: "macos", modules: mock.modules,
    storage: { "legato.v2.locale": "zh-CN" },
  });
  await app.waitFor("id:launchpad-agent-codex");
  await app.press("id:launchpad-agent-codex");
  await app.press("id:launchpad-agent-auto");
  expect(app.shows("重新检测")).toBe(false);
  await app.type("id:composer", "检查项目中的测试");
  await app.waitUntil(() => app.enabled("id:send"));
  expect(app.shows("执行者设置")).toBe(false);
  await app.waitFor("自动路由 → Codex CLI");
  expect(app.shows("Codex CLI · 匹配本机测试规则 · Codex")).toBe(true);
  expect(app.shows("固定本次选择")).toBe(true);
  expect(app.enabled("id:send")).toBe(true);
  expect(mock.calls.find((c) => c.method === "auto_routing.preview")?.params.prompt).toBe("检查项目中的测试");
}, 20000);

test("Session grants show the command, harness and cwd and can be revoked", async () => {
  const mock = createCapabilityMockDaemon(true);
  const app = await open("../App.tsx", {
    width: 1320, height: 960, platform: "macos", modules: mock.modules,
    storage: { "legato.v2.locale": "zh-CN" },
  });
  await app.waitFor("id:session-1");
  await app.press("id:session-1");
  await app.waitFor("id:session-grants-count-badge");
  await app.press("id:access");
  await app.waitFor("id:session-grant-revoke-session-1");
  expect(app.shows("cargo test")).toBe(true);
  expect(app.shows("claude · /Users/demo/Legato")).toBe(true);
  await app.press("id:session-grant-revoke-session-1");
  await app.waitUntil(() => !app.shows("id:session-grants-count-badge"));
  expect(mock.calls.find((c) => c.method === "policy.revoke")?.params).toEqual({ rule_id: "session-1" });
  expect(app.shows("id:session-grants-section")).toBe(false);
}, 20000);

test("Concurrency settings validate both limits and persist them together", async () => {
  const mock = createCapabilityMockDaemon();
  const app = await open("../App.tsx", {
    width: 1320, height: 960, platform: "macos", modules: mock.modules,
    storage: { "legato.v2.locale": "zh-CN" },
  });
  await app.waitFor("id:settings");
  await app.press("id:settings");
  await app.press("id:settings-guardrails");
  await app.waitFor("id:concurrency-global");
  expect(app.texts()).toContain("全局并发上限");
  expect(app.texts()).toContain("每个工作区的并发上限");
  const saves = () => mock.calls.filter(c => c.method === "orchestration.set_concurrency_limits");
  expect(app.enabled("id:concurrency-save")).toBe(false);
  await app.type("id:concurrency-workspace", "1");
  await app.waitFor("工作区上限不能超过全局上限。");
  expect(app.enabled("id:concurrency-save")).toBe(false);
  expect(saves().length).toBe(0);
  await app.type("id:concurrency-global", "2");
  await app.press("id:concurrency-save");
  await app.waitFor("并发上限已保存。");
  expect(saves().map(c => c.params)).toEqual([{ global_limit: 62, workspace_limit: 31 }]);
  await app.press("id:settings-general");
  await app.press("id:settings-guardrails");
  await app.waitFor("全局运行中 2 / 62");
  expect(app.enabled("id:concurrency-save")).toBe(false);
}, 20000);

test("Concurrency retries failed reads and keeps edits after a failed save", async () => {
  const mock = createCapabilityMockDaemon();
  const native = mock.modules["legato-native"];
  const call = native["Daemon.call"];
  const failOnce = new Set(["orchestration.resource_status", "orchestration.set_concurrency_limits"]);
  native["Daemon.call"] = (...args) => failOnce.delete(String(args[0]))
    ? JSON.stringify({ ok: false, error: { code: "IO_ERROR", jsonrpc_code: -32000, detail: "offline" } })
    : call(...args);
  const app = await open("../App.tsx", {
    width: 1240, height: 820, platform: "macos", modules: mock.modules,
    storage: { "legato.v2.locale": "en-US" },
  });
  await app.waitFor("id:settings");
  await app.press("id:settings");
  await app.press("id:settings-guardrails");
  await app.waitFor("id:concurrency-retry");
  await app.press("id:concurrency-retry");
  await app.waitFor("id:concurrency-global");
  await app.type("id:concurrency-global", "4");
  await app.press("id:concurrency-save");
  await app.waitFor("Couldn’t save limits. Try again.");
  await app.press("id:concurrency-save");
  await app.waitFor("Concurrency limits saved.");
  expect(mock.calls.find(c => c.method === "orchestration.set_concurrency_limits")?.params)
    .toEqual({ global_limit: 64, workspace_limit: 3 });
}, 20000);

test("Concurrency run_updated shows queue position and limit over an older snapshot", async () => {
  const mock = createCapabilityMockDaemon(false, { kind: "waiting_concurrency_slot", position: 2, limit: 6 });
  const app = await open("../App.tsx", {
    width: 1240, height: 820, platform: "macos", modules: mock.modules,
    storage: { "legato.v2.locale": "en-US" },
  });
  await app.waitFor("id:session-1");
  await app.press("id:session-1");
  await app.waitFor("Queue position 2");
  expect(app.shows("1 queued")).toBe(true);
  expect(app.shows("Concurrency limit of 6 reached. Starts automatically when a slot opens.")).toBe(true);
}, 20000);

test("Concurrency run_updated shows the cooling slot and retry time", async () => {
  const mock = createCapabilityMockDaemon(false, {
    kind: "waiting_cooldown", slot_key: "codex::native_official", reset_at_ms: Date.now() + 120000,
  });
  const app = await open("../App.tsx", {
    width: 1240, height: 820, platform: "macos", modules: mock.modules,
    storage: { "legato.v2.locale": "zh-CN" },
  });
  await app.waitFor("id:session-1");
  await app.press("id:session-1");
  await app.waitFor("等待冷却结束");
  expect(app.texts().some(s => /Codex CLI 官方登录 .*\d.*后自动重试/.test(s))).toBe(true);
}, 20000);
