use std::collections::BTreeMap;

use legato_protocol::{
    HarnessPermissionSchema, NativePermissionDimension, NativePermissionOption,
    NativePermissionPreset, NativePermissionSelection, PermissionControlKind, PermissionMode,
    PermissionRiskTier,
};

/// One session mode dynamically advertised by an ACP server (`modes.availableModes`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredAcpMode {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
}

/// Canonical built-in Pi tool list verified against `@earendil-works/pi-coding-agent` v1.10.0.
pub const PI_ALL_TOOLS: &[&str] = &["read", "grep", "find", "ls", "edit", "write", "bash"];
pub const PI_READ_ONLY_TOOLS: &[&str] = &["read", "grep", "find", "ls"];

/// Build the full declarative native permission schema for any built-in or custom ACP Harness.
#[must_use]
pub fn permission_schema_for_harness(
    agent_id: &str,
    live_acp_modes: Option<&[DiscoveredAcpMode]>,
    live_current_mode_id: Option<&str>,
) -> HarnessPermissionSchema {
    match agent_id {
        "claude" => claude_schema(),
        "codex" => codex_schema(),
        "agy" => agy_schema(live_acp_modes, live_current_mode_id),
        "kimi" => kimi_schema(live_acp_modes, live_current_mode_id),
        "opencode" => opencode_schema(live_acp_modes, live_current_mode_id),
        "dsh" => dsh_schema(live_acp_modes, live_current_mode_id),
        "pi" => pi_schema(),
        _ => custom_acp_or_fallback_schema(live_acp_modes, live_current_mode_id),
    }
}

fn claude_schema() -> HarnessPermissionSchema {
    let options = vec![
        NativePermissionOption {
            id: "plan".to_owned(),
            label: "仅计划 / 只读".to_owned(),
            native_label: "plan".to_owned(),
            description: Some("只读分析与规划，不修改文件或执行写入命令".to_owned()),
            risk_tier: PermissionRiskTier::ReadOnly,
            requires_confirm: false,
            is_cli_default: false,
        },
        NativePermissionOption {
            id: "manual".to_owned(),
            label: "每次询问".to_owned(),
            native_label: "manual".to_owned(),
            description: Some("写入文件与执行命令前经 Legato 收件箱确认".to_owned()),
            risk_tier: PermissionRiskTier::Interactive,
            requires_confirm: false,
            is_cli_default: true,
        },
        NativePermissionOption {
            id: "acceptEdits".to_owned(),
            label: "自动编辑文件".to_owned(),
            native_label: "acceptEdits".to_owned(),
            description: Some("自动放行文件编辑，Shell 命令仍需确认".to_owned()),
            risk_tier: PermissionRiskTier::AutoEdit,
            requires_confirm: false,
            is_cli_default: false,
        },
        NativePermissionOption {
            id: "auto".to_owned(),
            label: "自主模式".to_owned(),
            native_label: "auto".to_owned(),
            description: Some("Claude 原生 auto 模式，低风险操作自动推进".to_owned()),
            risk_tier: PermissionRiskTier::AutoEdit,
            requires_confirm: false,
            is_cli_default: false,
        },
        NativePermissionOption {
            id: "dontAsk".to_owned(),
            label: "静默拒绝未授权项".to_owned(),
            native_label: "dontAsk".to_owned(),
            description: Some("不弹确认框，直接跳过需要审批的工具调用".to_owned()),
            risk_tier: PermissionRiskTier::ReadOnly,
            requires_confirm: false,
            is_cli_default: false,
        },
        NativePermissionOption {
            id: "bypassPermissions".to_owned(),
            label: "跳过全部权限检查".to_owned(),
            native_label: "bypassPermissions".to_owned(),
            description: Some("高危：直接修改文件并执行命令，仅用于可信仓库".to_owned()),
            risk_tier: PermissionRiskTier::FullAccess,
            requires_confirm: true,
            is_cli_default: false,
        },
    ];
    HarnessPermissionSchema {
        kind: PermissionControlKind::SingleSelect,
        supports_follow_cli_default: true,
        cli_default_summary: "遵循本地 ~/.claude 设置（交互审批由 Legato 接管）".to_owned(),
        presets: Vec::new(),
        dimensions: vec![NativePermissionDimension {
            key: "mode".to_owned(),
            label: "Claude Code 原生模式".to_owned(),
            options,
            default_option_id: "manual".to_owned(),
        }],
        available_tools: Vec::new(),
        discovered_live: false,
        recommended_workspace_default: NativePermissionSelection::Mode {
            mode_id: "manual".to_owned(),
        },
        recommended_worktree_default: NativePermissionSelection::Mode {
            mode_id: "acceptEdits".to_owned(),
        },
    }
}

fn codex_dims(sandbox: &str, approval_policy: &str) -> NativePermissionSelection {
    let mut values = BTreeMap::new();
    values.insert("sandbox".to_owned(), sandbox.to_owned());
    values.insert("approval_policy".to_owned(), approval_policy.to_owned());
    NativePermissionSelection::Dimensions { values }
}

pub(crate) fn codex_sandboxed_read(selection: &NativePermissionSelection) -> bool {
    matches!(selection, NativePermissionSelection::Dimensions { values }
        if values.len() == 2
            && values.get("sandbox").map(String::as_str) == Some("read-only")
            && values.get("approval_policy").map(String::as_str) == Some("on-request"))
}

