use legato_protocol::{
    PolicyEffect, PolicyOrigin, PolicyRule, PolicyScope, PolicyTarget, PolicyUpsertParams,
};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{enum_to_str, new_id, now_ms, str_to_enum};
use crate::error::{DbError, DbResult};
use crate::pool::Store;

const POLICY_SELECT_COLS: &str = "id, name, effect, scope_kind, scope_id, origin, target_json, enabled, reason, created_at, updated_at";

impl Store {
    pub fn upsert_policy_rule(&self, p: &PolicyUpsertParams) -> DbResult<PolicyRule> {
        let now = now_ms();
        let id =
            p.id.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| new_id("pol"), str::to_owned);
        let (scope_kind, scope_id) = p.scope.as_db_parts();
        let effect_str = enum_to_str(&p.effect)?;
        let origin_str = enum_to_str(&p.origin)?;
        let target_json = serde_json::to_string(&p.target)?;

        self.with_write_tx(|conn| {
            let existing_created: Option<i64> = conn
                .query_row(
                    "SELECT created_at FROM policy_rules WHERE id = ?1",
                    params![&id],
                    |row| row.get(0),
                )
                .optional()?;
            let created_at = existing_created.unwrap_or(now);

            let changed = conn.execute(
                "INSERT INTO policy_rules (
                    id, name, effect, scope_kind, scope_id, origin, target_json,
                    enabled, reason, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(id) DO UPDATE SET
                    name = excluded.name,
                    effect = excluded.effect,
                    scope_kind = excluded.scope_kind,
                    scope_id = excluded.scope_id,
                    target_json = excluded.target_json,
                    enabled = excluded.enabled,
                    reason = excluded.reason,
                    updated_at = excluded.updated_at
                 WHERE policy_rules.origin = excluded.origin",
                params![
                    &id,
                    p.name.trim(),
                    effect_str,
                    scope_kind,
                    scope_id,
                    origin_str,
                    target_json,
                    i64::from(p.enabled),
                    p.reason.as_deref(),
                    created_at,
                    now,
                ],
            )?;

            if changed == 0 {
                return Err(DbError::Conflict(format!(
                    "policy rule {id} has a different origin"
                )));
            }
            Ok(PolicyRule {
                id,
                name: p.name.trim().to_owned(),
                effect: p.effect,
                scope: p.scope.clone(),
                origin: p.origin,
                target: p.target.clone(),
                enabled: p.enabled,
                reason: p.reason.clone(),
                created_at,
                updated_at: now,
            })
        })
    }

    pub fn get_policy_rule(&self, rule_id: &str) -> DbResult<PolicyRule> {
        self.with_read(|conn| {
            let sql = format!("SELECT {POLICY_SELECT_COLS} FROM policy_rules WHERE id = ?1");
            conn.query_row(&sql, params![rule_id], map_policy_rule)
                .optional()?
                .ok_or_else(|| DbError::NotFound(format!("policy_rule {rule_id}")))
        })
    }

    pub fn delete_policy_rule(&self, rule_id: &str) -> DbResult<bool> {
        self.with_write(|conn| {
            let changed = conn.execute(
                "DELETE FROM policy_rules WHERE id = ?1 AND origin = 'user_configured'",
                params![rule_id],
            )?;
            Ok(changed > 0)
        })
    }

    /// List all enabled rules matching any active scope (`Global`, `workspace_id`, `thread_id`, `run_id`).
    pub fn list_effective_policy_rules(
        &self,
        workspace_id: Option<&str>,
        thread_id: Option<&str>,
        run_id: Option<&str>,
    ) -> DbResult<Vec<PolicyRule>> {
        self.with_read(|conn| {
            let sql = format!(
                "SELECT {POLICY_SELECT_COLS} FROM policy_rules
                 WHERE enabled = 1
                   AND (
                       scope_kind = 'global'
                       OR (scope_kind = 'workspace' AND ?1 IS NOT NULL AND scope_id = ?1)
                       OR (scope_kind = 'session' AND ?2 IS NOT NULL AND scope_id = ?2)
                       OR (scope_kind = 'run' AND ?3 IS NOT NULL AND scope_id = ?3)
                   )
                 ORDER BY created_at ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params![workspace_id, thread_id, run_id], map_policy_rule)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    /// List rules for UI management (optionally filtered by workspace, thread, and/or origin).
    pub fn list_policy_rules(
        &self,
        workspace_id: Option<&str>,
        thread_id: Option<&str>,
        origin: Option<PolicyOrigin>,
    ) -> DbResult<Vec<PolicyRule>> {
        let origin_str = origin.map(|o| enum_to_str(&o)).transpose()?;
        self.with_read(|conn| {
            let sql = format!(
                "SELECT {POLICY_SELECT_COLS} FROM policy_rules
                 WHERE (?1 IS NULL OR scope_kind = 'global' OR (scope_kind = 'workspace' AND scope_id = ?1))
                   AND (?2 IS NULL OR (scope_kind = 'session' AND scope_id = ?2))
                   AND (?3 IS NULL OR origin = ?3)
                 ORDER BY updated_at DESC, created_at DESC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params![workspace_id, thread_id, origin_str], map_policy_rule)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    /// Revoke an inbox grant atomically, never an unrelated user guardrail.
    pub fn revoke_session_grant(&self, rule_id: &str) -> DbResult<bool> {
        self.with_write(|conn| {
            Ok(conn.execute(
                "DELETE FROM policy_rules WHERE id = ?1 AND scope_kind = 'session'
                 AND origin = 'session_allow_similar' AND effect = 'allow'",
                params![rule_id],
            )? != 0)
        })
    }

    /// List active `SessionAllowSimilar` grants for one thread (for UI viewing & 1-click revoke).
    pub fn list_session_grants(&self, thread_id: &str) -> DbResult<Vec<PolicyRule>> {
        self.with_read(|conn| {
            let sql = format!(
                "SELECT {POLICY_SELECT_COLS} FROM policy_rules
                 WHERE enabled = 1
                   AND scope_kind = 'session'
                   AND scope_id = ?1
                   AND origin = 'session_allow_similar'
                 ORDER BY created_at DESC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params![thread_id], map_policy_rule)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    /// Revoke all `SessionAllowSimilar` grants scoped to a specific run or thread if needed.
    pub fn delete_session_grants_for_thread(&self, thread_id: &str) -> DbResult<usize> {
        self.with_write(|conn| {
            let deleted = conn.execute(
                "DELETE FROM policy_rules
                 WHERE scope_kind = 'session'
                   AND scope_id = ?1
                   AND origin = 'session_allow_similar'",
                params![thread_id],
            )?;
            Ok(deleted)
        })
    }

    pub fn get_workspace_strict_workflow_safety(&self, workspace_id: &str) -> DbResult<bool> {
        self.with_read(|conn| {
            let flag: Option<i64> = conn
                .query_row(
                    "SELECT strict_workflow_safety FROM workspace_policy_settings WHERE workspace_id = ?1",
                    params![workspace_id],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(flag.unwrap_or(0) != 0)
        })
    }

    pub fn set_workspace_strict_workflow_safety(
        &self,
        workspace_id: &str,
        strict: bool,
    ) -> DbResult<bool> {
        let now = now_ms();
        self.with_write(|conn| {
            conn.execute(
                "INSERT INTO workspace_policy_settings (workspace_id, strict_workflow_safety, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(workspace_id) DO UPDATE SET
                    strict_workflow_safety = excluded.strict_workflow_safety,
                    updated_at = excluded.updated_at",
                params![workspace_id, i64::from(strict), now],
            )?;
            Ok(strict)
        })
    }
}

fn map_policy_rule(row: &Row<'_>) -> rusqlite::Result<PolicyRule> {
    let effect_str: String = row.get(2)?;
    let scope_kind: String = row.get(3)?;
    let scope_id: String = row.get(4)?;
    let origin_str: String = row.get(5)?;
    let target_json: String = row.get(6)?;
    let target: PolicyTarget = serde_json::from_str(&target_json).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(PolicyRule {
        id: row.get(0)?,
        name: row.get(1)?,
        effect: str_to_enum::<PolicyEffect>(&effect_str)?,
        scope: PolicyScope::from_db_parts(&scope_kind, &scope_id),
        origin: str_to_enum::<PolicyOrigin>(&origin_str)?,
        target,
        enabled: row.get::<_, i64>(7)? != 0,
        reason: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}
