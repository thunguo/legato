use std::path::{Path, PathBuf};

use legato_protocol::{
    AttentionDecision, AttentionDecisionAction, NoteDeliveryMode, PolicyEffect, RpcError,
};
use serde_json::Value;

use super::BridgeAttentionContext;
use crate::infra::{PolicyEvalContext, PolicyEvaluator};

/// Harness defaults are applied only after checking the mandatory rules.
pub(super) struct Defaults<'a> {
    pub root: &'a Path,
    pub auto_allow: bool,
    pub read_only: bool,
}

pub(super) struct Request {
    root: PathBuf,
    cwd: PathBuf,
    command: Option<String>,
    paths: Vec<String>,
    auto_allow: bool,
    read_only: bool,
}

pub(super) fn command_text(value: &Value) -> Option<String> {
    let text = match value {
        Value::String(s) => s.trim().to_owned(),
        Value::Array(args) => args
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()?
            .join(" "),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

impl Request {
    pub(super) fn new(
        ctx: &BridgeAttentionContext,
        evidence: &str,
        defaults: Option<Defaults<'_>>,
    ) -> Result<Self, RpcError> {
        let root = match &defaults {
            Some(d) => d.root.to_owned(),
            None => PathBuf::from(
                ctx.attention
                    .store()
                    .get_workspace(&ctx.workspace_id)
                    .map_err(RpcError::from)?
                    .root_path,
            ),
        };
        let data: Value = serde_json::from_str(evidence).unwrap_or(Value::Null);
        let inputs = [
            &data,
            &data["input"],
            &data["tool_input"],
            &data["toolCall"]["rawInput"],
            &data["toolCall"],
            &data["request"],
            &data["params"],
        ];
        let command = inputs
            .iter()
            .find_map(|input| command_text(&input["command"]));
        let cwd = inputs
            .iter()
            .find_map(|input| input["cwd"].as_str())
            .map_or_else(|| root.clone(), |cwd| root.join(cwd));
        let cwd = cwd.canonicalize().unwrap_or(cwd);
        let canonical_root = root.canonicalize().unwrap_or_else(|_| root.clone());
        let mut paths = Vec::new();
        let mut add_path = |raw: &str| {
            if raw.is_empty() {
                return;
            }
            let absolute = cwd.join(raw);
            let path = absolute.as_path();
            let rel = path
                .strip_prefix(&root)
                .ok()
                .or_else(|| path.strip_prefix(&canonical_root).ok())
                .unwrap_or(path);
            paths.push(
                rel.components()
                    .collect::<PathBuf>()
                    .to_string_lossy()
                    .into_owned(),
            );
        };
        for input in inputs {
            for field in ["file_path", "path", "notebook_path", "grantRoot"] {
                if let Some(path) = input[field].as_str() {
                    add_path(path);
                }
            }
            for field in ["fileChanges", "changes"] {
                if let Some(changes) = input[field].as_object() {
                    for (path, change) in changes {
                        add_path(path);
                        if let Some(dest) = change
                            .get("move_path")
                            .or_else(|| change.get("movePath"))
                            .and_then(Value::as_str)
                        {
                            add_path(dest);
                        }
                    }
                }
            }
            if let Some(locations) = input["locations"].as_array() {
                for path in locations.iter().filter_map(|loc| loc["path"].as_str()) {
                    add_path(path);
                }
            }
        }
        Ok(Self {
            root,
            cwd,
            command,
            paths,
            auto_allow: defaults.as_ref().is_some_and(|d| d.auto_allow),
            read_only: defaults.is_some_and(|d| d.read_only),
        })
    }

    pub(super) fn can_grant_similar(&self) -> bool {
        self.paths.is_empty()
            && self
                .command
                .as_deref()
                .and_then(crate::infra::policy::session_command_verb)
                .is_some()
    }

    /// Expose the same command and working directory to the Inbox sibling matcher.
    pub(super) fn normalize_evidence(&self, ctx: &BridgeAttentionContext, evidence: &mut String) {
        let Ok(Value::Object(mut data)) = serde_json::from_str(evidence) else {
            return;
        };
        if !self.paths.is_empty() {
            data.insert("has_patch_paths".into(), Value::Bool(true));
        }
        if let Some(command) = &self.command {
            data.insert("command".into(), Value::String(command.clone()));
            data.insert(
                "cwd".into(),
                Value::String(self.cwd.to_string_lossy().into_owned()),
            );
            data.insert("harness".into(), Value::String(ctx.agent_id.clone()));
        }
        *evidence = Value::Object(data).to_string();
    }

    fn evaluate(
        &self,
        ctx: &BridgeAttentionContext,
        command: Option<&str>,
    ) -> Option<legato_protocol::PolicyDecision> {
        let evaluator = PolicyEvaluator::new(ctx.attention.store().clone());
        let scope = PolicyEvalContext {
            workspace_id: Some(&ctx.workspace_id),
            workspace_root: Some(&self.root),
            thread_id: Some(&ctx.thread_id),
            run_id: Some(&ctx.run_id),
            ..Default::default()
        };
        let command = command.map(|cmd| {
            evaluator.evaluate_command_for_harness(cmd, Some(&self.cwd), &scope, &ctx.agent_id)
        });
        let paths =
            (!self.paths.is_empty()).then(|| evaluator.evaluate_patch_paths(&self.paths, &scope));
        // A grant for one target cannot authorize a request containing another
        // target that would normally require an Inbox decision.
        let mixed = command.is_some() && paths.is_some();
        command
            .into_iter()
            .chain(paths)
            .filter(|d| {
                (d.origin.is_some() || d.effect == PolicyEffect::Deny)
                    && !(mixed && d.effect == PolicyEffect::Allow)
            })
            .max_by_key(|d| d.effect)
    }

    pub(super) fn immediate_decision(
        &self,
        ctx: &BridgeAttentionContext,
    ) -> Option<AttentionDecision> {
        let policy = self.evaluate(ctx, self.command.as_deref());
        let effect = policy.as_ref().map(|d| d.effect);
        let action = match effect {
            Some(PolicyEffect::Deny) => AttentionDecisionAction::Deny,
            _ if self.read_only && (!self.auto_allow || effect == Some(PolicyEffect::Ask)) => {
                AttentionDecisionAction::Deny
            }
            Some(PolicyEffect::Allow) => AttentionDecisionAction::Allow,
            None if self.auto_allow => AttentionDecisionAction::Allow,
            _ => return None,
        };
        Some(AttentionDecision {
            action,
            selected_option_ids: Vec::new(),
            answer_text: None,
            note: policy
                .filter(|d| d.effect == PolicyEffect::Deny)
                .map(|d| d.reason),
            note_delivery: NoteDeliveryMode::None,
            chosen_node_id: None,
            client_request_id: None,
            command_override: None,
            exit_plan_action: None,
        })
    }

    /// Re-read policy after the inbox wait, including edits to the proposed command.
    pub(super) fn authorize(
        &self,
        ctx: &BridgeAttentionContext,
        decision: &mut AttentionDecision,
    ) -> Result<(), RpcError> {
        if !matches!(
            decision.action,
            AttentionDecisionAction::Allow | AttentionDecisionAction::AllowSimilar
        ) {
            return Ok(());
        }
        let edited = decision
            .command_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        for command in [self.command.as_deref(), edited.as_deref()] {
            if let Some(result) = self.evaluate(ctx, command)
                && result.effect == PolicyEffect::Deny
            {
                decision.action = AttentionDecisionAction::Deny;
                decision.command_override = None;
                decision.note = Some(result.reason);
                return Ok(());
            }
        }
        if decision.action == AttentionDecisionAction::AllowSimilar {
            if let Some(command) = self.command.as_deref()
                && edited.is_none()
                && self.can_grant_similar()
            {
                PolicyEvaluator::new(ctx.attention.store().clone())
                    .register_session_command_allow_similar(
                        &ctx.thread_id,
                        &ctx.agent_id,
                        command,
                        Some(&self.cwd.to_string_lossy()),
                    )
                    .map_err(RpcError::from)?;
            }
            // The harness gets only a one-shot approval. Every subsequent call must reach
            // the evaluator again so revocation and newly configured denials take effect.
            decision.action = AttentionDecisionAction::Allow;
            decision.selected_option_ids.clear();
        }
        Ok(())
    }
}
