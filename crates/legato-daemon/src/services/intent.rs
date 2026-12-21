//! M4 Natural-Language + Personal Orchestration Habit Intent Service (D1).
//!
//! Strictly lives in `L2 services/` — reads `orchestration_pref` personal memories and
//! workspace context to emit lightweight inline shape suggestions (`Discuss` / `Compare` / `Dag`)
//! with zero modal popups and zero silent 3x token burn.

use std::sync::Arc;

use legato_db::Store;
use legato_protocol::{
    AgentSelection, IntentAnalyzeParams, IntentAnalyzeResult, IntentSuggestion, RpcError, RunShape,
    WorkflowPlanParams,
};

use crate::execution::AgentRegistry;
use crate::execution::engine::planner::generate_living_plan_draft;
use crate::infra::SmallModel;

#[derive(Debug, Clone)]
pub struct IntentService {
    store: Store,
    agents: Arc<AgentRegistry>,
    small_model: Arc<SmallModel>,
}

impl IntentService {
    #[must_use]
    pub fn new(store: Store, agents: Arc<AgentRegistry>, small_model: Arc<SmallModel>) -> Self {
        Self {
            store,
            agents,
            small_model,
        }
    }

    pub async fn analyze(
        &self,
        params: IntentAnalyzeParams,
    ) -> Result<IntentAnalyzeResult, RpcError> {
        let prompt = params.prompt.trim();
        if prompt.chars().count() < 4 {
            return Ok(IntentAnalyzeResult { suggestion: None });
        }

        let tid = params.thread_id.clone();
        let (ws_root, habits) = self
            .store
            .run_read(move |s| {
                let ws_root = s
                    .get_thread(&tid)
                    .ok()
                    .and_then(|t| s.get_workspace(&t.workspace_id).ok())
                    .map(|w| std::path::PathBuf::from(w.root_path));
                let habits = s.list_orchestration_preferences().unwrap_or_default();
                Ok((ws_root, habits))
            })
            .await
            .map_err(RpcError::from)?;

        let available: Vec<String> = self.agents.list().into_iter().map(|a| a.id).collect();
        let primary = params
            .current_agent_id
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| available.first().cloned())
            .unwrap_or_else(|| "claude".to_owned());
        let secondary = available
            .iter()
            .find(|a| *a != &primary)
            .cloned()
            .unwrap_or_else(|| if primary == "claude" { "codex".to_owned() } else { "claude".to_owned() });

        let lower = prompt.to_ascii_lowercase();

        // 1. Check explicit multi-shape cues in natural language.
        let explicit_discuss = prompt.contains("讨论")
            || prompt.contains("挑刺")
            || prompt.contains("辩论")
            || prompt.contains("商量")
            || lower.contains("discuss")
            || lower.contains("critique")
            || lower.contains("debate");

        let explicit_compare = prompt.contains("对比")
            || prompt.contains("两版")
            || prompt.contains("两套方案")
            || prompt.contains("各自实现")
            || prompt.contains("并行写")
            || lower.contains("compare")
            || lower.contains("two versions");

        let explicit_dag = (prompt.contains("先") && prompt.contains("再"))
            || prompt.contains("拆步")
            || prompt.contains("工作流")
            || prompt.contains("加测试并审查")
            || lower.contains("step by step")
            || lower.contains("workflow");

        // 2. Check personal `orchestration_pref` habits (triggers automatically even without explicit keywords!).
        let mut matched_habit: Option<(String, RunShape, String)> = None;
        for h in &habits {
            let hl = h.content_md.to_lowercase();
            let topic_matches = (hl.contains("重构") && (prompt.contains("重构") || lower.contains("refactor")))
                || (hl.contains("架构") && (prompt.contains("架构") || prompt.contains("设计") || prompt.contains("方案") || lower.contains("architect") || lower.contains("design")))
                || (hl.contains("核心") && (prompt.contains("核心") || prompt.contains("重构") || prompt.contains("架构")))
                || (hl.contains("安全") && (prompt.contains("鉴权") || prompt.contains("安全") || lower.contains("auth")))
                || (hl.contains("重要实现") && (prompt.contains("实现") || prompt.contains("改造") || lower.contains("implement")))
                || (hl.contains("默认") && (prompt.contains("实现") || prompt.contains("重构") || prompt.contains("改")))
                || (hl.contains("always") && (lower.contains("refactor") || lower.contains("implement") || lower.contains("design")));

            if topic_matches {
                let shape = if hl.contains("讨论") || hl.contains("discuss") {
                    RunShape::Discuss
                } else if hl.contains("对比") || hl.contains("compare") {
                    RunShape::Compare
                } else {
                    RunShape::Dag
                };
                matched_habit = Some((h.id.clone(), shape, h.content_md.clone()));
                break;
            }
        }

        let (suggested_shape, reason, habit_id, confidence) = if explicit_compare {
            (
                RunShape::Compare,
                "检测到并行对比意图：可在隔离 Worktree 中各自实现并自动验货".to_owned(),
                None,
                0.9,
            )
        } else if explicit_discuss {
            (
                RunShape::Discuss,
                "检测到多视角评审意图：可开启只读共享讨论室快速对齐".to_owned(),
                None,
                0.9,
            )
        } else if explicit_dag {
            (
                RunShape::Dag,
                "检测到多阶段任务：可先生成 3–5 步活计划草案供确认".to_owned(),
                None,
                0.88,
            )
        } else if let Some((hid, hshape, htext)) = matched_habit {
            (
                hshape,
                format!("依据你的习惯「{}」推荐此形态", htext.chars().take(48).collect::<String>()),
                Some(hid),
                0.86,
            )
        } else {
            return Ok(IntentAnalyzeResult { suggestion: None });
        };

        let agents = match suggested_shape {
            RunShape::Discuss | RunShape::Compare => vec![
                AgentSelection {
                    agent_id: primary.clone(),
                    model: None,
                    reasoning_effort: None,
                    role_tag: Some("Lead".to_owned()),
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                },
                AgentSelection {
                    agent_id: secondary.clone(),
                    model: None,
                    reasoning_effort: None,
                    role_tag: Some("Peer".to_owned()),
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                },
            ],
            _ => vec![AgentSelection {
                agent_id: primary.clone(),
                model: None,
                reasoning_effort: None,
                role_tag: None,
                binding_override: None,
                native_permission: None,
                smart_risk_assist: None,
            }],
        };

        let plan_draft = if suggested_shape == RunShape::Dag {
            let habit_texts: Vec<String> = habits.iter().map(|h| h.content_md.clone()).collect();
            generate_living_plan_draft(
                &self.small_model,
                &WorkflowPlanParams {
                    thread_id: params.thread_id,
                    prompt: prompt.to_owned(),
                    existing_yaml: None,
                    existing_plan_id: None,
                },
                ws_root.as_deref(),
                &available,
                &habit_texts,
            )
            .await
            .ok()
        } else {
            None
        };

        Ok(IntentAnalyzeResult {
            suggestion: Some(IntentSuggestion {
                suggested_shape,
                confidence,
                reason,
                agents,
                habit_memory_id: habit_id,
                plan_draft,
            }),
        })
    }
}
