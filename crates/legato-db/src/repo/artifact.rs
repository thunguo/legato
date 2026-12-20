use legato_protocol::{NodeArtifact, NodeVerdict};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{enum_to_str, new_id, now_ms, str_to_enum};
use crate::error::{DbError, DbResult};
use crate::pool::Store;

impl Store {
    #[allow(clippy::too_many_arguments)]
    pub fn create_node_artifact(
        &self,
        run_id: &str,
        node_id: &str,
        node_key: &str,
        attempt: u32,
        verdict: NodeVerdict,
        summary_md: &str,
        patch_id: Option<&str>,
        worktree_commit_sha: Option<&str>,
        changed_files: &[String],
        stdout_tail: &str,
        stderr_tail: &str,
        exit_code: Option<i32>,
        structured_json: Option<&str>,
    ) -> DbResult<NodeArtifact> {
        let now = now_ms();
        let artifact = NodeArtifact {
            id: new_id("art"),
            run_id: run_id.to_owned(),
            node_id: node_id.to_owned(),
            node_key: node_key.to_owned(),
            attempt,
            verdict,
            summary_md: summary_md.to_owned(),
            patch_id: patch_id.map(str::to_owned),
            worktree_commit_sha: worktree_commit_sha.map(str::to_owned),
            changed_files: changed_files.to_vec(),
            stdout_tail: stdout_tail.to_owned(),
            stderr_tail: stderr_tail.to_owned(),
            exit_code,
            structured_json: structured_json.map(str::to_owned),
            created_at: now,
        };
        let files_json = serde_json::to_string(&artifact.changed_files)?;
        self.with_write(|conn| {
            conn.execute(
                "INSERT INTO node_artifacts (
                    id, run_id, node_id, node_key, attempt, verdict, summary_md,
                    patch_id, worktree_commit_sha, changed_files_json,
                    stdout_tail, stderr_tail, exit_code, structured_json, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    artifact.id,
                    artifact.run_id,
                    artifact.node_id,
                    artifact.node_key,
                    i64::from(artifact.attempt),
                    enum_to_str(&artifact.verdict)?,
                    artifact.summary_md,
                    artifact.patch_id,
                    artifact.worktree_commit_sha,
                    files_json,
                    artifact.stdout_tail,
                    artifact.stderr_tail,
                    artifact.exit_code,
                    artifact.structured_json,
                    artifact.created_at,
                ],
            )?;
            Ok(artifact)
        })
    }

    pub fn get_node_artifact(&self, artifact_id: &str) -> DbResult<NodeArtifact> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT id, run_id, node_id, node_key, attempt, verdict, summary_md,
                        patch_id, worktree_commit_sha, changed_files_json,
                        stdout_tail, stderr_tail, exit_code, structured_json, created_at
                 FROM node_artifacts WHERE id = ?1",
                params![artifact_id],
                map_node_artifact,
            )
            .optional()?
            .ok_or_else(|| DbError::NotFound(format!("node_artifact {artifact_id}")))
        })
    }

    pub fn list_node_artifacts_for_run(&self, run_id: &str) -> DbResult<Vec<NodeArtifact>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, run_id, node_id, node_key, attempt, verdict, summary_md,
                        patch_id, worktree_commit_sha, changed_files_json,
                        stdout_tail, stderr_tail, exit_code, structured_json, created_at
                 FROM node_artifacts
                 WHERE run_id = ?1
                 ORDER BY created_at ASC, attempt ASC",
            )?;
            let rows = stmt
                .query_map(params![run_id], map_node_artifact)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn list_node_artifacts_for_thread(&self, thread_id: &str) -> DbResult<Vec<NodeArtifact>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT a.id, a.run_id, a.node_id, a.node_key, a.attempt, a.verdict, a.summary_md,
                        a.patch_id, a.worktree_commit_sha, a.changed_files_json,
                        a.stdout_tail, a.stderr_tail, a.exit_code, a.structured_json, a.created_at
                 FROM node_artifacts a
                 JOIN runs r ON r.id = a.run_id
                 WHERE r.thread_id = ?1
                 ORDER BY a.created_at ASC",
            )?;
            let rows = stmt
                .query_map(params![thread_id], map_node_artifact)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn latest_node_artifact_by_key(
        &self,
        run_id: &str,
        node_key: &str,
    ) -> DbResult<Option<NodeArtifact>> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT id, run_id, node_id, node_key, attempt, verdict, summary_md,
                        patch_id, worktree_commit_sha, changed_files_json,
                        stdout_tail, stderr_tail, exit_code, structured_json, created_at
                 FROM node_artifacts
                 WHERE run_id = ?1 AND node_key = ?2
                 ORDER BY attempt DESC, created_at DESC
                 LIMIT 1",
                params![run_id, node_key],
                map_node_artifact,
            )
            .optional()
            .map_err(Into::into)
        })
    }
}

fn map_node_artifact(row: &Row<'_>) -> rusqlite::Result<NodeArtifact> {
    let attempt_i64: i64 = row.get(4)?;
    let verdict_str: String = row.get(5)?;
    let files_json: String = row.get(9)?;
    let changed_files: Vec<String> = serde_json::from_str(&files_json).unwrap_or_default();

    Ok(NodeArtifact {
        id: row.get(0)?,
        run_id: row.get(1)?,
        node_id: row.get(2)?,
        node_key: row.get(3)?,
        attempt: u32::try_from(attempt_i64).unwrap_or(1),
        verdict: str_to_enum(&verdict_str)?,
        summary_md: row.get(6)?,
        patch_id: row.get(7)?,
        worktree_commit_sha: row.get(8)?,
        changed_files,
        stdout_tail: row.get(10)?,
        stderr_tail: row.get(11)?,
        exit_code: row.get(12)?,
        structured_json: row.get(13)?,
        created_at: row.get(14)?,
    })
}
