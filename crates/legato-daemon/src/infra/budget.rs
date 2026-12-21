use std::sync::Arc;

use legato_db::{NewAttentionItem, Store};
use legato_protocol::{
    AttentionKind, AttentionOption, AttentionSummaryState, BillingKind, BudgetIncident,
    BudgetOverrideParams, BudgetOverrideResult, BudgetPolicy, BudgetScope, BudgetSeverity,
    BudgetSummary, BudgetUpsertParams, ErrorCode, PushEvent, RpcError,
};
use serde_json::json;

use crate::infra::attention_bus::AttentionBus;
use crate::infra::event_bus::EventPublisher;

/// L0 two-tier budget guard:
/// - `SubscriptionIncluded` (official OAuth logins): tracks token telemetry only, NEVER hard-stops.
/// - `MeteredApi` (API key / gateway billing): soft-warns at 80% and hard-stops at 100%, pushing
///   an actionable Inbox approval card so the user can raise the cap & resume in 1 click.
#[derive(Debug, Clone)]
pub struct BudgetGuard {
    db: Store,
    events: EventPublisher,
    attention: Arc<AttentionBus>,
}

impl BudgetGuard {
    #[must_use]
    pub fn new(db: Store, events: EventPublisher, attention: Arc<AttentionBus>) -> Self {
        Self {
            db,
            events,
            attention,
        }
    }

    /// Evaluate active metered budget policies before launching a run or gateway turn.
    ///
    /// Returns `Ok(None)` when within budget or on `BillingKind::SubscriptionIncluded`,
    /// `Ok(Some(incident))` on soft warning (run continues), or `Err(RpcError)` on 100% hard stop.
    pub async fn check_before_run(
        &self,
        workspace_id: Option<&str>,
        workspace_name: &str,
        provider_id: Option<&str>,
        thread_id: &str,
        thread_title: &str,
        run_id: Option<&str>,
        billing_kind: BillingKind,
    ) -> Result<Option<BudgetIncident>, RpcError> {
        // Subscription-included OAuth usage is strictly telemetry-only — NEVER financially halted.
        if billing_kind == BillingKind::SubscriptionIncluded {
            return Ok(None);
        }

        let policies = self
            .db
            .list_budget_policies()
            .map_err(|e| RpcError::new(ErrorCode::DatabaseError, e.to_string()))?;
        let active_incidents = self
            .db
            .list_active_budget_incidents()
            .map_err(|e| RpcError::new(ErrorCode::DatabaseError, e.to_string()))?;

        let mut soft_warning: Option<BudgetIncident> = None;

        for policy in policies
            .into_iter()
            .filter(|p| p.enabled && p.billing_kind == BillingKind::MeteredApi && p.monthly_limit_cents > 0)
        {
            if !policy_matches(&policy, workspace_id, provider_id) {
                continue;
            }
            let spent = self
                .db
                .sum_monthly_metered_cents(policy.scope, policy.scope_id.as_deref())
                .map_err(|e| RpcError::new(ErrorCode::DatabaseError, e.to_string()))?;

            let pct = spent.saturating_mul(100) / policy.monthly_limit_cents.max(1);
            if pct >= u64::from(policy.hard_stop_pct) {
                let incident = self
                    .db
                    .record_budget_incident(
                        &policy.id,
                        run_id,
                        Some(thread_id),
                        BudgetSeverity::HardStop,
                        spent,
                        policy.monthly_limit_cents,
                    )
                    .map_err(|e| RpcError::new(ErrorCode::DatabaseError, e.to_string()))?;
                self.events.emit(PushEvent::BudgetAlert(incident.clone()));

                // Surface an actionable Inbox card allowing 1-click cap increase & resume.
                let _ = self.attention.raise(NewAttentionItem {
                    kind: AttentionKind::HumanGate,
                    workspace_id: workspace_id.unwrap_or("global").to_owned(),
                    workspace_name: workspace_name.to_owned(),
                    thread_id: thread_id.to_owned(),
                    thread_title: thread_title.to_owned(),
                    run_id: run_id.map(ToOwned::to_owned),
                    node_id: None,
                    agent_id: None,
                    slot_key: None,
                    slot_label: Some(policy.label.clone()),
                    group_key: Some(format!("budget:{}", policy.id)),
                    title: format!("Budget limit reached: {}", policy.label),
                    question: format!(
                        "Metered API spend (${:.2}) reached {}% of the ${:.2} cap for '{}'. Raise cap to continue?",
                        spent as f64 / 100.0,
                        pct,
                        policy.monthly_limit_cents as f64 / 100.0,
                        policy.label,
                    ),
                    consequence: "Metered API calls are paused until you approve a temporary budget override.".to_owned(),
                    evidence_json: json!({
                        "kind": "budget_cap",
                        "budget_incident_id": incident.id,
                        "policy_id": policy.id,
                        "spent_cents": spent,
                        "limit_cents": policy.monthly_limit_cents,
                    })
                    .to_string(),
                    options: vec![
                        AttentionOption {
                            id: "override_500".to_owned(),
                            label: "+$5.00 & Continue".to_owned(),
                            description: Some("Raise cap by $5.00 for this month".to_owned()),
                            action: Some("allow".to_owned()),
                            high_impact: false,
                        },
                        AttentionOption {
                            id: "deny".to_owned(),
                            label: "Keep Paused".to_owned(),
                            description: None,
                            action: Some("deny".to_owned()),
                            high_impact: false,
                        },
                    ],
                    original_input: format!("Budget guardrail triggered for {}", policy.label),
                    summary: None,
                    summary_state: AttentionSummaryState::None,
                    resolver_ref: None,
                });

                return Err(RpcError::new(
                    ErrorCode::Conflict,
                    format!(
                        "Metered API budget cap reached for '{}' (${:.2} / ${:.2}); raise cap in Inbox or Settings to resume.",
                        policy.label,
                        spent as f64 / 100.0,
                        policy.monthly_limit_cents as f64 / 100.0,
                    ),
                ));
            }

            if pct >= u64::from(policy.soft_warn_pct) {
                let already_warned = active_incidents
                    .iter()
                    .any(|i| i.policy_id == policy.id && i.severity == BudgetSeverity::SoftWarn);
                if !already_warned {
                    let incident = self
                        .db
                        .record_budget_incident(
                            &policy.id,
                            run_id,
                            Some(thread_id),
                            BudgetSeverity::SoftWarn,
                            spent,
                            policy.monthly_limit_cents,
                        )
                        .map_err(|e| RpcError::new(ErrorCode::DatabaseError, e.to_string()))?;
                    self.events.emit(PushEvent::BudgetAlert(incident.clone()));
                    soft_warning = Some(incident);
                }
            }
        }

        Ok(soft_warning)
    }

