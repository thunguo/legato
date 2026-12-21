//! M2.4 Natural-Language Living Plan generator & incremental reviser (D10).
//!
//! Strictly lives in `L1 execution/` — receives workspace root, `SmallModel`, and any
//! `orchestration_pref` habit strings from `L2` without reverse imports.

use std::path::Path;

use legato_protocol::{
    ErrorCode, IsolationMode, LivingPlanDraft, LivingPlanStep, NodeKind, RpcError, WorkflowDef,
    WorkflowNode, WorkflowPlanParams, WorkflowRetryPolicy,
};
use serde::Deserialize;

use super::fusion::detect_fastest_verify_command;
use crate::infra::SmallModel;

#[derive(Debug, Deserialize)]
struct PlannedStepJson {
    id: String,
    label: String,
    #[serde(default = "default_kind_str")]
    kind: String,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    deps: Vec<String>,
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    gate_prompt: Option<String>,
    #[serde(default)]
    read_only: bool,
    #[serde(default)]
    on_fail_target: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PlannedWorkflowJson {
    #[serde(default)]
    title: String,
    #[serde(default)]
    steps: Vec<PlannedStepJson>,
}

fn default_kind_str() -> String {
    "agent".to_owned()
}

fn parse_node_kind(raw: &str) -> NodeKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "command" => NodeKind::Command,
        "gate" => NodeKind::Gate,
        "discuss" => NodeKind::Discuss,
        "compare" => NodeKind::Compare,
        _ => NodeKind::Agent,
    }
}

