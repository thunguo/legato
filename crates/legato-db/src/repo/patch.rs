use legato_protocol::{
    Patch, PatchApplyStatus, PatchFileSummary, ReviewComment, SnapshotSummary, VerificationStatus,
};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::{enum_to_str, new_id, now_ms, sha256_hex, str_to_enum};
use crate::error::{DbError, DbResult};
use crate::pool::Store;

// A snapshot, patch or recovery checkpoint can outlive all Code Mode references.
const PUT_BLOB: &str = "INSERT INTO blob_store (hash, size_bytes, content, created_at)
                       VALUES (?1, ?2, ?3, ?4)
                       ON CONFLICT(hash) DO UPDATE SET code_only=0 WHERE code_only=1";

impl Store {
    pub fn create_snapshot(
        &self,
        thread_id: &str,
        run_id: Option<&str>,
        kind: &str,
        git_head: Option<&str>,
        tree_manifest_json: &str,
    ) -> DbResult<String> {
        self.with_write(|conn| {
            let id = new_id("snap");
            conn.execute(
                "INSERT INTO snapshots (id, thread_id, run_id, kind, git_head, tree_manifest_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id,
                    thread_id,
                    run_id,
                    kind,
                    git_head,
                    tree_manifest_json,
                    now_ms(),
                ],
            )?;
            Ok(id)
        })
    }

    pub fn get_snapshot_manifest(&self, snapshot_id: &str) -> DbResult<(SnapshotSummary, String)> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT id, thread_id, run_id, kind, git_head, tree_manifest_json, created_at
                 FROM snapshots WHERE id = ?1",
                params![snapshot_id],
                |row| {
                    let manifest: String = row.get(5)?;
                    let file_count = serde_json::from_str::<serde_json::Value>(&manifest)
                        .ok()
                        .and_then(|v| {
                            v.get("files")
                                .and_then(|f| f.as_object())
                                .map(serde_json::Map::len)
                        })
                        .unwrap_or(0);
                    Ok((
                        SnapshotSummary {
                            id: row.get(0)?,
                            thread_id: row.get(1)?,
                            run_id: row.get(2)?,
                            kind: row.get(3)?,
                            git_head: row.get(4)?,
                            file_count,
                            created_at: row.get(6)?,
                        },
                        manifest,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| DbError::NotFound(format!("snapshot {snapshot_id}")))
        })
    }

    pub fn list_snapshots(&self, thread_id: &str) -> DbResult<Vec<SnapshotSummary>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, thread_id, run_id, kind, git_head, tree_manifest_json, created_at
                 FROM snapshots WHERE thread_id = ?1 ORDER BY created_at DESC",
            )?;
            let rows = stmt
                .query_map(params![thread_id], |row| {
                    let manifest: String = row.get(5)?;
                    let file_count = serde_json::from_str::<serde_json::Value>(&manifest)
                        .ok()
                        .and_then(|v| {
                            v.get("files")
                                .and_then(|f| f.as_object())
                                .map(serde_json::Map::len)
                        })
                        .unwrap_or(0);
                    Ok(SnapshotSummary {
                        id: row.get(0)?,
                        thread_id: row.get(1)?,
                        run_id: row.get(2)?,
                        kind: row.get(3)?,
                        git_head: row.get(4)?,
                        file_count,
                        created_at: row.get(6)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    // -----------------------------------------------------------------------
    // Content-Addressed Blobs, Patches & Review Comments
    // -----------------------------------------------------------------------

    /// Store raw bytes in `blob_store` keyed by SHA-256 hex digest (deduplicated).
    pub fn put_blob(&self, bytes: &[u8]) -> DbResult<String> {
        let hash = sha256_hex(bytes);
        self.with_write(|conn| {
            conn.execute(PUT_BLOB, params![hash, bytes.len() as i64, bytes, now_ms()])?;
            Ok(hash)
        })
    }

    /// Store multiple blobs in a single write transaction to avoid per-file fsync amplification
    /// during workspace snapshots.
    pub fn put_blobs_batch(&self, blobs: &[Vec<u8>]) -> DbResult<Vec<String>> {
        if blobs.is_empty() {
            return Ok(Vec::new());
        }
        let hashed: Vec<(String, &[u8])> = blobs
            .iter()
            .map(|b| (sha256_hex(b), b.as_slice()))
            .collect();
        self.with_write(|conn| {
            let now = now_ms();
            crate::tx::tx_immediate(conn, |conn| {
                let mut stmt = conn.prepare_cached(PUT_BLOB)?;
                for (hash, bytes) in &hashed {
                    stmt.execute(params![hash, bytes.len() as i64, bytes, now])?;
                }
                Ok(())
            })?;
            Ok(hashed.into_iter().map(|(h, _)| h).collect())
        })
    }

    pub fn get_blob(&self, hash: &str) -> DbResult<Vec<u8>> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT content FROM blob_store WHERE hash = ?1 AND code_only=0",
                params![hash],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()?
            .ok_or_else(|| DbError::NotFound(format!("blob {hash}")))
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_patch(
        &self,
        run_id: &str,
        node_id: Option<&str>,
        thread_id: &str,
        title: &str,
        summary: &str,
        base_ref: Option<&str>,
        target_branch: Option<&str>,
        worktree_path: Option<&str>,
        diff_text: &str,
        files_changed: &[PatchFileSummary],
    ) -> DbResult<Patch> {
        let diff_blob_hash = self.put_blob(diff_text.as_bytes())?;
        self.with_write(|conn| {
            let now = now_ms();
            let patch = Patch {
                id: new_id("patch"),
                run_id: run_id.to_owned(),
                node_id: node_id.map(str::to_owned),
                thread_id: thread_id.to_owned(),
                title: title.to_owned(),
                summary: summary.to_owned(),
                base_ref: base_ref.map(str::to_owned),
                target_branch: target_branch.map(str::to_owned),
                worktree_path: worktree_path.map(str::to_owned),
                diff_blob_hash,
                files_changed: files_changed.to_vec(),
                verification_status: VerificationStatus::Pending,
                verification_log: None,
                apply_status: PatchApplyStatus::Draft,
                created_at: now,
                updated_at: now,
            };
            let files_json = serde_json::to_string(&patch.files_changed)?;
            conn.execute(
                "INSERT INTO patches (
                    id, run_id, node_id, thread_id, title, summary,
                    base_ref, target_branch, worktree_path, diff_blob_hash,
                    files_changed_json, verification_status, verification_log,
                    apply_status, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, NULL, ?13, ?14, ?15)",
                params![
                    patch.id,
                    patch.run_id,
                    patch.node_id,
                    patch.thread_id,
                    patch.title,
                    patch.summary,
                    patch.base_ref,
                    patch.target_branch,
                    patch.worktree_path,
                    patch.diff_blob_hash,
                    files_json,
                    enum_to_str(&patch.verification_status)?,
                    enum_to_str(&patch.apply_status)?,
                    patch.created_at,
                    patch.updated_at,
                ],
            )?;
            Ok(patch)
        })
    }

    pub fn get_patch(&self, patch_id: &str) -> DbResult<Patch> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT id, run_id, node_id, thread_id, title, summary,
                        base_ref, target_branch, worktree_path, diff_blob_hash,
                        files_changed_json, verification_status, verification_log,
                        apply_status, created_at, updated_at
                 FROM patches WHERE id = ?1",
                params![patch_id],
                map_patch,
            )
            .optional()?
            .ok_or_else(|| DbError::NotFound(format!("patch {patch_id}")))
        })
    }

    pub fn list_patches(&self, thread_id: &str) -> DbResult<Vec<Patch>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, run_id, node_id, thread_id, title, summary,
                        base_ref, target_branch, worktree_path, diff_blob_hash,
                        files_changed_json, verification_status, verification_log,
                        apply_status, created_at, updated_at
                 FROM patches WHERE thread_id = ?1 ORDER BY created_at DESC",
            )?;
            let rows = stmt
                .query_map(params![thread_id], map_patch)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn list_patches_for_run(&self, run_id: &str) -> DbResult<Vec<Patch>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, run_id, node_id, thread_id, title, summary,
                        base_ref, target_branch, worktree_path, diff_blob_hash,
                        files_changed_json, verification_status, verification_log,
                        apply_status, created_at, updated_at
                 FROM patches WHERE run_id = ?1 ORDER BY created_at ASC",
            )?;
            let rows = stmt
                .query_map(params![run_id], map_patch)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn update_patch_verification(
        &self,
        patch_id: &str,
        status: VerificationStatus,
        log: Option<&str>,
    ) -> DbResult<Patch> {
        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE patches
                 SET verification_status = ?1,
                     verification_log = COALESCE(?2, verification_log),
                     updated_at = ?3
                 WHERE id = ?4",
                params![enum_to_str(&status)?, log, now_ms(), patch_id],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("patch {patch_id}")));
            }
            Ok(())
        })?;
        self.get_patch(patch_id)
    }

    pub fn update_patch_apply_status(
        &self,
        patch_id: &str,
        status: PatchApplyStatus,
    ) -> DbResult<Patch> {
        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE patches SET apply_status = ?1, updated_at = ?2 WHERE id = ?3",
                params![enum_to_str(&status)?, now_ms(), patch_id],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("patch {patch_id}")));
            }
            Ok(())
        })?;
        self.get_patch(patch_id)
    }

    pub fn add_review_comment(
        &self,
        patch_id: &str,
        file_path: &str,
        line_number: u32,
        author: &str,
        body: &str,
    ) -> DbResult<ReviewComment> {
        self.with_write(|conn| {
            let comment = ReviewComment {
                id: new_id("rc"),
                patch_id: patch_id.to_owned(),
                file_path: file_path.to_owned(),
                line_number,
                author: author.to_owned(),
                body: body.to_owned(),
                resolved: false,
                created_at: now_ms(),
            };
            conn.execute(
                "INSERT INTO review_comments (id, patch_id, file_path, line_number, author, body, resolved, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)",
                params![
                    comment.id,
                    comment.patch_id,
                    comment.file_path,
                    i64::from(comment.line_number),
                    comment.author,
                    comment.body,
                    comment.created_at,
                ],
            )?;
            Ok(comment)
        })
    }

    pub fn list_review_comments(&self, patch_id: &str) -> DbResult<Vec<ReviewComment>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, patch_id, file_path, line_number, author, body, resolved, created_at
                 FROM review_comments WHERE patch_id = ?1 ORDER BY created_at ASC",
            )?;
            let rows = stmt
                .query_map(params![patch_id], |row| {
                    let line: i64 = row.get(3)?;
                    let resolved: i64 = row.get(6)?;
                    Ok(ReviewComment {
                        id: row.get(0)?,
                        patch_id: row.get(1)?,
                        file_path: row.get(2)?,
                        line_number: u32::try_from(line).unwrap_or(0),
                        author: row.get(4)?,
                        body: row.get(5)?,
                        resolved: resolved != 0,
                        created_at: row.get(7)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    // -----------------------------------------------------------------------
    // Global Attention Bus (`attention_items`, `attention_messages`, `attention_outbox`)
    // -----------------------------------------------------------------------
}

fn map_patch(row: &Row<'_>) -> rusqlite::Result<Patch> {
    let files_json: String = row.get(10)?;
    let verification: String = row.get(11)?;
    let apply_status: String = row.get(13)?;
    let files_changed: Vec<PatchFileSummary> =
        serde_json::from_str(&files_json).map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(
                10,
                rusqlite::types::Type::Text,
                Box::new(err),
            )
        })?;
    Ok(Patch {
        id: row.get(0)?,
        run_id: row.get(1)?,
        node_id: row.get(2)?,
        thread_id: row.get(3)?,
        title: row.get(4)?,
        summary: row.get(5)?,
        base_ref: row.get(6)?,
        target_branch: row.get(7)?,
        worktree_path: row.get(8)?,
        diff_blob_hash: row.get(9)?,
        files_changed,
        verification_status: str_to_enum(&verification)?,
        verification_log: row.get(12)?,
        apply_status: str_to_enum(&apply_status)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}
