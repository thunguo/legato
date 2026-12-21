use legato_protocol::ContextReceiptDetail;
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{new_id, now_ms};
use crate::error::DbResult;
use crate::pool::Store;

/// Input descriptor for persisting a full auditable context injection receipt.
#[derive(Debug, Clone)]
pub struct NewContextReceipt {
    pub run_id: String,
    pub node_id: Option<String>,
    pub thread_id: String,
    pub agent_id: String,
    pub mode: String,
    pub included_count: usize,
    pub total_count: usize,
    pub truncated_count: usize,
    pub prompt_tokens_est: usize,
    pub injected_markdown: String,
    pub activated_skills: Vec<String>,
    pub prioritized_mcps: Vec<String>,
}

impl Store {
    pub fn save_context_receipt(&self, input: NewContextReceipt) -> DbResult<ContextReceiptDetail> {
        let now = now_ms();
        let id = new_id("crec");
        let skills_json = serde_json::to_string(&input.activated_skills)?;
        let mcps_json = serde_json::to_string(&input.prioritized_mcps)?;
        let included_i = i64::try_from(input.included_count).unwrap_or(0);
        let total_i = i64::try_from(input.total_count).unwrap_or(0);
        let truncated_i = i64::try_from(input.truncated_count).unwrap_or(0);
        let tokens_i = i64::try_from(input.prompt_tokens_est).unwrap_or(0);

        self.with_write(|conn| {
            conn.execute(
                "INSERT INTO context_receipts (
                    id, run_id, node_id, thread_id, agent_id, mode,
                    included_count, total_count, truncated_count, prompt_tokens_est,
                    injected_markdown, activated_skills_json, prioritized_mcps_json, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    id,
                    input.run_id,
                    input.node_id,
                    input.thread_id,
                    input.agent_id,
                    input.mode,
                    included_i,
                    total_i,
                    truncated_i,
                    tokens_i,
                    input.injected_markdown,
                    skills_json,
                    mcps_json,
                    now,
                ],
            )?;
            Ok(ContextReceiptDetail {
                id,
                run_id: input.run_id,
                node_id: input.node_id,
                thread_id: input.thread_id,
                agent_id: input.agent_id,
                mode: input.mode,
                included_count: input.included_count,
                total_count: input.total_count,
                truncated_count: input.truncated_count,
                prompt_tokens_est: input.prompt_tokens_est,
                injected_markdown: input.injected_markdown,
                activated_skills: input.activated_skills,
                prioritized_mcps: input.prioritized_mcps,
                created_at: now,
            })
        })
    }

    pub fn get_latest_context_receipt(
        &self,
        thread_id: &str,
        run_id: Option<&str>,
    ) -> DbResult<Option<ContextReceiptDetail>> {
        self.with_read(|conn| {
            if let Some(rid) = run_id {
                conn.query_row(
                    "SELECT id, run_id, node_id, thread_id, agent_id, mode,
                            included_count, total_count, truncated_count, prompt_tokens_est,
                            injected_markdown, activated_skills_json, prioritized_mcps_json, created_at
                     FROM context_receipts
                     WHERE thread_id = ?1 AND run_id = ?2
                     ORDER BY created_at DESC, rowid DESC
                     LIMIT 1",
                    params![thread_id, rid],
                    map_context_receipt,
                )
                .optional()
                .map_err(Into::into)
            } else {
                conn.query_row(
                    "SELECT id, run_id, node_id, thread_id, agent_id, mode,
                            included_count, total_count, truncated_count, prompt_tokens_est,
                            injected_markdown, activated_skills_json, prioritized_mcps_json, created_at
                     FROM context_receipts
                     WHERE thread_id = ?1
                     ORDER BY created_at DESC, rowid DESC
                     LIMIT 1",
                    params![thread_id],
                    map_context_receipt,
                )
                .optional()
                .map_err(Into::into)
            }
        })
    }
}

fn map_context_receipt(row: &Row<'_>) -> rusqlite::Result<ContextReceiptDetail> {
    let skills_json: String = row.get(11)?;
    let mcps_json: String = row.get(12)?;
    Ok(ContextReceiptDetail {
        id: row.get(0)?,
        run_id: row.get(1)?,
        node_id: row.get(2)?,
        thread_id: row.get(3)?,
        agent_id: row.get(4)?,
        mode: row.get(5)?,
        included_count: usize::try_from(row.get::<_, i64>(6)?).unwrap_or(0),
        total_count: usize::try_from(row.get::<_, i64>(7)?).unwrap_or(0),
        truncated_count: usize::try_from(row.get::<_, i64>(8)?).unwrap_or(0),
        prompt_tokens_est: usize::try_from(row.get::<_, i64>(9)?).unwrap_or(0),
        injected_markdown: row.get(10)?,
        activated_skills: serde_json::from_str(&skills_json).unwrap_or_default(),
        prioritized_mcps: serde_json::from_str(&mcps_json).unwrap_or_default(),
        created_at: row.get(13)?,
    })
}
