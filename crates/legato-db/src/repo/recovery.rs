use legato_protocol::{RunResumeCheckpoint, RunStartParams};
use rusqlite::{OptionalExtension, params};

use crate::codec::now_ms;
use crate::error::{DbError, DbResult};
use crate::pool::Store;

impl Store {
    pub fn save_run_context(&self, id: &str, start: &RunStartParams) -> DbResult<()> {
        // Workflow YAML belongs to workflow_frozen_defs. Only persist resolved options here.
        let mut context = start.clone();
        context.workflow_yaml = None;
        context.prompt.clear();
        context.title_input = None;
        self.with_write(|conn| {
            if conn.execute("UPDATE runs SET resume_context_json=?1 WHERE id=?2 AND status='queued' AND resume_context_json IS NULL", params![serde_json::to_string(&context)?,id])? != 1 {
                return Err(DbError::Conflict("run no longer accepts start options".into()));
            }
            Ok(())
        })
    }

    pub fn run_context(&self, id: &str) -> DbResult<Option<RunStartParams>> {
        self.with_read(|conn| {
            let json: Option<String> = conn.query_row(
                "SELECT resume_context_json FROM runs WHERE id=?1",
                [id],
                |r| r.get(0),
            )?;
            Ok(json.map(|s| serde_json::from_str(&s)).transpose()?)
        })
    }

    pub fn interrupted_run_ids(&self) -> DbResult<Vec<String>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id FROM runs WHERE status='interrupted' ORDER BY created_at, id",
            )?;
            Ok(stmt
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?)
        })
    }

    pub fn retained_execution_paths(&self) -> DbResult<Vec<String>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare("SELECT DISTINCT n.worktree_path FROM run_nodes n JOIN runs r ON n.run_id=r.id
                LEFT JOIN workflow_frozen_defs f ON f.run_id=r.id WHERE n.worktree_path IS NOT NULL AND
                (r.status IN ('interrupted','waiting_approval') OR f.borrowed_for_chat=1)
                UNION
                SELECT json_extract(s.tree_manifest_json,'$.root_path') FROM snapshots s
                JOIN runs r ON s.run_id=r.id LEFT JOIN workflow_frozen_defs f ON f.run_id=r.id
                WHERE (r.status IN ('interrupted','waiting_approval') OR f.borrowed_for_chat=1)
                AND s.kind IN ('pre_run','pre_candidate','pre_challenger','pre_dag_branch','pre_fusion')
                AND CASE WHEN json_valid(s.tree_manifest_json) THEN
                    json_type(s.tree_manifest_json,'$.root_path')='text' ELSE 0 END")?;
            Ok(stmt.query_map([], |row| row.get(0))?.collect::<Result<Vec<_>,_>>()?)
        })
    }

    pub fn save_resume_checkpoint(&self, checkpoint: &RunResumeCheckpoint) -> DbResult<bool> {
        self.with_write(|conn| Ok(conn.execute("UPDATE runs SET resume_checkpoint_json=?1
            WHERE id=?2 AND status='interrupted' AND run_epoch=?3 AND resume_checkpoint_json IS NULL",
            params![serde_json::to_string(checkpoint)?,checkpoint.run_id,checkpoint.run_epoch])? == 1))
    }

    pub fn resume_checkpoint(&self, id: &str) -> DbResult<Option<RunResumeCheckpoint>> {
        self.with_read(|conn| {
            let json: Option<String> = conn.query_row(
                "SELECT resume_checkpoint_json FROM runs WHERE id=?1",
                [id],
                |r| r.get(0),
            )?;
            Ok(json.map(|s| serde_json::from_str(&s)).transpose()?)
        })
    }

    pub fn interruption_notice_id(&self, id: &str, epoch: i64) -> DbResult<Option<String>> {
        self.with_read(|conn| Ok(conn.query_row("SELECT id FROM attention_items WHERE run_id=?1 AND kind='run_interrupted' AND resolver_ref=?2 LIMIT 1",params![id,epoch.to_string()],|r|r.get(0)).optional()?))
    }

    /// All-or-nothing claim. An approval click, a concurrent thread start or a stale
    /// checkpoint cannot leave half-reset attempts or steal another run's owner.
    pub fn claim_interrupted_run(
        &self,
        id: &str,
        epoch: i64,
        fingerprint: Option<&str>,
    ) -> DbResult<()> {
        self.with_write_tx(|conn| {
            let now=now_ms();
            if conn.execute("UPDATE runs SET status='queued', run_epoch=run_epoch+1, updated_at=?1,
                 error_code=NULL, error_detail=NULL, finished_at=NULL
                 WHERE id=?2 AND status='interrupted' AND run_epoch=?3 AND resume_checkpoint_json IS NOT NULL
                 AND (shape!='dag' OR EXISTS (SELECT 1 FROM workflow_frozen_defs f WHERE f.run_id=runs.id
                         AND f.borrowed_for_chat=0 AND f.frozen_fingerprint=?4))",params![now,id,epoch,fingerprint])? != 1 {
                return Err(DbError::Conflict("checkpoint already claimed, changed or borrowed for chat".into()));
            }
            if conn.execute("UPDATE threads SET active_run_id=?1,active_run_epoch=active_run_epoch+1,updated_at=?2
                WHERE id=(SELECT thread_id FROM runs WHERE id=?1) AND active_run_id IS NULL",params![id,now])? != 1 {
                return Err(DbError::Conflict("thread already has an active run".into()));
            }
            super::ledger::sync_run_ledger(conn, &super::run::read_run(conn, id)?)?;
            conn.execute("UPDATE run_nodes SET status='pending',attempt_epoch=attempt_epoch+1,started_at=NULL,finished_at=NULL,exit_code=NULL,error_code=NULL
                WHERE run_id=?1 AND status='interrupted'", [id])?;
            conn.execute("UPDATE attention_items SET status='read',version=version+1,read_at=?1,updated_at=?1
                WHERE run_id=?2 AND kind='run_interrupted' AND status='unread'",params![now,id])?;
            Ok(())
        })
    }
}

impl Store {
    /// Ordered so the most recent per-slot baseline wins if a retry reused its directory.
    pub fn execution_manifests(&self, id: &str) -> DbResult<Vec<(String, String)>> {
        self.with_read(|conn| {
            let mut stmt=conn.prepare("SELECT id,tree_manifest_json FROM snapshots WHERE run_id=?1 AND kind IN ('pre_run','pre_candidate','pre_challenger','pre_dag_branch','pre_fusion') ORDER BY rowid")?;
            Ok(stmt.query_map([id], |row| Ok((row.get(0)?,row.get(1)?)))?.collect::<Result<Vec<_>,_>>()?)
        })
    }
}