fn codex_schema() -> HarnessPermissionSchema {
    let sandbox_dim = NativePermissionDimension {
        key: "sandbox".to_owned(),
        label: "沙盒范围 (sandbox)".to_owned(),
        default_option_id: "workspace-write".to_owned(),
        options: vec![
            NativePermissionOption {
                id: "read-only".to_owned(),
                label: "只读沙盒".to_owned(),
                native_label: "read-only".to_owned(),
                description: Some("仅可读取仓库，禁止写入文件系统".to_owned()),
                risk_tier: PermissionRiskTier::ReadOnly,
                requires_confirm: false,
                is_cli_default: false,
            },
            NativePermissionOption {
                id: "workspace-write".to_owned(),
                label: "工作区可写".to_owned(),
                native_label: "workspace-write".to_owned(),
                description: Some("限制在当前工作区目录内写入与运行命令".to_owned()),
                risk_tier: PermissionRiskTier::Interactive,
                requires_confirm: false,
                is_cli_default: true,
            },
            NativePermissionOption {
                id: "danger-full-access".to_owned(),
                label: "完全访问（无沙盒）".to_owned(),
                native_label: "danger-full-access".to_owned(),
                description: Some("高危：解除沙盒隔离并允许访问网络与外部路径".to_owned()),
                risk_tier: PermissionRiskTier::FullAccess,
                requires_confirm: true,
                is_cli_default: false,
            },
        ],
    };
    let approval_dim = NativePermissionDimension {
        key: "approval_policy".to_owned(),
        label: "审批策略 (approval_policy)".to_owned(),
        default_option_id: "on-request".to_owned(),
        options: vec![
            NativePermissionOption {
                id: "untrusted".to_owned(),
                label: "严格询问".to_owned(),
                native_label: "untrusted".to_owned(),
                description: Some("仅自动运行受信任只读命令，其余全部询问".to_owned()),
                risk_tier: PermissionRiskTier::Interactive,
                requires_confirm: false,
                is_cli_default: false,
            },
            NativePermissionOption {
                id: "on-request".to_owned(),
                label: "按需询问".to_owned(),
                native_label: "on-request".to_owned(),
                description: Some("模型发起审批请求时路由至 Legato 收件箱".to_owned()),
                risk_tier: PermissionRiskTier::Interactive,
                requires_confirm: false,
                is_cli_default: true,
            },
            NativePermissionOption {
                id: "never".to_owned(),
                label: "从不询问".to_owned(),
                native_label: "never".to_owned(),
                description: Some("在所选沙盒范围内自动放行，不打断等待审批".to_owned()),
                risk_tier: PermissionRiskTier::AutoEdit,
                requires_confirm: false,
                is_cli_default: false,
            },
        ],
    };

    let presets = vec![
        NativePermissionPreset {
            id: "read_only_strict".to_owned(),
            label: "只读审查".to_owned(),
            description: "read-only × untrusted".to_owned(),
            selection: codex_dims("read-only", "untrusted"),
            risk_tier: PermissionRiskTier::ReadOnly,
            requires_confirm: false,
        },
        NativePermissionPreset {
            id: "workspace_on_request".to_owned(),
            label: "工作区可写 · 按需询问".to_owned(),
            description: "workspace-write × on-request".to_owned(),
            selection: codex_dims("workspace-write", "on-request"),
            risk_tier: PermissionRiskTier::Interactive,
            requires_confirm: false,
        },
        NativePermissionPreset {
            id: "workspace_untrusted".to_owned(),
            label: "工作区可写 · 严格询问".to_owned(),
            description: "workspace-write × untrusted".to_owned(),
            selection: codex_dims("workspace-write", "untrusted"),
            risk_tier: PermissionRiskTier::Interactive,
            requires_confirm: false,
        },
        NativePermissionPreset {
            id: "workspace_auto".to_owned(),
            label: "工作区自动执行".to_owned(),
            description: "workspace-write × never".to_owned(),
            selection: codex_dims("workspace-write", "never"),
            risk_tier: PermissionRiskTier::AutoEdit,
            requires_confirm: false,
        },
        NativePermissionPreset {
            id: "danger_full".to_owned(),
            label: "完全访问 · 从不询问".to_owned(),
            description: "danger-full-access × never".to_owned(),
            selection: codex_dims("danger-full-access", "never"),
            risk_tier: PermissionRiskTier::FullAccess,
            requires_confirm: true,
        },
    ];

    HarnessPermissionSchema {
        kind: PermissionControlKind::MultiDimension,
        supports_follow_cli_default: true,
        cli_default_summary: "遵循本地 ~/.codex/config.toml 默认配置".to_owned(),
        presets,
        dimensions: vec![sandbox_dim, approval_dim],
        available_tools: Vec::new(),
        discovered_live: false,
        recommended_workspace_default: codex_dims("workspace-write", "on-request"),
        recommended_worktree_default: codex_dims("workspace-write", "never"),
    }
}

fn build_live_acp_options(
    live_modes: &[DiscoveredAcpMode],
    current_mode_id: Option<&str>,
) -> Vec<NativePermissionOption> {
    live_modes
        .iter()
        .map(|m| {
            let tier = infer_acp_mode_risk_tier(&m.id);
            NativePermissionOption {
                id: m.id.clone(),
                label: localize_acp_mode_label(&m.id, &m.name),
                native_label: m.id.clone(),
                description: m.description.clone(),
                risk_tier: tier,
                requires_confirm: tier == PermissionRiskTier::FullAccess,
                is_cli_default: current_mode_id == Some(m.id.as_str()),
            }
        })
        .collect()
}

