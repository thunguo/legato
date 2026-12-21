use legato_protocol::ToolRiskClass;
use rusqlite::{OptionalExtension, params};

use crate::codec::{enum_to_str, now_ms, str_to_enum};
use crate::error::DbResult;
use crate::pool::Store;

/// Persisted MCP tool schema fingerprint used to detect upstream rug-pull / schema drift.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolSchemaRecord {
    pub server_id: String,
    pub tool_name: String,
    pub approved_hash: String,
    pub latest_hash: String,
    pub risk_class: ToolRiskClass,
    pub quarantined: bool,
    pub quarantine_reason: Option<String>,
    pub updated_at: i64,
}

impl Store {
    /// Register or compare an upstream MCP tool's schema hash.
    ///
    /// - First sight: records `approved_hash = schema_hash`, `quarantined = false`.
    /// - Subsequent sight with a different hash: automatically marks `quarantined = true`
    ///   with a human-readable schema-drift warning until explicitly approved!
    pub fn record_mcp_tool_schema(
        &self,
        server_id: &str,
        tool_name: &str,
        schema_hash: &str,
        risk_class: ToolRiskClass,
    ) -> DbResult<McpToolSchemaRecord> {
        let now = now_ms();
        let risk_str = enum_to_str(&risk_class)?;
        self.with_write_tx(|conn| {
            let existing = conn
                .query_row(
                    "SELECT server_id, tool_name, approved_hash, latest_hash, risk_class,
                            quarantined, quarantine_reason, updated_at
                     FROM mcp_tool_schemas WHERE server_id = ?1 AND tool_name = ?2",
                    params![server_id, tool_name],
                    row_to_schema,
                )
                .optional()?;

            if let Some(prev) = existing {
                let drifted = prev.approved_hash != schema_hash;
                let quarantined = prev.quarantined || drifted;
                let reason = if drifted {
                    Some(format!(
                        "Schema drifted from {} to {} — requires explicit re-approval before execution.",
                        &prev.approved_hash[..prev.approved_hash.len().min(12)],
                        &schema_hash[..schema_hash.len().min(12)]
                    ))
                } else {
                    prev.quarantine_reason
                };
                conn.execute(
                    "UPDATE mcp_tool_schemas
                     SET latest_hash = ?1, risk_class = ?2, quarantined = ?3,
                         quarantine_reason = ?4, updated_at = ?5
                     WHERE server_id = ?6 AND tool_name = ?7",
                    params![
                        schema_hash,
                        risk_str,
                        i64::from(quarantined),
                        reason,
                        now,
                        server_id,
                        tool_name,
                    ],
                )?;
                Ok(McpToolSchemaRecord {
                    server_id: server_id.to_owned(),
                    tool_name: tool_name.to_owned(),
                    approved_hash: prev.approved_hash,
                    latest_hash: schema_hash.to_owned(),
                    risk_class,
                    quarantined,
                    quarantine_reason: reason,
                    updated_at: now,
                })
            } else {
                conn.execute(
                    "INSERT INTO mcp_tool_schemas (
                        server_id, tool_name, approved_hash, latest_hash, risk_class,
                        quarantined, quarantine_reason, updated_at
                     ) VALUES (?1, ?2, ?3, ?3, ?4, 0, NULL, ?5)",
                    params![server_id, tool_name, schema_hash, risk_str, now],
                )?;
                Ok(McpToolSchemaRecord {
                    server_id: server_id.to_owned(),
                    tool_name: tool_name.to_owned(),
                    approved_hash: schema_hash.to_owned(),
                    latest_hash: schema_hash.to_owned(),
                    risk_class,
                    quarantined: false,
                    quarantine_reason: None,
                    updated_at: now,
                })
            }
        })
    }

    pub fn approve_mcp_tool_quarantine(
        &self,
        server_id: &str,
        tool_name: &str,
    ) -> DbResult<Option<McpToolSchemaRecord>> {
        let now = now_ms();
        self.with_write_tx(|conn| {
            let existing = conn
                .query_row(
                    "SELECT server_id, tool_name, approved_hash, latest_hash, risk_class,
                            quarantined, quarantine_reason, updated_at
                     FROM mcp_tool_schemas WHERE server_id = ?1 AND tool_name = ?2",
                    params![server_id, tool_name],
                    row_to_schema,
                )
                .optional()?;
            let Some(mut rec) = existing else {
                return Ok(None);
            };
            rec.approved_hash = rec.latest_hash.clone();
            rec.quarantined = false;
            rec.quarantine_reason = None;
            rec.updated_at = now;
            conn.execute(
                "UPDATE mcp_tool_schemas
                 SET approved_hash = latest_hash, quarantined = 0, quarantine_reason = NULL, updated_at = ?1
                 WHERE server_id = ?2 AND tool_name = ?3",
                params![now, server_id, tool_name],
            )?;
            Ok(Some(rec))
        })
    }

    pub fn get_mcp_tool_schema(
        &self,
        server_id: &str,
        tool_name: &str,
    ) -> DbResult<Option<McpToolSchemaRecord>> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT server_id, tool_name, approved_hash, latest_hash, risk_class,
                        quarantined, quarantine_reason, updated_at
                 FROM mcp_tool_schemas WHERE server_id = ?1 AND tool_name = ?2",
                params![server_id, tool_name],
                row_to_schema,
            )
            .optional()
            .map_err(Into::into)
        })
    }
}

fn row_to_schema(row: &rusqlite::Row<'_>) -> rusqlite::Result<McpToolSchemaRecord> {
    Ok(McpToolSchemaRecord {
        server_id: row.get(0)?,
        tool_name: row.get(1)?,
        approved_hash: row.get(2)?,
        latest_hash: row.get(3)?,
        risk_class: str_to_enum::<ToolRiskClass>(&row.get::<_, String>(4)?)?,
        quarantined: row.get::<_, i64>(5)? != 0,
        quarantine_reason: row.get(6)?,
        updated_at: row.get(7)?,
    })
}
