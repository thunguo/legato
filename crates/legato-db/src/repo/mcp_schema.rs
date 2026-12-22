use legato_protocol::{McpToolInfo, ToolRiskClass};
use rusqlite::{OptionalExtension, params};

use crate::codec::{enum_to_str, now_ms, str_to_enum};
use crate::error::DbResult;
use crate::pool::Store;

/// Persisted MCP tool schema fingerprint & cached catalog metadata used both for
/// rug-pull schema-drift quarantine AND 0ms-restart progressive tool discovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolSchemaRecord {
    pub server_id: String,
    pub tool_name: String,
    pub approved_hash: String,
    pub latest_hash: String,
    pub risk_class: ToolRiskClass,
    pub quarantined: bool,
    pub quarantine_reason: Option<String>,
    pub description: String,
    pub input_schema_json: String,
    pub updated_at: i64,
}

const SCHEMA_SELECT_COLS: &str = "server_id, tool_name, approved_hash, latest_hash, risk_class,
    quarantined, quarantine_reason, description, input_schema_json, updated_at";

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
        self.record_mcp_tool_schema_with_catalog(
            server_id,
            tool_name,
            schema_hash,
            risk_class,
            None,
            None,
        )
    }

    pub fn record_mcp_tool_schema_with_catalog(
        &self,
        server_id: &str,
        tool_name: &str,
        schema_hash: &str,
        risk_class: ToolRiskClass,
        description: Option<&str>,
        input_schema_json: Option<&str>,
    ) -> DbResult<McpToolSchemaRecord> {
        self.with_write_tx(|conn| {
            record_schema(
                conn,
                server_id,
                tool_name,
                schema_hash,
                risk_class,
                description,
                input_schema_json,
            )
        })
    }

    /// Publish a complete tools/list snapshot atomically. Retain fingerprints for
    /// disappeared tools so removing and re-adding a tool cannot reset quarantine.
    pub fn replace_mcp_tool_catalog(
        &self,
        server_id: &str,
        tools: &mut [McpToolInfo],
    ) -> DbResult<()> {
        self.with_write_tx(|conn| {
            // Empty text cannot be a JSON schema and marks a fingerprint without a live entry.
            conn.execute(
                "UPDATE mcp_tool_schemas SET input_schema_json = '', description = ''
                 WHERE server_id = ?1 AND input_schema_json <> ''",
                params![server_id],
            )?;
            for tool in tools {
                let row = record_schema(
                    conn,
                    server_id,
                    &tool.name,
                    &tool.schema_hash,
                    tool.risk_class,
                    Some(&tool.description),
                    Some(&tool.input_schema_json),
                )?;
                tool.quarantined = row.quarantined;
                tool.quarantine_reason = row.quarantine_reason;
            }
            Ok(())
        })
    }

    pub fn approve_mcp_tool_quarantine(
        &self,
        server_id: &str,
        tool_name: &str,
    ) -> DbResult<Option<McpToolSchemaRecord>> {
        let now = now_ms();
        self.with_write_tx(|conn| {
            let select_sql = format!(
                "SELECT {SCHEMA_SELECT_COLS} FROM mcp_tool_schemas WHERE server_id = ?1 AND tool_name = ?2"
            );
            let existing = conn
                .query_row(&select_sql, params![server_id, tool_name], row_to_schema)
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
            let sql = format!(
                "SELECT {SCHEMA_SELECT_COLS} FROM mcp_tool_schemas WHERE server_id = ?1 AND tool_name = ?2"
            );
            conn.query_row(&sql, params![server_id, tool_name], row_to_schema)
                .optional()
                .map_err(Into::into)
        })
    }

    pub fn list_mcp_tool_schemas_for_server(
        &self,
        server_id: &str,
    ) -> DbResult<Vec<McpToolSchemaRecord>> {
        self.with_read(|conn| {
            let sql = format!(
                "SELECT {SCHEMA_SELECT_COLS} FROM mcp_tool_schemas
                 WHERE server_id = ?1 AND input_schema_json <> '' ORDER BY tool_name ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params![server_id], row_to_schema)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    /// Keep script snapshots and repeated visibility checks independent of schema size.
    pub fn mcp_tool_identities(&self, server_id: &str) -> DbResult<Vec<(String, String)>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT tool_name, approved_hash FROM mcp_tool_schemas
                 WHERE server_id = ?1 AND input_schema_json <> '' ORDER BY tool_name",
            )?;
            let identities = stmt
                .query_map(params![server_id], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(identities)
        })
    }

    pub fn delete_mcp_tool_schemas_for_server(&self, server_id: &str) -> DbResult<usize> {
        self.with_write(|conn| {
            let removed = conn.execute(
                "DELETE FROM mcp_tool_schemas WHERE server_id = ?1",
                params![server_id],
            )?;
            Ok(removed)
        })
    }
}

fn record_schema(
    conn: &rusqlite::Connection,
    server_id: &str,
    tool_name: &str,
    schema_hash: &str,
    risk_class: ToolRiskClass,
    description: Option<&str>,
    input_schema_json: Option<&str>,
) -> DbResult<McpToolSchemaRecord> {
    let now = now_ms();
    let risk_str = enum_to_str(&risk_class)?;
    let select_sql = format!(
        "SELECT {SCHEMA_SELECT_COLS} FROM mcp_tool_schemas WHERE server_id = ?1 AND tool_name = ?2"
    );
    let existing = conn
        .query_row(&select_sql, params![server_id, tool_name], row_to_schema)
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
        let next_desc = description.unwrap_or(prev.description.as_str()).to_owned();
        let next_schema = input_schema_json
            .unwrap_or(prev.input_schema_json.as_str())
            .to_owned();
        conn.execute(
            "UPDATE mcp_tool_schemas
                     SET latest_hash = ?1, risk_class = ?2, quarantined = ?3,
                         quarantine_reason = ?4, description = ?5, input_schema_json = ?6,
                         updated_at = ?7
                     WHERE server_id = ?8 AND tool_name = ?9",
            params![
                schema_hash,
                risk_str,
                i64::from(quarantined),
                reason,
                &next_desc,
                &next_schema,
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
            description: next_desc,
            input_schema_json: next_schema,
            updated_at: now,
        })
    } else {
        let desc = description.unwrap_or("").to_owned();
        let schema_j = input_schema_json.unwrap_or_default().to_owned();
        conn.execute(
            "INSERT INTO mcp_tool_schemas (
                        server_id, tool_name, approved_hash, latest_hash, risk_class,
                        quarantined, quarantine_reason, description, input_schema_json, updated_at
                     ) VALUES (?1, ?2, ?3, ?3, ?4, 0, NULL, ?5, ?6, ?7)",
            params![
                server_id,
                tool_name,
                schema_hash,
                risk_str,
                &desc,
                &schema_j,
                now
            ],
        )?;
        Ok(McpToolSchemaRecord {
            server_id: server_id.to_owned(),
            tool_name: tool_name.to_owned(),
            approved_hash: schema_hash.to_owned(),
            latest_hash: schema_hash.to_owned(),
            risk_class,
            quarantined: false,
            quarantine_reason: None,
            description: desc,
            input_schema_json: schema_j,
            updated_at: now,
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
        description: row.get(7)?,
        input_schema_json: row.get(8)?,
        updated_at: row.get(9)?,
    })
}