fn agy_schema(
    live_acp_modes: Option<&[DiscoveredAcpMode]>,
    live_current_mode_id: Option<&str>,
) -> HarnessPermissionSchema {
    let (mut options, discovered_live) = match live_acp_modes {
        Some(modes) if !modes.is_empty() => (
            build_live_acp_options(modes, live_current_mode_id),
            true,
        ),
        _ => (
            vec![
                NativePermissionOption {
                    id: "plan".to_owned(),
                    label: "仅计划 / 只读".to_owned(),
                    native_label: "plan".to_owned(),
                    description: Some("只读分析与规划，不写入工作区".to_owned()),
                    risk_tier: PermissionRiskTier::ReadOnly,
                    requires_confirm: false,
                    is_cli_default: false,
                },
                NativePermissionOption {
                    id: "accept-edits".to_owned(),
                    label: "自动编辑文件".to_owned(),
                    native_label: "accept-edits".to_owned(),
                    description: Some("自动放行文件编辑，命令按需询问".to_owned()),
                    risk_tier: PermissionRiskTier::AutoEdit,
                    requires_confirm: false,
                    is_cli_default: true,
                },
                NativePermissionOption {
                    id: "auto".to_owned(),
                    label: "自动推进".to_owned(),
                    native_label: "auto".to_owned(),
                    description: Some("ACP 会话内自动执行常规工具操作".to_owned()),
                    risk_tier: PermissionRiskTier::AutoEdit,
                    requires_confirm: false,
                    is_cli_default: false,
                },
            ],
            false,
        ),
    };
    if !options.iter().any(|o| o.id == "bypass") {
        options.push(NativePermissionOption {
            id: "bypass".to_owned(),
            label: "跳过全部权限检查".to_owned(),
            native_label: "bypass".to_owned(),
            description: Some("启动参数附 --dangerously-skip-permissions，高危操作".to_owned()),
            risk_tier: PermissionRiskTier::FullAccess,
            requires_confirm: true,
            is_cli_default: false,
        });
    }
    let default_id = live_current_mode_id
        .filter(|id| options.iter().any(|o| o.id == *id))
        .map(str::to_owned)
        .or_else(|| {
            options
                .iter()
                .find(|o| o.risk_tier == PermissionRiskTier::Interactive)
                .or_else(|| options.iter().find(|o| o.id == "accept-edits"))
                .or_else(|| options.first())
                .map(|o| o.id.clone())
        })
        .unwrap_or_else(|| "accept-edits".to_owned());

    let worktree_id = options
        .iter()
        .find(|o| o.risk_tier == PermissionRiskTier::AutoEdit)
        .map(|o| o.id.clone())
        .unwrap_or_else(|| default_id.clone());

    HarnessPermissionSchema {
        kind: PermissionControlKind::SingleSelect,
        supports_follow_cli_default: true,
        cli_default_summary: "遵循 Antigravity ACP 默认会话模式".to_owned(),
        presets: Vec::new(),
        dimensions: vec![NativePermissionDimension {
            key: "mode".to_owned(),
            label: "Antigravity ACP 模式".to_owned(),
            options,
            default_option_id: default_id,
        }],
        available_tools: Vec::new(),
        discovered_live,
        recommended_workspace_default: NativePermissionSelection::FollowCliDefault,
        recommended_worktree_default: NativePermissionSelection::Mode {
            mode_id: worktree_id,
        },
    }
}

fn kimi_schema(
    live_acp_modes: Option<&[DiscoveredAcpMode]>,
    live_current_mode_id: Option<&str>,
) -> HarnessPermissionSchema {
    let (options, discovered_live) = match live_acp_modes {
        Some(modes) if !modes.is_empty() => (
            build_live_acp_options(modes, live_current_mode_id),
            true,
        ),
        _ => (
            vec![
                NativePermissionOption {
                    id: "default".to_owned(),
                    label: "标准交互".to_owned(),
                    native_label: "default".to_owned(),
                    description: Some("写入与执行命令前经 Legato 收件箱确认".to_owned()),
                    risk_tier: PermissionRiskTier::Interactive,
                    requires_confirm: false,
                    is_cli_default: true,
                },
                NativePermissionOption {
                    id: "plan".to_owned(),
                    label: "仅计划 / 只读".to_owned(),
                    native_label: "plan".to_owned(),
                    description: Some("只读分析与规划，不写入文件".to_owned()),
                    risk_tier: PermissionRiskTier::ReadOnly,
                    requires_confirm: false,
                    is_cli_default: false,
                },
                NativePermissionOption {
                    id: "auto".to_owned(),
                    label: "自动推进".to_owned(),
                    native_label: "auto".to_owned(),
                    description: Some("自动放行常规工具编辑操作".to_owned()),
                    risk_tier: PermissionRiskTier::AutoEdit,
                    requires_confirm: false,
                    is_cli_default: false,
                },
                NativePermissionOption {
                    id: "yolo".to_owned(),
                    label: "全自动放行".to_owned(),
                    native_label: "yolo".to_owned(),
                    description: Some("高危：跳过审批直接执行所有操作".to_owned()),
                    risk_tier: PermissionRiskTier::FullAccess,
                    requires_confirm: true,
                    is_cli_default: false,
                },
            ],
            false,
        ),
    };
    let default_id = live_current_mode_id
        .filter(|id| options.iter().any(|o| o.id == *id))
        .map(str::to_owned)
        .or_else(|| options.first().map(|o| o.id.clone()))
        .unwrap_or_else(|| "default".to_owned());
    let worktree_id = options
        .iter()
        .find(|o| o.risk_tier == PermissionRiskTier::AutoEdit)
        .map(|o| o.id.clone())
        .unwrap_or_else(|| default_id.clone());

    HarnessPermissionSchema {
        kind: PermissionControlKind::SingleSelect,
        supports_follow_cli_default: true,
        cli_default_summary: "遵循 Kimi CLI ACP 默认模式".to_owned(),
        presets: Vec::new(),
        dimensions: vec![NativePermissionDimension {
            key: "mode".to_owned(),
            label: "Kimi CLI ACP 模式".to_owned(),
            options,
            default_option_id: default_id.clone(),
        }],
        available_tools: Vec::new(),
        discovered_live,
        recommended_workspace_default: NativePermissionSelection::Mode {
            mode_id: default_id,
        },
        recommended_worktree_default: NativePermissionSelection::Mode {
            mode_id: worktree_id,
        },
    }
}

