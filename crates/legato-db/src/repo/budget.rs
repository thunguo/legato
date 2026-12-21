use chrono::{Datelike, TimeZone, Utc};
use legato_protocol::{
    BillingKind, BudgetIncident, BudgetPolicy, BudgetScope, BudgetSeverity, BudgetUpsertParams,
};
use rusqlite::{OptionalExtension, params};

use crate::codec::{enum_to_str, new_id, now_ms, str_to_enum};
use crate::error::DbResult;
use crate::pool::Store;

fn start_of_current_month_ms() -> i64 {
    let now = Utc::now();
    Utc.with_ymd_and_hms(now.year(), now.month(), 1, 0, 0, 0)
        .single()
        .map_or(0, |dt| dt.timestamp_millis())
}

impl Store {
    pub fn list_budget_policies(&self) -> DbResult<Vec<BudgetPolicy>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, scope, scope_id, label, billing_kind, monthly_limit_cents,
                        soft_warn_pct, hard_stop_pct, enabled, created_at, updated_at
                 FROM budget_policies
                 ORDER BY updated_at DESC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(BudgetPolicy {
                    id: row.get(0)?,
                    scope: str_to_enum::<BudgetScope>(&row.get::<_, String>(1)?)?,
                    scope_id: row.get(2)?,
                    label: row.get(3)?,
                    billing_kind: str_to_enum::<BillingKind>(&row.get::<_, String>(4)?)?,
                    monthly_limit_cents: row.get::<_, i64>(5)?.max(0) as u64,
                    soft_warn_pct: row.get::<_, i64>(6)?.clamp(1, 100) as u8,
                    hard_stop_pct: row.get::<_, i64>(7)?.clamp(1, 100) as u8,
                    enabled: row.get::<_, i64>(8)? != 0,
                    created_at: row.get(9)?,
                    updated_at: row.get(10)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn upsert_budget_policy(&self, params: &BudgetUpsertParams) -> DbResult<BudgetPolicy> {
        let id = params
            .id
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .map_or_else(|| new_id("bpol"), ToOwned::to_owned);
        let now = now_ms();
        let scope_str = enum_to_str(&params.scope)?;
        let billing_str = enum_to_str(&params.billing_kind)?;
        let soft = params.soft_warn_pct.clamp(1, 100);
        let hard = params.hard_stop_pct.clamp(soft, 100);
        self.with_write_tx(|conn| {
            let created_at: i64 = conn
                .query_row(
                    "SELECT created_at FROM budget_policies WHERE id = ?1",
                    params![id],
                    |row| row.get(0),
                )
                .optional()?
                .unwrap_or(now);
            conn.execute(
                "INSERT INTO budget_policies (
                    id, scope, scope_id, label, billing_kind, monthly_limit_cents,
                    soft_warn_pct, hard_stop_pct, enabled, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(id) DO UPDATE SET
                    scope = excluded.scope,
                    scope_id = excluded.scope_id,
                    label = excluded.label,
                    billing_kind = excluded.billing_kind,
                    monthly_limit_cents = excluded.monthly_limit_cents,
                    soft_warn_pct = excluded.soft_warn_pct,
                    hard_stop_pct = excluded.hard_stop_pct,
                    enabled = excluded.enabled,
                    updated_at = excluded.updated_at",
                params![
                    id,
                    scope_str,
                    params.scope_id,
                    params.label.trim(),
                    billing_str,
                    params.monthly_limit_cents as i64,
                    i64::from(soft),
                    i64::from(hard),
                    i64::from(params.enabled),
                    created_at,
                    now,
                ],
            )?;
            Ok(BudgetPolicy {
                id,
                scope: params.scope,
                scope_id: params.scope_id.clone(),
                label: params.label.trim().to_owned(),
                billing_kind: params.billing_kind,
                monthly_limit_cents: params.monthly_limit_cents,
                soft_warn_pct: soft,
                hard_stop_pct: hard,
                enabled: params.enabled,
                created_at,
                updated_at: now,
            })
        })
    }

    pub fn delete_budget_policy(&self, id: &str) -> DbResult<bool> {
        self.with_write_tx(|conn| {
            let deleted = conn.execute("DELETE FROM budget_policies WHERE id = ?1", params![id])?;
            Ok(deleted > 0)
        })
    }

    pub fn record_budget_usage(
        &self,
        workspace_id: Option<&str>,
        provider_id: Option<&str>,
        run_id: Option<&str>,
        billing_kind: BillingKind,
        cost_cents: u64,
        tokens_total: u64,
    ) -> DbResult<()> {
        let id = new_id("busg");
        let billing_str = enum_to_str(&billing_kind)?;
        let now = now_ms();
        self.with_write_tx(|conn| {
            conn.execute(
                "INSERT INTO budget_usage_ledger (
                    id, policy_scope, workspace_id, provider_id, run_id,
                    billing_kind, cost_cents, tokens_total, created_at
                 ) VALUES (?1, 'global', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    id,
                    workspace_id,
                    provider_id,
                    run_id,
                    billing_str,
                    cost_cents as i64,
                    tokens_total as i64,
                    now,
                ],
            )?;
            Ok(())
        })
    }

    pub fn sum_monthly_metered_cents(
        &self,
        scope: BudgetScope,
        scope_id: Option<&str>,
    ) -> DbResult<u64> {
        let month_start = start_of_current_month_ms();
        self.with_read(|conn| {
            let total: i64 = match (scope, scope_id) {
                (BudgetScope::Workspace, Some(ws)) => conn.query_row(
                    "SELECT COALESCE(SUM(cost_cents), 0) FROM budget_usage_ledger
                     WHERE billing_kind = 'metered_api' AND workspace_id = ?1 AND created_at >= ?2",
                    params![ws, month_start],
                    |row| row.get(0),
                )?,
                (BudgetScope::Provider, Some(prov)) => conn.query_row(
                    "SELECT COALESCE(SUM(cost_cents), 0) FROM budget_usage_ledger
                     WHERE billing_kind = 'metered_api' AND provider_id = ?1 AND created_at >= ?2",
                    params![prov, month_start],
                    |row| row.get(0),
                )?,
                _ => conn.query_row(
                    "SELECT COALESCE(SUM(cost_cents), 0) FROM budget_usage_ledger
                     WHERE billing_kind = 'metered_api' AND created_at >= ?1",
                    params![month_start],
                    |row| row.get(0),
                )?,
            };
            Ok(total.max(0) as u64)
        })
    }

    pub fn sum_monthly_subscription_tokens(&self) -> DbResult<u64> {
        let month_start = start_of_current_month_ms();
        self.with_read(|conn| {
            let total: i64 = conn.query_row(
                "SELECT COALESCE(SUM(tokens_total), 0) FROM budget_usage_ledger
                 WHERE billing_kind = 'subscription_included' AND created_at >= ?1",
                params![month_start],
                |row| row.get(0),
            )?;
            Ok(total.max(0) as u64)
        })
    }

    pub fn record_budget_incident(
        &self,
        policy_id: &str,
        run_id: Option<&str>,
        thread_id: Option<&str>,
        severity: BudgetSeverity,
        spent_cents: u64,
        limit_cents: u64,
    ) -> DbResult<BudgetIncident> {
        let id = new_id("binc");
        let sev_str = enum_to_str(&severity)?;
        let now = now_ms();
        self.with_write_tx(|conn| {
            conn.execute(
                "INSERT INTO budget_incidents (
                    id, policy_id, run_id, thread_id, severity,
                    spent_cents, limit_cents, override_cents, resolved, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, 0, ?8)",
                params![
                    id,
                    policy_id,
                    run_id,
                    thread_id,
                    sev_str,
                    spent_cents as i64,
                    limit_cents as i64,
                    now,
                ],
            )?;
            Ok(BudgetIncident {
                id,
                policy_id: policy_id.to_owned(),
                run_id: run_id.map(ToOwned::to_owned),
                thread_id: thread_id.map(ToOwned::to_owned),
                severity,
                spent_cents,
                limit_cents,
                override_cents: 0,
                resolved: false,
                created_at: now,
            })
        })
    }