    pub fn record_spend(
        &self,
        workspace_id: Option<&str>,
        provider_id: Option<&str>,
        run_id: Option<&str>,
        billing_kind: BillingKind,
        cost_usd: f64,
        tokens_total: u64,
    ) {
        let cents = if cost_usd.is_finite() && cost_usd > 0.0 {
            (cost_usd * 100.0).round() as u64
        } else {
            0
        };
        let _ = self.db.record_budget_usage(
            workspace_id,
            provider_id,
            run_id,
            billing_kind,
            cents,
            tokens_total,
        );
    }

    pub fn summary(&self) -> Result<BudgetSummary, RpcError> {
        let total_metered_spent_cents = self
            .db
            .sum_monthly_metered_cents(BudgetScope::Global, None)
            .map_err(|e| RpcError::new(ErrorCode::DatabaseError, e.to_string()))?;
        let total_subscription_tokens = self
            .db
            .sum_monthly_subscription_tokens()
            .map_err(|e| RpcError::new(ErrorCode::DatabaseError, e.to_string()))?;
        let policies = self
            .db
            .list_budget_policies()
            .map_err(|e| RpcError::new(ErrorCode::DatabaseError, e.to_string()))?;
        let active_incidents = self
            .db
            .list_active_budget_incidents()
            .map_err(|e| RpcError::new(ErrorCode::DatabaseError, e.to_string()))?;
        Ok(BudgetSummary {
            total_metered_spent_cents,
            total_subscription_tokens,
            policies,
            active_incidents,
        })
    }