fn opencode_schema(
    live_acp_modes: Option<&[DiscoveredAcpMode]>,
    live_current_mode_id: Option<&str>,
) -> HarnessPermissionSchema {
    let (mut options, discovered_live) = match live_acp_modes {
        Some(modes) if !modes.is_empty() => (
            build_live_acp_options(modes, live_current_mode_id),
            true,
        ),
        _ => (
            vec![
                NativePermissionOption {
                    id: "default".to_owned(),
                    label: "标准交互".to_owned(),
                    native_label: "default".to_owned(),
                    description: Some("写入与命令按需经 Legato 收件箱确认".to_owned()),
                    risk_tier: PermissionRiskTier::Interactive,
                    requires_confirm: false,
                    is_cli_default: true,
                },
                NativePermissionOption {
                    id: "plan".to_owned(),
                    label: "仅计划 / 只读".to_owned(),
                    native_label: "plan".to_owned(),
                    description: Some("只读规划，禁止修改文件".to_owned()),
                    risk_tier: PermissionRiskTier::ReadOnly,
                    requires_confirm: false,
                    is_cli_default: false,
                },
            ],
            false,
        ),
    };
    if !options.iter().any(|o| o.id == "auto") {
        options.push(NativePermissionOption {
            id: "auto".to_owned(),
            label: "进程级全自动".to_owned(),
            native_label: "auto".to_owned(),
            description: Some("通过 OPENCODE_CONFIG_CONTENT 仅对本进程全自动放行".to_owned()),
            risk_tier: PermissionRiskTier::FullAccess,
            requires_confirm: true,
            is_cli_default: false,
        });
    }
    let default_id = live_current_mode_id
        .filter(|id| options.iter().any(|o| o.id == *id))
        .map(str::to_owned)
        .or_else(|| options.first().map(|o| o.id.clone()))
        .unwrap_or_else(|| "default".to_owned());
    let worktree_id = options
        .iter()
        .find(|o| o.risk_tier == PermissionRiskTier::AutoEdit)
        .map(|o| o.id.clone())
        .unwrap_or_else(|| default_id.clone());

    HarnessPermissionSchema {
        kind: PermissionControlKind::SingleSelect,
        supports_follow_cli_default: true,
        cli_default_summary: "遵循 OpenCode 本地配置与默认 ACP 模式".to_owned(),
        presets: Vec::new(),
        dimensions: vec![NativePermissionDimension {
            key: "mode".to_owned(),
            label: "OpenCode 模式".to_owned(),
            options,
            default_option_id: default_id,
        }],
        available_tools: Vec::new(),
        discovered_live,
        recommended_workspace_default: NativePermissionSelection::FollowCliDefault,
        recommended_worktree_default: NativePermissionSelection::Mode {
            mode_id: worktree_id,
        },
    }
}

fn dsh_schema(
    live_acp_modes: Option<&[DiscoveredAcpMode]>,
    live_current_mode_id: Option<&str>,
) -> HarnessPermissionSchema {
    let mut options = vec![
        NativePermissionOption {
            id: "read-only".to_owned(),
            label: "只读模式".to_owned(),
            native_label: "read-only".to_owned(),
            description: Some("DSH_PERMISSION_MODE=read-only，禁止修改文件".to_owned()),
            risk_tier: PermissionRiskTier::ReadOnly,
            requires_confirm: false,
            is_cli_default: false,
        },
        NativePermissionOption {
            id: "workspace-write".to_owned(),
            label: "工作区可写".to_owned(),
            native_label: "workspace-write".to_owned(),
            description: Some("DSH_PERMISSION_MODE=workspace-write，允许在工作区内读写".to_owned()),
            risk_tier: PermissionRiskTier::Interactive,
            requires_confirm: false,
            is_cli_default: true,
        },
        NativePermissionOption {
            id: "danger-full-access".to_owned(),
            label: "完全访问".to_owned(),
            native_label: "danger-full-access".to_owned(),
            description: Some("DSH_PERMISSION_MODE=danger-full-access，高危无限制执行".to_owned()),
            risk_tier: PermissionRiskTier::FullAccess,
            requires_confirm: true,
            is_cli_default: false,
        },
    ];
    let mut discovered_live = false;
    if let Some(modes) = live_acp_modes
        && !modes.is_empty()
    {
        discovered_live = true;
        for m in modes {
            if !options.iter().any(|o| o.id == m.id) {
                let tier = infer_acp_mode_risk_tier(&m.id);
                options.push(NativePermissionOption {
                    id: m.id.clone(),
                    label: localize_acp_mode_label(&m.id, &m.name),
                    native_label: m.id.clone(),
                    description: m.description.clone(),
                    risk_tier: tier,
                    requires_confirm: tier == PermissionRiskTier::FullAccess,
                    is_cli_default: live_current_mode_id == Some(m.id.as_str()),
                });
            }
        }
    }

    HarnessPermissionSchema {
        kind: PermissionControlKind::SingleSelect,
        supports_follow_cli_default: true,
        cli_default_summary: "遵循 DeepSeek CLI 默认（等价 workspace-write）".to_owned(),
        presets: Vec::new(),
        dimensions: vec![NativePermissionDimension {
            key: "mode".to_owned(),
            label: "DeepSeek CLI 权限模式".to_owned(),
            options,
            default_option_id: "workspace-write".to_owned(),
        }],
        available_tools: Vec::new(),
        discovered_live,
        recommended_workspace_default: NativePermissionSelection::Mode {
            mode_id: "workspace-write".to_owned(),
        },
        recommended_worktree_default: NativePermissionSelection::Mode {
            mode_id: "workspace-write".to_owned(),
        },
    }
}

