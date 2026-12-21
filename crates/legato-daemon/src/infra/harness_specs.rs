use std::path::{Path, PathBuf};

use legato_protocol::AgentCapabilities;

/// Wire/CLI dialect used to drive an external coding agent harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliDialect {
    ClaudeCode,
    Codex,
    GenericAcp,
}

/// Format of a Harness's native MCP configuration file (read-only discovery).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeMcpFormat {
    Json,
    CodexToml,
}

/// Const-friendly capability declaration embedded in `ALL_HARNESSES`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HarnessCapabilitiesSpec {
    pub streaming: bool,
    pub native_session_resume: bool,
    pub tool_permissions: bool,
    pub structured_diff: bool,
    pub vision: bool,
    pub cost_reporting: bool,
    pub live_steer: bool,
    pub mid_session_mode_switch: bool,
    pub inline_approval_note: bool,
    pub strict_mcp_isolation: bool,
    pub mcp_list_changed: bool,
    pub permission_limitation_note: Option<&'static str>,
}

impl HarnessCapabilitiesSpec {
    #[must_use]
    pub fn to_protocol(self) -> AgentCapabilities {
        AgentCapabilities {
            streaming: self.streaming,
            native_session_resume: self.native_session_resume,
            tool_permissions: self.tool_permissions,
            structured_diff: self.structured_diff,
            vision: self.vision,
            cost_reporting: self.cost_reporting,
            live_steer: self.live_steer,
            mid_session_mode_switch: self.mid_session_mode_switch,
            inline_approval_note: self.inline_approval_note,
            strict_mcp_isolation: self.strict_mcp_isolation,
            mcp_list_changed: self.mcp_list_changed,
            permission_limitation_note: self.permission_limitation_note.map(str::to_owned),
        }
    }
}