/// Generate or incrementally revise a crisp 3–5 step Living Plan draft (D10)
/// adapted to the workspace's detected verification command and user's personal
/// orchestration habits (`orchestration_pref`).
pub async fn generate_living_plan_draft(
    small_model: &SmallModel,
    params: &WorkflowPlanParams,
    workspace_root: Option<&Path>,
    available_agents: &[String],
    orchestration_habits: &[String],
) -> Result<LivingPlanDraft, RpcError> {
    let prompt = params.prompt.trim().to_owned();
    if prompt.is_empty() {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "workflow planning prompt cannot be empty",
        ));
    }

    let detected_verify = workspace_root
        .and_then(|root| detect_fastest_verify_command(root, None))
        .unwrap_or_else(|| "git status --short".to_owned());

    let (primary_agent, reviewer_agent, based_on_habit) =
        resolve_preferred_agents(available_agents, orchestration_habits);

    // 1. Try SmallModel structured JSON generation/revision first when configured.
    let existing_section = params
        .existing_yaml
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|y| format!("Existing plan YAML to revise:\n```yaml\n{y}\n```\n\n"))
        .unwrap_or_default();
    let habits_section = if orchestration_habits.is_empty() {
        String::new()
    } else {
        format!(
            "User orchestration habits:\n{}\n\n",
            orchestration_habits
                .iter()
                .map(|h| format!("- {h}"))
                .collect::<Vec<_>>()
                .join("\n")
        )
    };
    let llm_input = format!(
        "{existing_section}{habits_section}Detected project verify command: `{detected_verify}`\n\
         Available agents: {}\n\
         Primary implementer: `{primary_agent}`, Reviewer: `{reviewer_agent}`\n\
         User request: {prompt}\n\n\
         Return compact JSON: {{\"title\":\"...\",\"steps\":[{{\"id\":\"...\",\"label\":\"...\",\"kind\":\"agent|command|gate|discuss|compare\",\"agent_id\":null|\"...\",\"deps\":[],\"prompt\":null|\"...\",\"command\":null|\"...\",\"gate_prompt\":null|\"...\",\"read_only\":false,\"on_fail_target\":null|\"...\"}}]}}.\n\
         Keep 3 to 5 crisp steps. Include `on_fail_target` on verification command steps pointing back to the implementation step.",
        available_agents.join(", ")
    );

    let (title, steps) = if let Ok(plan_json) = small_model
        .generate_json::<PlannedWorkflowJson>(
            "Design or revise a minimal 3-5 step Legato DAG workflow plan in valid JSON.",
            &llm_input,
        )
        .await
        && (2..=7).contains(&plan_json.steps.len())
    {
        let mapped: Vec<LivingPlanStep> = plan_json
            .steps
            .into_iter()
            .map(|s| {
                let kind = parse_node_kind(&s.kind);
                LivingPlanStep {
                    id: sanitize_step_id(&s.id),
                    label: s.label,
                    kind,
                    agent_id: s.agent_id,
                    deps: s.deps.into_iter().map(|d| sanitize_step_id(&d)).collect(),
                    prompt: s.prompt,
                    command: s.command,
                    gate_prompt: s.gate_prompt,
                    read_only: s.read_only,
                    on_fail_target: s.on_fail_target.map(|t| sanitize_step_id(&t)),
                }
            })
            .collect();
        let t = if plan_json.title.trim().is_empty() {
            prompt.chars().take(48).collect()
        } else {
            plan_json.title
        };
        (t, mapped)
    } else if let Some(existing_yaml) = params
        .existing_yaml
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Ok(existing_def) = WorkflowDef::from_yaml(existing_yaml)
    {
        // Deterministic incremental revision of an existing Living Plan when SmallModel isn't configured.
        revise_plan_deterministically(&existing_def, &prompt, &primary_agent, &reviewer_agent)
    } else {
        // Deterministic crisp 4-step plan adapted to project verification & user habits.
        build_default_plan(
            &prompt,
            &detected_verify,
            &primary_agent,
            &reviewer_agent,
            orchestration_habits,
        )
    };

    let mut def = WorkflowDef {
        name: title.clone(),
        description: prompt.clone(),
        isolation: IsolationMode::WorktreeCow,
        clean_session_per_step: false,
        defer_worktree_until_write: steps.iter().any(|s| s.read_only),
        frozen_fingerprint: None,
        nodes: steps
            .iter()
            .map(|s| WorkflowNode {
                id: s.id.clone(),
                kind: s.kind,
                label: Some(s.label.clone()),
                deps: s.deps.clone(),
                agent: s.agent_id.clone(),
                model: None,
                prompt: s.prompt.clone(),
                command: s.command.clone(),
                gate_prompt: s.gate_prompt.clone(),
                participants: if matches!(s.kind, NodeKind::Discuss | NodeKind::Compare) {
                    vec![primary_agent.clone(), reviewer_agent.clone()]
                } else {
                    Vec::new()
                },
                on_fail: s.on_fail_target.as_ref().map(|target| WorkflowRetryPolicy {
                    target_node_key: target.clone(),
                    max_retries: 2,
                    inject: vec!["stderr".to_owned(), "failing_tests".to_owned()],
                }),
                join_policy: legato_protocol::WorkflowJoinPolicy::AllSuccess,
                routes: Vec::new(),
                max_reworks: Some(2),
                read_only: s.read_only,
            })
            .collect(),
    };
    def.frozen_fingerprint = Some(def.compute_fingerprint());
    let yaml_source = def.to_yaml()?;

    Ok(LivingPlanDraft {
        id: params
            .existing_plan_id
            .clone()
            .unwrap_or_else(|| format!("plan_{}", chrono::Utc::now().timestamp_millis())),
        thread_id: params.thread_id.clone(),
        title,
        description: def.description,
        steps,
        yaml_source,
        based_on_habit,
        created_at: chrono::Utc::now().timestamp_millis(),
    })
}