    pub fn upsert_policy(&self, params: &BudgetUpsertParams) -> Result<BudgetPolicy, RpcError> {
        if params.label.trim().is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "budget policy label must not be empty",
            ));
        }
        self.db
            .upsert_budget_policy(params)
            .map_err(|e| RpcError::new(ErrorCode::DatabaseError, e.to_string()))
    }

    pub fn delete_policy(&self, id: &str) -> Result<bool, RpcError> {
        self.db
            .delete_budget_policy(id)
            .map_err(|e| RpcError::new(ErrorCode::DatabaseError, e.to_string()))
    }

    pub fn override_incident(
        &self,
        params: &BudgetOverrideParams,
    ) -> Result<BudgetOverrideResult, RpcError> {
        let incident = self
            .db
            .override_budget_incident(&params.incident_id, params.extra_cents)
            .map_err(|e| RpcError::new(ErrorCode::DatabaseError, e.to_string()))?
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("budget incident '{}' not found", params.incident_id),
                )
            })?;
        self.events.emit(PushEvent::BudgetAlert(incident.clone()));
        let summary = self.summary()?;
        Ok(BudgetOverrideResult { incident, summary })
    }
}

fn policy_matches(
    policy: &BudgetPolicy,
    workspace_id: Option<&str>,
    provider_id: Option<&str>,
) -> bool {
    match policy.scope {
        BudgetScope::Global => true,
        BudgetScope::Workspace => policy.scope_id.as_deref() == workspace_id,
        BudgetScope::Provider => policy.scope_id.as_deref() == provider_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use legato_protocol::{IsolationMode, WorkspaceMode};
    use tokio::sync::broadcast;

    #[tokio::test]
    async fn budget_guard_never_halts_subscription_and_enforces_metered_80_and_100()
    -> Result<(), Box<dyn std::error::Error>> {
        let db = Store::open_in_memory()?;
        let ws = db.create_workspace(
            "BudgetWS",
            "/tmp/bws",
            WorkspaceMode::Engineering,
            IsolationMode::DirectSnapshot,
        )?;
        let thread = db.create_thread(&ws.id, None, "Budget Thread", WorkspaceMode::Engineering)?;
        let (tx, _rx) = broadcast::channel(64);
        let events = EventPublisher::new(db.clone(), tx);
        let attention = Arc::new(AttentionBus::new(db.clone(), events.clone()));
        let guard = BudgetGuard::new(db.clone(), events, attention);

        guard.upsert_policy(&BudgetUpsertParams {
            id: None,
            scope: BudgetScope::Global,
            scope_id: None,
            label: "API Cap".to_owned(),
            billing_kind: BillingKind::MeteredApi,
            monthly_limit_cents: 1000,
            soft_warn_pct: 80,
            hard_stop_pct: 100,
            enabled: true,
        })?;

        // Spend $8.50 -> triggers 80% soft warn, does NOT halt.
        guard.record_spend(Some(&ws.id), None, None, BillingKind::MeteredApi, 8.50, 5000);
        let warn = guard
            .check_before_run(
                Some(&ws.id),
                "BudgetWS",
                None,
                &thread.id,
                "Budget Thread",
                None,
                BillingKind::MeteredApi,
            )
            .await?;
        assert!(warn.is_some_and(|i| i.severity == BudgetSeverity::SoftWarn));

        // Spend another $2.00 -> crosses 100%, hard stops metered API!
        guard.record_spend(Some(&ws.id), None, None, BillingKind::MeteredApi, 2.00, 1000);
        let hard = guard
            .check_before_run(
                Some(&ws.id),
                "BudgetWS",
                None,
                &thread.id,
                "Budget Thread",
                None,
                BillingKind::MeteredApi,
            )
            .await;
        assert!(hard.is_err());

        // SubscriptionIncluded NEVER hard-stops even when metered cap is exceeded!
        let sub = guard
            .check_before_run(
                Some(&ws.id),
                "BudgetWS",
                None,
                &thread.id,
                "Budget Thread",
                None,
                BillingKind::SubscriptionIncluded,
            )
            .await?;
        assert!(sub.is_none());
        Ok(())
    }
}