fn pi_schema() -> HarnessPermissionSchema {
    let read_only_vec: Vec<String> = PI_READ_ONLY_TOOLS.iter().map(|s| (*s).to_owned()).collect();
    let all_vec: Vec<String> = PI_ALL_TOOLS.iter().map(|s| (*s).to_owned()).collect();
    HarnessPermissionSchema {
        kind: PermissionControlKind::ToolSet,
        supports_follow_cli_default: true,
        cli_default_summary: "遵循 Pi 默认工具集（不额外传 --tools / --no-tools）".to_owned(),
        presets: vec![
            NativePermissionPreset {
                id: "chat_only".to_owned(),
                label: "仅对话".to_owned(),
                description: "--no-tools · 禁用全部内置工具".to_owned(),
                selection: NativePermissionSelection::ToolSet {
                    allowed_tools: Vec::new(),
                    no_builtin_tools: true,
                },
                risk_tier: PermissionRiskTier::ReadOnly,
                requires_confirm: false,
            },
            NativePermissionPreset {
                id: "read_only_tools".to_owned(),
                label: "只读工具".to_owned(),
                description: "--tools read,grep,find,ls".to_owned(),
                selection: NativePermissionSelection::ToolSet {
                    allowed_tools: read_only_vec.clone(),
                    no_builtin_tools: false,
                },
                risk_tier: PermissionRiskTier::ReadOnly,
                requires_confirm: false,
            },
            NativePermissionPreset {
                id: "full_tools".to_owned(),
                label: "完整工具".to_owned(),
                description: "--tools read,grep,find,ls,edit,write,bash".to_owned(),
                selection: NativePermissionSelection::ToolSet {
                    allowed_tools: all_vec.clone(),
                    no_builtin_tools: false,
                },
                risk_tier: PermissionRiskTier::FullAccess,
                requires_confirm: true,
            },
        ],
        dimensions: Vec::new(),
        available_tools: all_vec.clone(),
        discovered_live: false,
        recommended_workspace_default: NativePermissionSelection::ToolSet {
            allowed_tools: read_only_vec,
            no_builtin_tools: false,
        },
        recommended_worktree_default: NativePermissionSelection::ToolSet {
            allowed_tools: all_vec,
            no_builtin_tools: false,
        },
    }
}

fn custom_acp_or_fallback_schema(
    live_acp_modes: Option<&[DiscoveredAcpMode]>,
    live_current_mode_id: Option<&str>,
) -> HarnessPermissionSchema {
    let (options, discovered_live) = match live_acp_modes {
        Some(modes) if !modes.is_empty() => (
            build_live_acp_options(modes, live_current_mode_id),
            true,
        ),
        _ => (
            vec![
                NativePermissionOption {
                    id: "plan".to_owned(),
                    label: "仅计划 / 只读".to_owned(),
                    native_label: "plan".to_owned(),
                    description: Some("只读规划与审查".to_owned()),
                    risk_tier: PermissionRiskTier::ReadOnly,
                    requires_confirm: false,
                    is_cli_default: false,
                },
                NativePermissionOption {
                    id: "default".to_owned(),
                    label: "标准交互".to_owned(),
                    native_label: "default".to_owned(),
                    description: Some("修改与命令经 Legato 收件箱确认".to_owned()),
                    risk_tier: PermissionRiskTier::Interactive,
                    requires_confirm: false,
                    is_cli_default: true,
                },
                NativePermissionOption {
                    id: "auto".to_owned(),
                    label: "自动推进".to_owned(),
                    native_label: "auto".to_owned(),
                    description: Some("ACP 会话内自动执行编辑操作".to_owned()),
                    risk_tier: PermissionRiskTier::AutoEdit,
                    requires_confirm: false,
                    is_cli_default: false,
                },
            ],
            false,
        ),
    };
    let default_id = live_current_mode_id
        .filter(|id| options.iter().any(|o| o.id == *id))
        .map(str::to_owned)
        .or_else(|| options.first().map(|o| o.id.clone()))
        .unwrap_or_else(|| "default".to_owned());

    HarnessPermissionSchema {
        kind: PermissionControlKind::SingleSelect,
        supports_follow_cli_default: true,
        cli_default_summary: "遵循 ACP 服务端默认会话模式".to_owned(),
        presets: Vec::new(),
        dimensions: vec![NativePermissionDimension {
            key: "mode".to_owned(),
            label: "ACP 会话模式".to_owned(),
            options,
            default_option_id: default_id,
        }],
        available_tools: Vec::new(),
        discovered_live,
        recommended_workspace_default: NativePermissionSelection::FollowCliDefault,
        recommended_worktree_default: NativePermissionSelection::FollowCliDefault,
    }
}

/// Infer internal read-only `PermissionRiskTier` for a dynamically discovered ACP `modeId`.
#[must_use]
pub fn infer_acp_mode_risk_tier(mode_id: &str) -> PermissionRiskTier {
    let lower = mode_id.trim().to_ascii_lowercase();
    if lower == "plan"
        || lower.starts_with("read")
        || lower == "dontask"
        || lower == "inspect"
        || lower == "review"
        || lower.starts_with("chat")
    {
        return PermissionRiskTier::ReadOnly;
    }
    if lower.contains("bypass")
        || lower == "yolo"
        || lower.contains("danger")
        || lower.contains("full")
        || lower.contains("unrestricted")
    {
        return PermissionRiskTier::FullAccess;
    }
    if lower.starts_with("accept")
        || lower.starts_with("auto")
        || lower == "build"
        || lower == "code"
        || lower == "edit"
    {
        return PermissionRiskTier::AutoEdit;
    }
    PermissionRiskTier::Interactive
}