    pub fn list_active_budget_incidents(&self) -> DbResult<Vec<BudgetIncident>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, policy_id, run_id, thread_id, severity,
                        spent_cents, limit_cents, override_cents, resolved, created_at
                 FROM budget_incidents
                 WHERE resolved = 0
                 ORDER BY created_at DESC
                 LIMIT 50",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(BudgetIncident {
                    id: row.get(0)?,
                    policy_id: row.get(1)?,
                    run_id: row.get(2)?,
                    thread_id: row.get(3)?,
                    severity: str_to_enum::<BudgetSeverity>(&row.get::<_, String>(4)?)?,
                    spent_cents: row.get::<_, i64>(5)?.max(0) as u64,
                    limit_cents: row.get::<_, i64>(6)?.max(0) as u64,
                    override_cents: row.get::<_, i64>(7)?.max(0) as u64,
                    resolved: row.get::<_, i64>(8)? != 0,
                    created_at: row.get(9)?,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn override_budget_incident(
        &self,
        incident_id: &str,
        extra_cents: u64,
    ) -> DbResult<Option<BudgetIncident>> {
        let now = now_ms();
        self.with_write_tx(|conn| {
            let existing = conn
                .query_row(
                    "SELECT id, policy_id, run_id, thread_id, severity,
                            spent_cents, limit_cents, override_cents, resolved, created_at
                     FROM budget_incidents WHERE id = ?1",
                    params![incident_id],
                    |row| {
                        Ok(BudgetIncident {
                            id: row.get(0)?,
                            policy_id: row.get(1)?,
                            run_id: row.get(2)?,
                            thread_id: row.get(3)?,
                            severity: str_to_enum::<BudgetSeverity>(&row.get::<_, String>(4)?)?,
                            spent_cents: row.get::<_, i64>(5)?.max(0) as u64,
                            limit_cents: row.get::<_, i64>(6)?.max(0) as u64,
                            override_cents: row.get::<_, i64>(7)?.max(0) as u64,
                            resolved: row.get::<_, i64>(8)? != 0,
                            created_at: row.get(9)?,
                        })
                    },
                )
                .optional()?;
            let Some(mut inc) = existing else {
                return Ok(None);
            };
            inc.override_cents = inc.override_cents.saturating_add(extra_cents);
            inc.resolved = true;
            conn.execute(
                "UPDATE budget_incidents SET override_cents = ?1, resolved = 1 WHERE id = ?2",
                params![inc.override_cents as i64, incident_id],
            )?;
            conn.execute(
                "UPDATE budget_policies
                 SET monthly_limit_cents = monthly_limit_cents + ?1, updated_at = ?2
                 WHERE id = ?3",
                params![extra_cents as i64, now, inc.policy_id],
            )?;
            Ok(Some(inc))
        })
    }
}
