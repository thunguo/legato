use rusqlite::{OptionalExtension, params};

use crate::codec::{new_id, now_ms, sha256_hex};
use crate::{DbError, DbResult, Store};

const ARTIFACT_BYTES: usize = 4 * 1024 * 1024;
const EXECUTION_BYTES: i64 = 16 * 1024 * 1024;
const WORKSPACE_BYTES: i64 = 128 * 1024 * 1024;
// Bound metadata even for empty results: 16 upstream calls plus the final value.
const EXECUTION_ARTIFACTS: i64 = 17;
const TTL_MS: i64 = 24 * 60 * 60 * 1000;

/// Host-provided request identity and audit scope. Repeated source text can
/// legitimately have different request identities.
#[derive(Debug, Clone, Copy)]
pub struct NewCodeExecution<'a> {
    pub id: &'a str,
    pub request_hash: &'a str,
    pub workspace_id: &'a str,
    pub thread_id: &'a str,
    pub run_id: &'a str,
    pub node_id: &'a str,
    pub attempt_epoch: i64,
    pub script_hash: &'a str,
}

impl Store {
    /// Admit once, checking the attempt and reserving the request atomically.
    pub fn begin_code_execution(&self, entry: &NewCodeExecution<'_>) -> DbResult<()> {
        if [entry.id, entry.request_hash, entry.script_hash]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            return Err(DbError::Invalid("missing code execution identity".into()));
        }
        self.with_write(|conn| {
            let inserted = conn.execute(
                "INSERT INTO code_executions (id, request_hash, workspace_id, thread_id,
                     run_id, node_id, attempt_epoch, script_hash, started_at)
                 SELECT ?1, ?2, workspace_id, thread_id, run_id, node_id, attempt_epoch, ?8, ?9
                 FROM code_attempts WHERE workspace_id=?3 AND thread_id=?4 AND run_id=?5
                     AND node_id=?6 AND attempt_epoch=?7 AND active
                 ON CONFLICT DO NOTHING",
                params![
                    entry.id,
                    entry.request_hash,
                    entry.workspace_id,
                    entry.thread_id,
                    entry.run_id,
                    entry.node_id,
                    entry.attempt_epoch,
                    entry.script_hash,
                    now_ms()
                ],
            )?;
            if inserted != 1 {
                return Err(DbError::Conflict(
                    "duplicate code request or stale attempt".into(),
                ));
            }
            Ok(())
        })
    }

    /// Cancellation and failover may already have fenced the node. Still allow
    /// the host to close the original audit exactly once.
    pub fn finish_code_execution(
        &self,
        id: &str,
        status: &str,
        calls: u32,
        bytes: u64,
        truncated: bool,
    ) -> DbResult<()> {
        if status.is_empty()
            || status.len() > 64
            || status.eq_ignore_ascii_case("running")
            || !status
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(DbError::Invalid("invalid code execution outcome".into()));
        }
        let bytes = i64::try_from(bytes)
            .map_err(|_| DbError::Invalid("code execution byte count overflow".into()))?;
        self.with_write(|conn| {
            let updated = conn.execute(
                "UPDATE code_executions SET status=?2, calls=?3, bytes=?4, truncated=?5, finished_at=?6
                 WHERE id=?1 AND status='running'",
                params![id, status, calls, bytes, truncated, now_ms()],
            )?;
            if updated != 1 {
                return Err(DbError::Conflict("code execution is not running".into()));
            }
            Ok(())
        })
    }

    /// An MCP audit can belong to only one execution and one call position.
    #[cfg(test)]
    fn link_code_call(
        &self,
        execution_id: &str,
        ordinal: u32,
        audit_id: &str,
        args_hash: &str,
        schema_hash: &str,
    ) -> DbResult<()> {
        self.with_write(|conn| {
            link_call(
                conn,
                execution_id,
                ordinal,
                audit_id,
                args_hash,
                schema_hash,
            )
        })
    }

    /// Only pass content approved for retention. Charge each reference its full
    /// logical size, even if a different execution already stored the bytes.
    pub fn put_code_artifact(&self, execution_id: &str, content: &[u8]) -> DbResult<String> {
        if content.len() > ARTIFACT_BYTES {
            return Err(DbError::Invalid(
                "code artifact exceeds 4 MiB, narrow or page the query".into(),
            ));
        }
        let size = content.len() as i64;
        let hash = sha256_hex(content);
        self.with_write_tx(|conn| {
            let (workspace, node): (String, String) = conn
                .query_row(
                    "SELECT workspace_id, node_id FROM code_executions e JOIN code_attempts
                     USING(workspace_id, thread_id, run_id, node_id, attempt_epoch)
                     WHERE e.id=?1 AND e.status='running' AND active",
                    [execution_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?
                .ok_or_else(|| DbError::Conflict("inactive code execution".into()))?;
            let now = now_ms();
            conn.execute("DELETE FROM code_artifacts WHERE expires_at<=?1", [now])?;
            let (count, execution_used, workspace_used): (i64, i64, i64) = conn.query_row(
                "SELECT COUNT(*) FILTER (WHERE execution_id=?1),
                        COALESCE(SUM(size_bytes) FILTER (WHERE execution_id=?1), 0),
                        COALESCE(SUM(size_bytes), 0) FROM code_artifacts WHERE workspace_id=?2",
                params![execution_id, workspace],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            if count >= EXECUTION_ARTIFACTS
                || execution_used > EXECUTION_BYTES - size
                || workspace_used > WORKSPACE_BYTES - size
            {
                return Err(DbError::Invalid(
                    "code artifact quota exceeded, narrow or page the query".into(),
                ));
            }
            conn.execute(
                "INSERT INTO blob_store(hash, size_bytes, content, created_at, code_only)
                 VALUES (?1, ?2, ?3, ?4, 1) ON CONFLICT(hash) DO NOTHING",
                params![hash, size, content, now],
            )?;
            let id = new_id("cart");
            conn.execute(
                "INSERT INTO code_artifacts(id, execution_id, workspace_id, node_id, blob_hash,
                     size_bytes, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    id,
                    execution_id,
                    workspace,
                    node,
                    hash,
                    size,
                    now,
                    now + TTL_MS
                ],
            )?;
            Ok(id)
        })
    }

    /// Read only one JSON page. A partial final codepoint belongs to the next page.
    /// The read receipt is committed before the bytes leave the database.
    pub fn read_code_page(
        &self,
        execution: &str,
        id: &str,
        ordinal: u32,
        offset: usize,
    ) -> DbResult<(String, bool)> {
        if offset >= ARTIFACT_BYTES {
            return Err(DbError::Invalid("invalid page offset".into()));
        }
        self.with_write_tx(|conn|{
            let (data,size):(Vec<u8>,usize)=conn.query_row(
                "SELECT substr(b.content,?4+1,65536),a.size_bytes FROM code_executions e JOIN code_attempts
                 USING(workspace_id,thread_id,run_id,node_id,attempt_epoch)
                 JOIN code_artifacts a ON a.execution_id=e.id AND a.workspace_id=e.workspace_id AND a.node_id=e.node_id
                 JOIN blob_store b ON b.hash=a.blob_hash
                 WHERE e.id=?1 AND e.status='running' AND active AND a.id=?2 AND a.expires_at>?3
                   AND length(b.content)=a.size_bytes AND a.size_bytes>?4 AND a.size_bytes<=?5",
                params![execution,id,now_ms(),offset,ARTIFACT_BYTES],|row|Ok((row.get(0)?,row.get(1)?)))
                .optional()?.ok_or_else(||DbError::NotFound("code page".into()))?;
            let text=match std::str::from_utf8(&data){
                Ok(text)=>text,
                Err(e) if e.error_len().is_none() && offset+data.len()<size && e.valid_up_to()>0=>std::str::from_utf8(&data[..e.valid_up_to()]).map_err(|_|DbError::Invalid("invalid page".into()))?,
                Err(_)=>return Err(DbError::Invalid("invalid page boundary".into())),
            };
            conn.execute("INSERT INTO code_artifact_reads(execution_id,ordinal,artifact_id,byte_offset,size_bytes,created_at) VALUES(?1,?2,?3,?4,?5,?6)",params![execution,ordinal,id,offset,text.len(),now_ms()])?;
            Ok((text.to_owned(),offset+text.len()==size))
        })
    }

    /// A finished execution can retain results until expiry. Session removal,
    /// cancellation or a new attempt revokes access even before physical GC.
    pub fn get_code_artifact(&self, execution_id: &str, id: &str) -> DbResult<Vec<u8>> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT b.content FROM code_executions e JOIN code_attempts
                 USING(workspace_id, thread_id, run_id, node_id, attempt_epoch)
                 JOIN code_artifacts a ON a.execution_id=e.id AND a.node_id=e.node_id
                     AND a.workspace_id=e.workspace_id
                 JOIN blob_store b ON b.hash=a.blob_hash
                 WHERE e.id=?1 AND a.id=?2 AND a.expires_at>?3
                     AND e.status NOT IN ('cancelled','interrupted')
                     AND length(b.content)=a.size_bytes AND a.size_bytes<=?4",
                params![execution_id, id, now_ms(), ARTIFACT_BYTES],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| DbError::NotFound("code artifact".into()))
        })
    }
}

#[cfg(test)]
mod tests;

pub(super) fn link_call(
    conn: &rusqlite::Connection,
    execution_id: &str,
    ordinal: u32,
    audit_id: &str,
    args_hash: &str,
    schema_hash: &str,
) -> DbResult<()> {
    let inserted = conn.execute(
        "INSERT INTO code_calls (execution_id, ordinal, audit_id, args_hash, schema_hash)
                 SELECT e.id, ?2, a.id, ?4, ?5 FROM code_executions e
                 JOIN mcp_audit_logs a USING(workspace_id, thread_id, run_id, node_id)
                 WHERE e.id=?1 AND e.status='running' AND a.id=?3 AND a.created_at>=e.started_at
                 ON CONFLICT DO NOTHING",
        params![execution_id, ordinal, audit_id, args_hash, schema_hash],
    )?;
    if inserted != 1 {
        return Err(DbError::Conflict(
            "duplicate or mismatched code call audit".into(),
        ));
    }
    Ok(())
}