fn localize_acp_mode_label(mode_id: &str, raw_name: &str) -> String {
    match mode_id.trim().to_ascii_lowercase().as_str() {
        "plan" => "仅计划 / 只读".to_owned(),
        "default" => "标准交互".to_owned(),
        "manual" | "ask" => "每次询问".to_owned(),
        "accept-edits" | "acceptedits" => "自动编辑文件".to_owned(),
        "auto" => "自动推进".to_owned(),
        "build" => "构建与编辑".to_owned(),
        "yolo" => "全自动放行".to_owned(),
        "bypass" | "bypasspermissions" => "跳过全部权限检查".to_owned(),
        _ => {
            if raw_name.trim().is_empty() {
                mode_id.to_owned()
            } else {
                raw_name.trim().to_owned()
            }
        }
    }
}

/// Compute the internal read-only `PermissionRiskTier` for a given Harness + `NativePermissionSelection`.
#[must_use]
pub fn risk_tier_of_selection(
    agent_id: &str,
    schema: &HarnessPermissionSchema,
    selection: &NativePermissionSelection,
) -> PermissionRiskTier {
    match selection {
        NativePermissionSelection::FollowCliDefault => {
            if agent_id == "pi" {
                // Pi CLI without `--tools` enables all built-in tools including `bash`.
                return PermissionRiskTier::FullAccess;
            }
            if let Some(dim) = schema.dimensions.first()
                && let Some(opt) = dim
                    .options
                    .iter()
                    .find(|o| o.is_cli_default || o.id == dim.default_option_id)
            {
                return opt.risk_tier;
            }
            PermissionRiskTier::Interactive
        }
        NativePermissionSelection::Mode { mode_id } => {
            if let Some(dim) = schema.dimensions.first()
                && let Some(opt) = dim.options.iter().find(|o| o.id == *mode_id)
            {
                return opt.risk_tier;
            }
            infer_acp_mode_risk_tier(mode_id)
        }
        NativePermissionSelection::Dimensions { values } => {
            let sandbox = values
                .get("sandbox")
                .map(String::as_str)
                .unwrap_or("workspace-write");
            let approval = values
                .get("approval_policy")
                .map(String::as_str)
                .unwrap_or("on-request");
            match sandbox {
                "read-only" => PermissionRiskTier::ReadOnly,
                "danger-full-access" => PermissionRiskTier::FullAccess,
                _ => match approval {
                    "never" => PermissionRiskTier::AutoEdit,
                    _ => PermissionRiskTier::Interactive,
                },
            }
        }
        NativePermissionSelection::ToolSet {
            allowed_tools,
            no_builtin_tools,
        } => {
            if *no_builtin_tools || allowed_tools.is_empty() {
                return PermissionRiskTier::ReadOnly;
            }
            let has_bash = allowed_tools
                .iter()
                .any(|t| t.eq_ignore_ascii_case("bash") || t.eq_ignore_ascii_case("shell"));
            if has_bash {
                return PermissionRiskTier::FullAccess;
            }
            let has_write = allowed_tools
                .iter()
                .any(|t| !PI_READ_ONLY_TOOLS.iter().any(|r| r.eq_ignore_ascii_case(t)));
            if has_write {
                PermissionRiskTier::AutoEdit
            } else {
                PermissionRiskTier::ReadOnly
            }
        }
    }
}

/// Convert legacy `PermissionMode` to a native selection for backwards compatibility with older RPCs.
#[must_use]
pub fn selection_from_legacy_permission(
    agent_id: &str,
    mode: PermissionMode,
) -> NativePermissionSelection {
    match agent_id {
        "claude" => match mode {
            PermissionMode::ReadOnly => NativePermissionSelection::Mode {
                mode_id: "plan".to_owned(),
            },
            PermissionMode::Ask | PermissionMode::Smart => NativePermissionSelection::Mode {
                mode_id: "manual".to_owned(),
            },
            PermissionMode::Auto => NativePermissionSelection::Mode {
                mode_id: "bypassPermissions".to_owned(),
            },
        },
        "codex" => match mode {
            PermissionMode::ReadOnly => codex_dims("read-only", "untrusted"),
            PermissionMode::Ask | PermissionMode::Smart => {
                codex_dims("workspace-write", "on-request")
            }
            PermissionMode::Auto => codex_dims("danger-full-access", "never"),
        },
        "dsh" => match mode {
            PermissionMode::ReadOnly => NativePermissionSelection::Mode {
                mode_id: "read-only".to_owned(),
            },
            PermissionMode::Ask | PermissionMode::Smart => NativePermissionSelection::Mode {
                mode_id: "workspace-write".to_owned(),
            },
            PermissionMode::Auto => NativePermissionSelection::Mode {
                mode_id: "danger-full-access".to_owned(),
            },
        },
        "pi" => match mode {
            PermissionMode::ReadOnly | PermissionMode::Ask | PermissionMode::Smart => {
                NativePermissionSelection::ToolSet {
                    allowed_tools: PI_READ_ONLY_TOOLS.iter().map(|s| (*s).to_owned()).collect(),
                    no_builtin_tools: false,
                }
            }
            PermissionMode::Auto => NativePermissionSelection::ToolSet {
                allowed_tools: PI_ALL_TOOLS.iter().map(|s| (*s).to_owned()).collect(),
                no_builtin_tools: false,
            },
        },
        "agy" => match mode {
            PermissionMode::ReadOnly => NativePermissionSelection::Mode {
                mode_id: "plan".to_owned(),
            },
            PermissionMode::Ask | PermissionMode::Smart => {
                NativePermissionSelection::FollowCliDefault
            }
            PermissionMode::Auto => NativePermissionSelection::Mode {
                mode_id: "bypass".to_owned(),
            },
        },
        "kimi" => match mode {
            PermissionMode::ReadOnly => NativePermissionSelection::Mode {
                mode_id: "plan".to_owned(),
            },
            PermissionMode::Ask | PermissionMode::Smart => NativePermissionSelection::Mode {
                mode_id: "default".to_owned(),
            },
            PermissionMode::Auto => NativePermissionSelection::Mode {
                mode_id: "yolo".to_owned(),
            },
        },
        _ => match mode {
            PermissionMode::ReadOnly => NativePermissionSelection::Mode {
                mode_id: "plan".to_owned(),
            },
            PermissionMode::Ask | PermissionMode::Smart => {
                NativePermissionSelection::FollowCliDefault
            }
            PermissionMode::Auto => NativePermissionSelection::Mode {
                mode_id: "auto".to_owned(),
            },
        },
    }
}