fn resolve_preferred_agents(
    available: &[String],
    habits: &[String],
) -> (String, String, Option<String>) {
    let pick = |wanted: &str, fallback: &str| -> String {
        if available.iter().any(|a| a == wanted) {
            wanted.to_owned()
        } else if available.iter().any(|a| a == fallback) {
            fallback.to_owned()
        } else {
            available
                .first()
                .cloned()
                .unwrap_or_else(|| wanted.to_owned())
        }
    };

    let mut primary = pick("claude", "legato-demo");
    let mut reviewer = pick("codex", &primary);
    let mut matched_habit: Option<String> = None;

    for h in habits {
        let lower = h.to_ascii_lowercase();
        if lower.contains("codex") && (lower.contains("审") || lower.contains("review")) {
            reviewer = pick("codex", &reviewer);
            matched_habit = Some(h.clone());
        } else if lower.contains("claude") && (lower.contains("实现") || lower.contains("写")) {
            primary = pick("claude", &primary);
            matched_habit = Some(h.clone());
        } else if lower.contains("codex") && (lower.contains("实现") || lower.contains("写")) {
            primary = pick("codex", &primary);
            matched_habit = Some(h.clone());
        } else if matched_habit.is_none() && !h.trim().is_empty() {
            matched_habit = Some(h.clone());
        }
    }
    (primary, reviewer, matched_habit)
}

fn build_default_plan(
    prompt: &str,
    verify_cmd: &str,
    primary_agent: &str,
    reviewer_agent: &str,
    habits: &[String],
) -> (String, Vec<LivingPlanStep>) {
    let lower = prompt.to_ascii_lowercase();
    let wants_discuss = prompt.contains("讨论")
        || prompt.contains("评审方案")
        || lower.contains("discuss")
        || lower.contains("debate");
    let wants_compare = prompt.contains("对比")
        || prompt.contains("两套")
        || lower.contains("compare");
    let skip_gate = prompt.contains("跳过审批")
        || prompt.contains("直接合入")
        || habits
            .iter()
            .any(|h| h.contains("无需审批") || h.to_ascii_lowercase().contains("no gate"));

    let mut steps = Vec::new();
    let mut prev_dep: Vec<String> = Vec::new();

    if wants_discuss {
        steps.push(LivingPlanStep {
            id: "align".to_owned(),
            label: "多模型方案对齐".to_owned(),
            kind: NodeKind::Discuss,
            agent_id: Some(primary_agent.to_owned()),
            deps: Vec::new(),
            prompt: Some(format!("对齐核心架构与边界风险：{prompt}")),
            command: None,
            gate_prompt: None,
            read_only: true,
            on_fail_target: None,
        });
        prev_dep = vec!["align".to_owned()];
    }

    steps.push(LivingPlanStep {
        id: "implement".to_owned(),
        label: if wants_compare {
            "并行实现候选方案".to_owned()
        } else {
            "实现改动".to_owned()
        },
        kind: if wants_compare {
            NodeKind::Compare
        } else {
            NodeKind::Agent
        },
        agent_id: Some(primary_agent.to_owned()),
        deps: prev_dep,
        prompt: Some(prompt.to_owned()),
        command: None,
        gate_prompt: None,
        read_only: false,
        on_fail_target: None,
    });

    steps.push(LivingPlanStep {
        id: "verify".to_owned(),
        label: "自动验证与测试".to_owned(),
        kind: NodeKind::Command,
        agent_id: None,
        deps: vec!["implement".to_owned()],
        prompt: None,
        command: Some(verify_cmd.to_owned()),
        gate_prompt: None,
        read_only: false,
        on_fail_target: Some("implement".to_owned()),
    });

    steps.push(LivingPlanStep {
        id: "review".to_owned(),
        label: "交叉代码审查".to_owned(),
        kind: NodeKind::Agent,
        agent_id: Some(reviewer_agent.to_owned()),
        deps: vec!["verify".to_owned()],
        prompt: Some(
            "Review the upstream implementation diff and verification output for correctness, security, and edge cases."
                .to_owned(),
        ),
        command: None,
        gate_prompt: None,
        read_only: true,
        on_fail_target: None,
    });

    if !skip_gate {
        steps.push(LivingPlanStep {
            id: "gate".to_owned(),
            label: "人工确认合入".to_owned(),
            kind: NodeKind::Gate,
            agent_id: None,
            deps: vec!["review".to_owned()],
            prompt: None,
            command: None,
            gate_prompt: Some("确认合入本次工作流产物到主工作区".to_owned()),
            read_only: true,
            on_fail_target: None,
        });
    }

    let title: String = prompt.chars().take(48).collect();
    (title, steps)
}

