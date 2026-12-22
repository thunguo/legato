use legato_protocol::{McpApprovalPolicy, McpAuditLogEntry};
use rusqlite::params;

use crate::codec::{enum_to_str, new_id, now_ms, str_to_enum};
use crate::error::DbResult;
use crate::pool::Store;

/// Structured input for recording one MCP tool invocation audit entry.
#[derive(Debug, Clone)]
pub struct NewMcpAuditLog<'a> {
    pub server_id: &'a str,
    pub server_name: &'a str,
    pub tool_name: &'a str,
    pub namespaced_name: &'a str,
    pub workspace_id: Option<&'a str>,
    pub thread_id: Option<&'a str>,
    pub run_id: Option<&'a str>,
    pub node_id: Option<&'a str>,
    pub agent_id: Option<&'a str>,
    pub approval_policy: McpApprovalPolicy,
    pub approval_outcome: &'a str,
    pub attention_item_id: Option<&'a str>,
    pub arguments_json: &'a str,
    pub idempotency_key: Option<&'a str>,
    pub is_error: bool,
    pub error_message: Option<&'a str>,
    pub duration_ms: u64,
}

impl Store {
    pub fn insert_mcp_audit_log(&self, entry: NewMcpAuditLog<'_>) -> DbResult<McpAuditLogEntry> {
        self.with_write(|conn| insert_audit(conn, entry))
    }

    pub fn insert_code_call_audit(
        &self,
        entry: NewMcpAuditLog<'_>,
        execution: &str,
        ordinal: u32,
        args_hash: &str,
        schema_hash: &str,
    ) -> DbResult<McpAuditLogEntry> {
        self.with_write_tx(|conn| {
            let audit = insert_audit(conn, entry)?;
            super::code_execution::link_call(
                conn,
                execution,
                ordinal,
                &audit.id,
                args_hash,
                schema_hash,
            )?;
            Ok(audit)
        })
    }

    pub fn list_mcp_audit_logs(
        &self,
        server_id: Option<&str>,
        workspace_id: Option<&str>,
        run_id: Option<&str>,
        limit: u32,
    ) -> DbResult<Vec<McpAuditLogEntry>> {
        self.with_read(|conn| {
            let cap = i64::from(limit.clamp(1, 500));
            let mut stmt = conn.prepare(
                "SELECT id, server_id, server_name, tool_name, namespaced_name,
                        workspace_id, thread_id, run_id, node_id, agent_id,
                        approval_policy, approval_outcome, attention_item_id,
                        arguments_json, is_error, error_message, duration_ms, created_at, idempotency_key
                 FROM mcp_audit_logs
                 WHERE (?1 IS NULL OR server_id = ?1)
                   AND (?2 IS NULL OR workspace_id = ?2)
                   AND (?3 IS NULL OR run_id = ?3)
                 ORDER BY created_at DESC
                 LIMIT ?4",
            )?;
            let rows = stmt
                .query_map(params![server_id, workspace_id, run_id, cap], |row| {
                    let policy_raw: String = row.get(10)?;
                    let is_err: i64 = row.get(14)?;
                    let dur: i64 = row.get(16)?;
                    Ok(McpAuditLogEntry {
                        id: row.get(0)?,
                        server_id: row.get(1)?,
                        server_name: row.get(2)?,
                        tool_name: row.get(3)?,
                        namespaced_name: row.get(4)?,
                        workspace_id: row.get(5)?,
                        thread_id: row.get(6)?,
                        run_id: row.get(7)?,
                        node_id: row.get(8)?,
                        agent_id: row.get(9)?,
                        approval_policy: str_to_enum(&policy_raw)?,
                        approval_outcome: row.get(11)?,
                        attention_item_id: row.get(12)?,
                        arguments_json: row.get(13)?,
                        is_error: is_err != 0,
                        error_message: row.get(15)?,
                        duration_ms: u64::try_from(dur.max(0)).unwrap_or(0),
                        created_at: row.get(17)?,
                        idempotency_key: row.get(18)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }
}

fn insert_audit(
    conn: &rusqlite::Connection,
    entry: NewMcpAuditLog<'_>,
) -> DbResult<McpAuditLogEntry> {
    let NewMcpAuditLog {
        server_id,
        server_name,
        tool_name,
        namespaced_name,
        workspace_id,
        thread_id,
        run_id,
        node_id,
        agent_id,
        approval_policy,
        approval_outcome,
        attention_item_id,
        arguments_json,
        idempotency_key,
        is_error,
        error_message,
        duration_ms,
    } = entry;
    let id = new_id("mcpa");
    let created_at = now_ms();
    let policy_str = enum_to_str(&approval_policy)?;
    conn.execute(
                "INSERT INTO mcp_audit_logs (
                    id, server_id, server_name, tool_name, namespaced_name,
                    workspace_id, thread_id, run_id, node_id, agent_id,
                    approval_policy, approval_outcome, attention_item_id,
                    arguments_json, is_error, error_message, duration_ms, created_at, idempotency_key
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
                params![
                    id,
                    server_id,
                    server_name,
                    tool_name,
                    namespaced_name,
                    workspace_id,
                    thread_id,
                    run_id,
                    node_id,
                    agent_id,
                    policy_str,
                    approval_outcome,
                    attention_item_id,
                    arguments_json,
                    i64::from(is_error),
                    error_message,
                    i64::try_from(duration_ms).unwrap_or(i64::MAX),
                    created_at,
                    idempotency_key
                ],
            )?;
    Ok(McpAuditLogEntry {
        id,
        server_id: server_id.to_owned(),
        server_name: server_name.to_owned(),
        tool_name: tool_name.to_owned(),
        namespaced_name: namespaced_name.to_owned(),
        workspace_id: workspace_id.map(str::to_owned),
        thread_id: thread_id.map(str::to_owned),
        run_id: run_id.map(str::to_owned),
        node_id: node_id.map(str::to_owned),
        agent_id: agent_id.map(str::to_owned),
        approval_policy,
        approval_outcome: approval_outcome.to_owned(),
        attention_item_id: attention_item_id.map(str::to_owned),
        arguments_json: arguments_json.to_owned(),
        idempotency_key: idempotency_key.map(str::to_owned),
        is_error,
        error_message: error_message.map(str::to_owned),
        duration_ms,
        created_at,
    })
}