/// Failover / delegation non-escalation guard:
/// If `target_selection` already has `risk_tier <= max_tier`, returns it untouched (`was_downgraded = false`).
/// Otherwise searches `schema` for the highest-privilege native selection whose `risk_tier <= max_tier`
/// (`was_downgraded = true`). Returns `None` if no non-escalating native selection exists on the target.
#[must_use]
pub fn downgrade_selection_for_tier(
    agent_id: &str,
    schema: &HarnessPermissionSchema,
    target_selection: &NativePermissionSelection,
    max_tier: PermissionRiskTier,
) -> Option<(NativePermissionSelection, PermissionRiskTier, bool)> {
    let current_tier = risk_tier_of_selection(agent_id, schema, target_selection);
    if current_tier <= max_tier {
        return Some((target_selection.clone(), current_tier, false));
    }

    let mut candidates: Vec<(NativePermissionSelection, PermissionRiskTier)> = Vec::new();
    for preset in &schema.presets {
        let tier = risk_tier_of_selection(agent_id, schema, &preset.selection);
        if tier <= max_tier {
            candidates.push((preset.selection.clone(), tier));
        }
    }
    match schema.kind {
        PermissionControlKind::SingleSelect => {
            if let Some(dim) = schema.dimensions.first() {
                for opt in &dim.options {
                    if opt.risk_tier <= max_tier {
                        candidates.push((
                            NativePermissionSelection::Mode {
                                mode_id: opt.id.clone(),
                            },
                            opt.risk_tier,
                        ));
                    }
                }
            }
        }
        PermissionControlKind::MultiDimension => {
            if let (Some(sb_dim), Some(ap_dim)) = (
                schema.dimensions.iter().find(|d| d.key == "sandbox"),
                schema.dimensions.iter().find(|d| d.key == "approval_policy"),
            ) {
                for sb in &sb_dim.options {
                    for ap in &ap_dim.options {
                        let sel = codex_dims(&sb.id, &ap.id);
                        let tier = risk_tier_of_selection(agent_id, schema, &sel);
                        if tier <= max_tier {
                            candidates.push((sel, tier));
                        }
                    }
                }
            }
        }
        PermissionControlKind::ToolSet => {
            // Also include edit/write without bash (`AutoEdit`) if target permits `AutoEdit`.
            if max_tier >= PermissionRiskTier::AutoEdit {
                let edit_only: Vec<String> = schema
                    .available_tools
                    .iter()
                    .filter(|t| !t.eq_ignore_ascii_case("bash"))
                    .cloned()
                    .collect();
                let sel = NativePermissionSelection::ToolSet {
                    allowed_tools: edit_only,
                    no_builtin_tools: false,
                };
                let tier = risk_tier_of_selection(agent_id, schema, &sel);
                if tier <= max_tier {
                    candidates.push((sel, tier));
                }
            }
            let ro: Vec<String> = PI_READ_ONLY_TOOLS.iter().map(|s| (*s).to_owned()).collect();
            let ro_sel = NativePermissionSelection::ToolSet {
                allowed_tools: ro,
                no_builtin_tools: false,
            };
            candidates.push((ro_sel, PermissionRiskTier::ReadOnly));
        }
    }

    candidates
        .into_iter()
        .max_by_key(|(_, tier)| *tier)
        .map(|(sel, tier)| (sel, tier, true))
}

/// Compute a deterministic fingerprint of ONLY launch-level ACP flags/env so `AcpWarmPool`
/// reuses live ACP processes across `session/set_mode(modeId)` switches at 0ms latency!
#[must_use]
pub fn acp_launch_perm_fingerprint(
    agent_id: &str,
    selection: Option<&NativePermissionSelection>,
    perm_mode: PermissionMode,
) -> String {
    match agent_id {
        "agy" => {
            let bypass = match selection {
                Some(NativePermissionSelection::Mode { mode_id }) => {
                    mode_id.eq_ignore_ascii_case("bypass")
                }
                Some(NativePermissionSelection::FollowCliDefault) => false,
                None => perm_mode == PermissionMode::Auto,
                _ => false,
            };
            if bypass {
                "agy:bypass".to_owned()
            } else {
                "agy:standard".to_owned()
            }
        }
        "dsh" => {
            let env_val = resolve_dsh_permission_env(selection, perm_mode);
            format!("dsh:{env_val}")
        }
        "opencode" => {
            let force_auto = match selection {
                Some(NativePermissionSelection::Mode { mode_id }) => {
                    mode_id.eq_ignore_ascii_case("auto")
                }
                Some(NativePermissionSelection::FollowCliDefault) => false,
                None => perm_mode == PermissionMode::Auto,
                _ => false,
            };
            if force_auto {
                "opencode:auto_env".to_owned()
            } else {
                "opencode:standard".to_owned()
            }
        }
        _ => format!("{agent_id}:acp_dynamic"),
    }
}