fn revise_plan_deterministically(
    existing: &WorkflowDef,
    instruction: &str,
    primary_agent: &str,
    reviewer_agent: &str,
) -> (String, Vec<LivingPlanStep>) {
    let lower = instruction.to_ascii_lowercase();
    let mut steps: Vec<LivingPlanStep> = existing
        .nodes
        .iter()
        .map(|n| LivingPlanStep {
            id: n.id.clone(),
            label: n.label.clone().unwrap_or_else(|| n.id.clone()),
            kind: n.kind,
            agent_id: n.agent.clone(),
            deps: n.deps.clone(),
            prompt: n.prompt.clone(),
            command: n.command.clone(),
            gate_prompt: n.gate_prompt.clone(),
            read_only: matches!(n.kind, NodeKind::Gate | NodeKind::Discuss),
            on_fail_target: n.on_fail.as_ref().map(|r| r.target_node_key.clone()),
        })
        .collect();

    if instruction.contains("去掉审批")
        || instruction.contains("删掉审批")
        || lower.contains("remove gate")
    {
        steps.retain(|s| s.kind != NodeKind::Gate);
    }
    if instruction.contains("换成 codex") || lower.contains("use codex") {
        if let Some(rev) = steps.iter_mut().find(|s| s.id == "review") {
            rev.agent_id = Some("codex".to_owned());
        } else if let Some(first) = steps.first_mut() {
            first.agent_id = Some("codex".to_owned());
        }
    }
    if (instruction.contains("加一步安全") || lower.contains("security"))
        && !steps.iter().any(|s| s.id == "security_audit")
    {
        let last_non_gate = steps
            .iter()
            .rfind(|s| s.kind != NodeKind::Gate)
            .map(|s| s.id.clone());
        let insert_idx = steps
            .iter()
            .position(|s| s.kind == NodeKind::Gate)
            .unwrap_or(steps.len());
        let dep_list: Vec<String> = last_non_gate.into_iter().collect();
        steps.insert(
            insert_idx,
            LivingPlanStep {
                id: "security_audit".to_owned(),
                label: "安全审计".to_owned(),
                kind: NodeKind::Agent,
                agent_id: Some(reviewer_agent.to_owned()),
                deps: dep_list,
                prompt: Some(format!(
                    "Perform a focused security & regression audit based on upstream changes: {instruction}"
                )),
                command: None,
                gate_prompt: None,
                read_only: true,
                on_fail_target: None,
            },
        );
        if let Some(gate) = steps.iter_mut().find(|s| s.kind == NodeKind::Gate) {
            gate.deps = vec!["security_audit".to_owned()];
        }
    } else if instruction.contains("讨论") && !steps.iter().any(|s| s.kind == NodeKind::Discuss) {
        steps.insert(
            0,
            LivingPlanStep {
                id: "align".to_owned(),
                label: "前置讨论对齐".to_owned(),
                kind: NodeKind::Discuss,
                agent_id: Some(primary_agent.to_owned()),
                deps: Vec::new(),
                prompt: Some(instruction.to_owned()),
                command: None,
                gate_prompt: None,
                read_only: true,
                on_fail_target: None,
            },
        );
        if let Some(second) = steps.get_mut(1)
            && second.deps.is_empty()
        {
            second.deps.push("align".to_owned());
        }
    }

    (existing.name.clone(), steps)
}

fn sanitize_step_id(raw: &str) -> String {
    let clean: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        "step".to_owned()
    } else {
        clean
    }
}