/// Single canonical declarative specification for one supported external CLI Harness.
///
/// Every subsystem in Legato (adapter discovery, protocol bridging, gateway env injection,
/// AGENTS.md deduplication, memory import/export, native MCP scanner, native Skill scanner)
/// reads its Harness metadata from `ALL_HARNESSES` — zero duplicate hardcoded tables.
#[derive(Debug, Clone, Copy)]
pub struct HarnessSpec {
    pub id: &'static str,
    pub aliases: &'static [&'static str],
    pub display_name: &'static str,
    pub binary_name: &'static str,
    pub dialect: CliDialect,
    pub default_model: &'static str,
    pub models: &'static [&'static str],
    pub reasoning_efforts: &'static [&'static str],
    pub capabilities: HarnessCapabilitiesSpec,
    pub install_hint: &'static str,
    pub login_hint: &'static str,
    /// Whether this CLI automatically reads `<workspace>/AGENTS.md` on startup.
    pub reads_agents_md_natively: bool,
    /// Whether this CLI follows the shared Agent Skills directory standard (`~/.agents/skills`, `.agents/skills`).
    pub reads_shared_agents_skills: bool,
    /// Whether this CLI automatically loads workspace project-level MCP configs (e.g. `.mcp.json`).
    pub reads_project_mcp_natively: bool,
    /// Relative segments under `$HOME` for this CLI's global instructions file (used by
    /// read-only import scan and explicit user-triggered `memory.export_to_cli`).
    pub global_rules_rel_path: &'static [&'static str],
    /// Read-only global MCP config files under `$HOME`.
    pub global_mcp_configs: &'static [(NativeMcpFormat, &'static [&'static str])],
    /// Read-only harness-specific project-level MCP config files under `<workspace>`.
    pub project_mcp_configs: &'static [(NativeMcpFormat, &'static [&'static str])],
    /// Read-only global Skill root directories under `$HOME`.
    pub global_skill_rel_dirs: &'static [&'static [&'static str]],
    /// Read-only project-level Skill root directories under `<workspace>`.
    pub project_skill_rel_dirs: &'static [&'static [&'static str]],
}

impl HarnessSpec {
    /// Join relative segments onto `base` (`$HOME` or `<workspace>`).
    #[must_use]
    pub fn join_rel(base: &Path, segments: &[&str]) -> PathBuf {
        let mut out = base.to_path_buf();
        for seg in segments {
            out.push(seg);
        }
        out
    }

    #[must_use]
    pub fn global_rules_display_label(&self) -> String {
        format!("~/{}", self.global_rules_rel_path.join("/"))
    }

    #[must_use]
    pub fn agent_capabilities(&self) -> AgentCapabilities {
        self.capabilities.to_protocol()
    }
}

pub const ALL_HARNESSES: &[HarnessSpec] = &[
    HarnessSpec {
        id: "claude",
        aliases: &["claude", "claude-code"],
        display_name: "Claude Code",
        binary_name: "claude",
        dialect: CliDialect::ClaudeCode,
        default_model: "claude-sonnet-4-6",
        models: &["claude-sonnet-4-6", "claude-opus-4-6", "claude-haiku-4-5"],
        reasoning_efforts: &["low", "medium", "high"],
        capabilities: HarnessCapabilitiesSpec {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: true,
            vision: true,
            cost_reporting: true,
            live_steer: true,
            mid_session_mode_switch: false,
            inline_approval_note: true,
            strict_mcp_isolation: true,
            mcp_list_changed: true,
            permission_limitation_note: None,
        },
        install_hint: "npm install -g @anthropic-ai/claude-code",
        login_hint: "claude login",
        reads_agents_md_natively: false,
        reads_shared_agents_skills: false,
        reads_project_mcp_natively: true,
        global_rules_rel_path: &[".claude", "CLAUDE.md"],
        global_mcp_configs: &[
            (NativeMcpFormat::Json, &[".claude.json"]),
            (NativeMcpFormat::Json, &[".claude", "settings.json"]),
        ],
        project_mcp_configs: &[],
        global_skill_rel_dirs: &[&[".claude", "skills"]],
        project_skill_rel_dirs: &[&[".claude", "skills"]],
    },
    HarnessSpec {
        id: "codex",
        aliases: &["codex", "codex-cli"],
        display_name: "Codex CLI",
        binary_name: "codex",
        dialect: CliDialect::Codex,
        default_model: "gpt-5.3-codex",
        models: &["gpt-5.3-codex", "gpt-5.2", "o4-mini"],
        reasoning_efforts: &["low", "medium", "high"],
        capabilities: HarnessCapabilitiesSpec {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: true,
            vision: true,
            cost_reporting: true,
            live_steer: true,
            mid_session_mode_switch: false,
            inline_approval_note: false,
            strict_mcp_isolation: true,
            mcp_list_changed: true,
            permission_limitation_note: None,
        },
        install_hint: "npm install -g @openai/codex",
        login_hint: "codex login",
        reads_agents_md_natively: true,
        reads_shared_agents_skills: true,
        reads_project_mcp_natively: false,
        global_rules_rel_path: &[".codex", "AGENTS.md"],
        global_mcp_configs: &[(NativeMcpFormat::CodexToml, &[".codex", "config.toml"])],
        project_mcp_configs: &[],
        global_skill_rel_dirs: &[&[".codex", "skills"]],
        project_skill_rel_dirs: &[&[".codex", "skills"]],
    },
    HarnessSpec {
        id: "agy",
        aliases: &["agy", "antigravity"],
        display_name: "Antigravity",
        binary_name: "agy",
        dialect: CliDialect::GenericAcp,
        default_model: "gemini-2.5-pro",
        models: &["gemini-2.5-pro", "gemini-2.5-flash"],
        reasoning_efforts: &["medium", "high"],
        capabilities: HarnessCapabilitiesSpec {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: true,
            vision: true,
            cost_reporting: false,
            live_steer: false,
            mid_session_mode_switch: true,
            inline_approval_note: false,
            strict_mcp_isolation: false,
            mcp_list_changed: false,
            permission_limitation_note: None,
        },
        install_hint: "Install Antigravity CLI and ensure `agy` is in PATH",
        login_hint: "agy",
        reads_agents_md_natively: false,
        reads_shared_agents_skills: true,
        reads_project_mcp_natively: false,
        global_rules_rel_path: &[".gemini", "GEMINI.md"],
        global_mcp_configs: &[
            (
                NativeMcpFormat::Json,
                &[".gemini", "config", "mcp_config.json"],
            ),
            (
                NativeMcpFormat::Json,
                &[".gemini", "antigravity-cli", "mcp_config.json"],
            ),
            (NativeMcpFormat::Json, &[".gemini", "settings.json"]),
        ],
        project_mcp_configs: &[],
        global_skill_rel_dirs: &[
            &[".gemini", "config", "skills"],
            &[".gemini", "antigravity-cli", "skills"],
        ],
        project_skill_rel_dirs: &[&[".gemini", "skills"]],
    },
    HarnessSpec {
        id: "opencode",
        aliases: &["opencode"],
        display_name: "OpenCode",
        binary_name: "opencode",
        dialect: CliDialect::GenericAcp,
        default_model: "default",
        models: &["default"],
        reasoning_efforts: &["medium"],
        capabilities: HarnessCapabilitiesSpec {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: true,
            vision: false,
            cost_reporting: true,
            live_steer: false,
            mid_session_mode_switch: true,
            inline_approval_note: false,
            strict_mcp_isolation: true,
            mcp_list_changed: true,
            permission_limitation_note: None,
        },
        install_hint: "brew install anomalyco/tap/opencode",
        login_hint: "opencode auth login",
        reads_agents_md_natively: true,
        reads_shared_agents_skills: true,
        reads_project_mcp_natively: true,
        global_rules_rel_path: &[".config", "opencode", "AGENTS.md"],
        global_mcp_configs: &[(
            NativeMcpFormat::Json,
            &[".config", "opencode", "opencode.json"],
        )],
        project_mcp_configs: &[(NativeMcpFormat::Json, &["opencode.json"])],
        global_skill_rel_dirs: &[&[".config", "opencode", "skills"]],
        project_skill_rel_dirs: &[&[".opencode", "skills"]],
    },
    HarnessSpec {
        id: "kimi",
        aliases: &["kimi", "kimi-code"],
        display_name: "Kimi CLI",
        binary_name: "kimi",
        dialect: CliDialect::GenericAcp,
        default_model: "kimi-k2",
        models: &["kimi-k2"],
        reasoning_efforts: &["medium"],
        capabilities: HarnessCapabilitiesSpec {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: false,
            vision: true,
            cost_reporting: false,
            live_steer: false,
            mid_session_mode_switch: true,
            inline_approval_note: false,
            strict_mcp_isolation: false,
            mcp_list_changed: false,
            permission_limitation_note: None,
        },
        install_hint: "curl -fsSL https://code.kimi.com/kimi-code/install.sh | bash",
        login_hint: "kimi login",
        reads_agents_md_natively: false,
        reads_shared_agents_skills: true,
        reads_project_mcp_natively: false,
        global_rules_rel_path: &[".kimi", "AGENTS.md"],
        global_mcp_configs: &[
            (NativeMcpFormat::Json, &[".kimi-code", "mcp.json"]),
            (NativeMcpFormat::CodexToml, &[".kimi-code", "config.toml"]),
        ],
        project_mcp_configs: &[],
        global_skill_rel_dirs: &[&[".kimi-code", "skills"], &[".kimi", "skills"]],
        project_skill_rel_dirs: &[&[".kimi-code", "skills"], &[".kimi", "skills"]],
    },
    HarnessSpec {
        id: "dsh",
        aliases: &["dsh", "deepseek", "deepseek-cli"],
        display_name: "DeepSeek CLI",
        binary_name: "dsh",
        dialect: CliDialect::GenericAcp,
        default_model: "deepseek-reasoner",
        models: &["deepseek-reasoner", "deepseek-chat"],
        reasoning_efforts: &["medium", "high"],
        capabilities: HarnessCapabilitiesSpec {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: false,
            vision: false,
            cost_reporting: false,
            live_steer: false,
            mid_session_mode_switch: true,
            inline_approval_note: false,
            strict_mcp_isolation: false,
            mcp_list_changed: false,
            permission_limitation_note: None,
        },
        install_hint: "npm install -g @deepseek-ai/dsh",
        login_hint: "Set DEEPSEEK_API_KEY in environment or configure dsh account",
        reads_agents_md_natively: false,
        reads_shared_agents_skills: true,
        reads_project_mcp_natively: false,
        global_rules_rel_path: &[".dsh", "AGENTS.md"],
        global_mcp_configs: &[(NativeMcpFormat::Json, &[".dsh", "mcp.json"])],
        project_mcp_configs: &[],
        global_skill_rel_dirs: &[&[".dsh", "skills"]],
        project_skill_rel_dirs: &[&[".dsh", "skills"]],
    },
    HarnessSpec {
        id: "pi",
        aliases: &["pi"],
        display_name: "Pi Agent",
        binary_name: "pi",
        dialect: CliDialect::GenericAcp,
        default_model: "default",
        models: &["default"],
        reasoning_efforts: &["medium"],
        capabilities: HarnessCapabilitiesSpec {
            streaming: true,
            native_session_resume: true,
            // Verified against Pi v1.10.0 (`docs/security.md`): built-in tools execute without
            // a per-tool approval prompt; control execution scope via `--tools` / `--no-tools`.
            tool_permissions: false,
            structured_diff: true,
            vision: false,
            cost_reporting: false,
            live_steer: true,
            mid_session_mode_switch: false,
            inline_approval_note: true,
            strict_mcp_isolation: true,
            mcp_list_changed: false,
            permission_limitation_note: Some(
                "Pi 内置工具不支持单次执行确认，通过启用/关闭工具集控制执行边界。",
            ),
        },
        install_hint: "npm install -g @earendil-works/pi-coding-agent",
        login_hint: "pi login",
        reads_agents_md_natively: true,
        reads_shared_agents_skills: true,
        reads_project_mcp_natively: true,
        global_rules_rel_path: &[".pi", "AGENTS.md"],
        global_mcp_configs: &[(NativeMcpFormat::Json, &[".pi", "agent", "mcp.json"])],
        project_mcp_configs: &[(NativeMcpFormat::Json, &[".pi", "mcp.json"])],
        global_skill_rel_dirs: &[&[".pi", "agent", "skills"]],
        project_skill_rel_dirs: &[&[".pi", "skills"]],
    },
];

/// Look up a Harness specification by canonical `id` or any supported alias (case-insensitive).
#[must_use]
pub fn find_harness(id_or_alias: &str) -> Option<&'static HarnessSpec> {
    let norm = id_or_alias.trim().to_ascii_lowercase();
    ALL_HARNESSES
        .iter()
        .find(|spec| spec.id == norm || spec.aliases.contains(&norm.as_str()))
}