/// Resolve exact `DSH_PERMISSION_MODE` env var value for `dsh`.
/// Fixes historical bug where `Ask | Smart` erroneously mapped to `"read-only"`.
#[must_use]
pub fn resolve_dsh_permission_env(
    selection: Option<&NativePermissionSelection>,
    perm_mode: PermissionMode,
) -> &'static str {
    if let Some(sel) = selection {
        match sel {
            NativePermissionSelection::Mode { mode_id } => match mode_id.as_str() {
                "read-only" | "plan" => return "read-only",
                "danger-full-access" | "bypass" | "yolo" => return "danger-full-access",
                _ => return "workspace-write",
            },
            NativePermissionSelection::FollowCliDefault => return "workspace-write",
            _ => {}
        }
    }
    match perm_mode {
        PermissionMode::ReadOnly => "read-only",
        PermissionMode::Ask | PermissionMode::Smart => "workspace-write",
        PermissionMode::Auto => "danger-full-access",
    }
}

/// Short human-readable summary of a `NativePermissionSelection` for failover receipts and logs.
#[must_use]
pub fn describe_selection_short(selection: &NativePermissionSelection) -> String {
    match selection {
        NativePermissionSelection::FollowCliDefault => "CLI 默认".to_owned(),
        NativePermissionSelection::Mode { mode_id } => mode_id.clone(),
        NativePermissionSelection::Dimensions { values } => values
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", "),
        NativePermissionSelection::ToolSet {
            allowed_tools,
            no_builtin_tools,
        } => {
            if *no_builtin_tools || allowed_tools.is_empty() {
                "no-tools".to_owned()
            } else {
                format!("tools={}", allowed_tools.join(","))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dsh_fixes_workspace_write_mapping() {
        assert_eq!(
            resolve_dsh_permission_env(None, PermissionMode::Ask),
            "workspace-write"
        );
        assert_eq!(
            resolve_dsh_permission_env(None, PermissionMode::Smart),
            "workspace-write"
        );
        assert_eq!(
            resolve_dsh_permission_env(None, PermissionMode::ReadOnly),
            "read-only"
        );
        assert_eq!(
            resolve_dsh_permission_env(None, PermissionMode::Auto),
            "danger-full-access"
        );
    }

    #[test]
    fn failover_downgrade_never_escalates_risk_tier() -> Result<(), String> {
        let claude_schema = permission_schema_for_harness("claude", None, None);
        let codex_schema = permission_schema_for_harness("codex", None, None);
        let pi_schema = permission_schema_for_harness("pi", None, None);

        // Claude `manual` (Interactive) -> Codex `danger-full-access × never` (FullAccess)
        let source_tier = risk_tier_of_selection(
            "claude",
            &claude_schema,
            &NativePermissionSelection::Mode {
                mode_id: "manual".to_owned(),
            },
        );
        assert_eq!(source_tier, PermissionRiskTier::Interactive);
        let codex_full = codex_dims("danger-full-access", "never");
        let (downgraded, eff_tier, was_downgraded) =
            downgrade_selection_for_tier("codex", &codex_schema, &codex_full, source_tier)
                .ok_or_else(|| "codex must have interactive native mode".to_owned())?;
        assert!(was_downgraded);
        assert!(eff_tier <= source_tier);
        assert_eq!(
            risk_tier_of_selection("codex", &codex_schema, &downgraded),
            eff_tier
        );

        // Claude `plan` (ReadOnly) -> Pi `full_tools` (FullAccess) -> downgraded to Pi read-only tools!
        let pi_full = NativePermissionSelection::ToolSet {
            allowed_tools: PI_ALL_TOOLS.iter().map(|s| (*s).to_owned()).collect(),
            no_builtin_tools: false,
        };
        let (pi_down, pi_tier, pi_changed) = downgrade_selection_for_tier(
            "pi",
            &pi_schema,
            &pi_full,
            PermissionRiskTier::ReadOnly,
        )
        .ok_or_else(|| "pi must have read-only toolset".to_owned())?;
        assert!(pi_changed);
        assert_eq!(pi_tier, PermissionRiskTier::ReadOnly);
        assert_eq!(
            risk_tier_of_selection("pi", &pi_schema, &pi_down),
            PermissionRiskTier::ReadOnly
        );
        Ok(())
    }

    #[test]
    fn warm_acp_fingerprint_reuses_process_across_mode_switches() {
        let kimi_plan = acp_launch_perm_fingerprint(
            "kimi",
            Some(&NativePermissionSelection::Mode {
                mode_id: "plan".to_owned(),
            }),
            PermissionMode::ReadOnly,
        );
        let kimi_auto = acp_launch_perm_fingerprint(
            "kimi",
            Some(&NativePermissionSelection::Mode {
                mode_id: "auto".to_owned(),
            }),
            PermissionMode::Ask,
        );
        assert_eq!(kimi_plan, kimi_auto);

        let agy_plan = acp_launch_perm_fingerprint(
            "agy",
            Some(&NativePermissionSelection::Mode {
                mode_id: "plan".to_owned(),
            }),
            PermissionMode::ReadOnly,
        );
        let agy_accept = acp_launch_perm_fingerprint(
            "agy",
            Some(&NativePermissionSelection::Mode {
                mode_id: "accept-edits".to_owned(),
            }),
            PermissionMode::Ask,
        );
        let agy_bypass = acp_launch_perm_fingerprint(
            "agy",
            Some(&NativePermissionSelection::Mode {
                mode_id: "bypass".to_owned(),
            }),
            PermissionMode::Auto,
        );
        assert_eq!(agy_plan, agy_accept);
        assert_ne!(agy_plan, agy_bypass);
    }
}
