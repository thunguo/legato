use legato_protocol::{
    ClaudeNativeMemoryMode, MemoryAutoMode, MemoryAutoSettings, MemoryCategory,
    MemoryFreshnessState, MemoryItem, MemoryKind, MemoryListParams, MemoryScope, MemorySource,
    MemoryState, MemoryStorage, MemoryUpsertParams,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::codec::{enum_to_str, new_id, now_ms, str_to_enum};
use crate::error::{DbError, DbResult};
use crate::pool::Store;

const MEMORY_SELECT_COLS: &str = "id, scope, workspace_id, kind, storage, state,
        content_md, source_json, category, path_globs_json, anchor_files_json,
        freshness_state, auto_mode, confidence, supersedes_memory_id, tags_text,
        last_used_at, use_count, rev, created_at, updated_at";

impl Store {
    pub fn current_memory_rev(&self) -> DbResult<i64> {
        self.with_read(|conn| {
            let seq: i64 = conn.query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM memory_revisions",
                [],
                |row| row.get(0),
            )?;
            Ok(seq)
        })
    }

    pub fn get_memory_item(&self, id: &str) -> DbResult<MemoryItem> {
        self.with_read(|conn| get_memory_item_conn(conn, id))
    }

    pub fn list_memory_items(&self, p: &MemoryListParams) -> DbResult<Vec<MemoryItem>> {
        self.with_read(|conn| {
            let scope_str = p.scope.map(|s| enum_to_str(&s)).transpose()?;
            let kind_str = p.kind.map(|k| enum_to_str(&k)).transpose()?;
            let state_str = p.state.map(|s| enum_to_str(&s)).transpose()?;
            let ws_id = p
                .workspace_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());

            let sql = format!(
                "SELECT {MEMORY_SELECT_COLS}
                 FROM memory_items
                 WHERE (?1 IS NULL OR scope = ?1)
                   AND (?2 IS NULL OR (scope = 'personal' AND ?1 IS NULL) OR workspace_id = ?2)
                   AND (?3 IS NULL OR kind = ?3)
                   AND (
                        (?4 IS NOT NULL AND state = ?4)
                        OR (?4 IS NULL AND state != 'archived')
                   )
                 ORDER BY
                   CASE state WHEN 'suggested' THEN 0 ELSE 1 END ASC,
                   CASE kind WHEN 'rule' THEN 0 ELSE 1 END ASC,
                   updated_at DESC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let mut items = stmt
                .query_map(
                    params![scope_str, ws_id, kind_str, state_str],
                    map_memory_item,
                )?
                .collect::<Result<Vec<_>, _>>()?;

            // If searching by query, keep items matching either FTS5 (content + bilingual tags) or substring.
            if let Some(q) = p.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let fts_ids = search_memory_fts_ids(conn, q);
                let q_lower = q.to_lowercase();
                items.retain(|item| {
                    fts_ids.contains_key(&item.id)
                        || item.content_md.to_lowercase().contains(&q_lower)
                        || item.tags.iter().any(|t| t.to_lowercase().contains(&q_lower))
                });
                items.sort_by(|a, b| {
                    let sa = fts_ids.get(&a.id).copied().unwrap_or(0.0);
                    let sb = fts_ids.get(&b.id).copied().unwrap_or(0.0);
                    sb.partial_cmp(&sa)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| b.updated_at.cmp(&a.updated_at))
                });
            }
            Ok(items)
        })
    }

    pub fn upsert_memory_item(
        &self,
        p: &MemoryUpsertParams,
        changed_by: &str,
    ) -> DbResult<MemoryItem> {
        let content = p.content_md.trim();
        if content.is_empty() {
            return Err(DbError::Invalid("memory content cannot be empty".into()));
        }
        let (workspace_id, storage) = match p.scope {
            MemoryScope::Personal => (None, MemoryStorage::Local),
            MemoryScope::Workspace => {
                let ws = p
                    .workspace_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        DbError::Invalid("workspace_id is required when scope is workspace".into())
                    })?
                    .to_owned();
                let requested_storage = p.storage.unwrap_or(MemoryStorage::Local);
                let storage = if p.kind == MemoryKind::Rule {
                    requested_storage
                } else {
                    MemoryStorage::Local
                };
                (Some(ws), storage)
            }
        };

        self.with_write(|conn| {
            let now = now_ms();
            let scope_str = enum_to_str(&p.scope)?;
            let kind_str = enum_to_str(&p.kind)?;
            let storage_str = enum_to_str(&storage)?;
            let default_cat = if p.kind == MemoryKind::Rule {
                MemoryCategory::Rule
            } else {
                MemoryCategory::General
            };

            crate::tx::tx_immediate(conn, |conn| {
                if let Some(existing_id) = p.id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                    && let Ok(existing) = get_memory_item_conn(conn, existing_id)
                {
                    let next_rev = existing.rev + 1;
                    let category = p.category.unwrap_or(existing.category);
                    let path_globs = p.path_globs.as_ref().unwrap_or(&existing.path_globs);
                    let anchor_files = p.anchor_files.as_ref().unwrap_or(&existing.anchor_files);
                    let auto_mode = p.auto_mode.unwrap_or(existing.auto_mode);
                    let confidence = p.confidence.or(existing.confidence);
                    let supersedes = p
                        .supersedes_memory_id
                        .as_deref()
                        .or(existing.supersedes_memory_id.as_deref());
                    let tags = p.tags.as_ref().unwrap_or(&existing.tags);
                    let tags_text = tags.join(" ");
                    let globs_json = serde_json::to_string(path_globs)?;
                    let anchors_json = serde_json::to_string(anchor_files)?;
                    conn.execute(
                        "UPDATE memory_items
                         SET scope = ?1,
                             workspace_id = ?2,
                             kind = ?3,
                             storage = ?4,
                             state = 'active',
                             content_md = ?5,
                             category = ?6,
                             path_globs_json = ?7,
                             anchor_files_json = ?8,
                             auto_mode = ?9,
                             confidence = ?10,
                             supersedes_memory_id = ?11,
                             tags_text = ?12,
                             freshness_state = 'fresh',
                             rev = ?13,
                             updated_at = ?14
                         WHERE id = ?15",
                        params![
                            scope_str,
                            workspace_id,
                            kind_str,
                            storage_str,
                            content,
                            enum_to_str(&category)?,
                            globs_json,
                            anchors_json,
                            enum_to_str(&auto_mode)?,
                            confidence,
                            supersedes,
                            tags_text,
                            i64::from(next_rev),
                            now,
                            existing_id,
                        ],
                    )?;
                    conn.execute(
                        "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                         VALUES (?1, ?2, ?3, 'active', ?4, ?5)",
                        params![existing_id, i64::from(next_rev), content, changed_by, now],
                    )?;
                    return get_memory_item_conn(conn, existing_id);
                }

                let id = p
                    .id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| new_id("mem"));
                let source = p.source.clone().unwrap_or(MemorySource::Manual);
                let source_json = serde_json::to_string(&source)?;
                let category = p.category.unwrap_or(default_cat);
                let globs_json = serde_json::to_string(p.path_globs.as_deref().unwrap_or(&[]))?;
                let anchors_json =
                    serde_json::to_string(p.anchor_files.as_deref().unwrap_or(&[]))?;
                let auto_mode = p.auto_mode.unwrap_or(MemoryAutoMode::Manual);
                let tags_text = p
                    .tags
                    .as_ref()
                    .map(|t| t.join(" "))
                    .unwrap_or_default();
                let initial_state = if auto_mode == MemoryAutoMode::PendingConfirm {
                    "suggested"
                } else {
                    "active"
                };
                conn.execute(
                    "INSERT INTO memory_items (
                        id, scope, workspace_id, kind, storage, state,
                        content_md, source_json, category, path_globs_json, anchor_files_json,
                        freshness_state, auto_mode, confidence, supersedes_memory_id, tags_text,
                        last_used_at, use_count, rev, created_at, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'fresh', ?12, ?13, ?14, ?15, NULL, 0, 1, ?16, ?16)",
                    params![
                        id,
                        scope_str,
                        workspace_id,
                        kind_str,
                        storage_str,
                        initial_state,
                        content,
                        source_json,
                        enum_to_str(&category)?,
                        globs_json,
                        anchors_json,
                        enum_to_str(&auto_mode)?,
                        p.confidence,
                        p.supersedes_memory_id,
                        tags_text,
                        now,
                    ],
                )?;
                conn.execute(
                    "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                     VALUES (?1, 1, ?2, ?3, ?4, ?5)",
                    params![id, content, initial_state, changed_by, now],
                )?;
                get_memory_item_conn(conn, &id)
            })
        })
    }

    /// Soft-delete a memory item (archives it & records a revision so `undo_memory_item` can restore it).
    pub fn delete_memory_item(&self, id: &str, changed_by: &str) -> DbResult<Option<MemoryItem>> {
        self.with_write(|conn| {
            let existing = match get_memory_item_conn(conn, id) {
                Ok(item) => item,
                Err(DbError::NotFound(_)) => return Ok(None),
                Err(err) => return Err(err),
            };
            let next_rev = existing.rev + 1;
            let now = now_ms();
            crate::tx::tx_immediate(conn, |conn| {
                conn.execute(
                    "UPDATE memory_items
                     SET state = 'archived', rev = ?1, updated_at = ?2
                     WHERE id = ?3",
                    params![i64::from(next_rev), now, id],
                )?;
                conn.execute(
                    "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                     VALUES (?1, ?2, ?3, 'archived', ?4, ?5)",
                    params![id, i64::from(next_rev), existing.content_md, changed_by, now],
                )?;
                get_memory_item_conn(conn, id)
            })
            .map(Some)
        })
    }

    /// Strict workspace-isolated active rules for prompt injection (§4.3).
    /// NEVER returns `Suggested` or `Archived`, and NEVER leaks rules from other workspaces.
    pub fn list_active_rules_for_workspace(
        &self,
        workspace_id: &str,
        excluded_ids: &[String],
    ) -> DbResult<Vec<MemoryItem>> {
        self.with_read(|conn| {
            let sql = format!(
                "SELECT {MEMORY_SELECT_COLS}
                 FROM memory_items
                 WHERE state = 'active'
                   AND kind = 'rule'
                   AND freshness_state != 'decayed_archived'
                   AND (scope = 'personal' OR (scope = 'workspace' AND workspace_id = ?1))
                 ORDER BY
                   CASE scope WHEN 'personal' THEN 0 ELSE 1 END ASC,
                   created_at ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let mut items = stmt
                .query_map(params![workspace_id], map_memory_item)?
                .collect::<Result<Vec<_>, _>>()?;
            if !excluded_ids.is_empty() {
                items.retain(|i| !excluded_ids.iter().any(|e| e == &i.id));
            }
            Ok(items)
        })
    }

    /// Return all personal or workspace-scoped items that changed after `since_seq` (excluding `Suggested`),
    /// for compact HotResume delta injection (§4.3, fixes B5).
    pub fn list_memory_changes_since(
        &self,
        workspace_id: &str,
        since_seq: i64,
    ) -> DbResult<Vec<(MemoryItem, String)>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT m.id, m.scope, m.workspace_id, m.kind, m.storage, m.state,
                        m.content_md, m.source_json, m.category, m.path_globs_json,
                        m.anchor_files_json, m.freshness_state, m.auto_mode, m.confidence,
                        m.supersedes_memory_id, m.tags_text,
                        m.last_used_at, m.use_count, m.rev, m.created_at, m.updated_at,
                        MAX(r.seq) AS max_seq
                 FROM memory_items m
                 JOIN memory_revisions r ON r.memory_id = m.id
                 WHERE r.seq > ?1
                   AND r.changed_by != 'agent_suggested'
                   AND m.state != 'suggested'
                   AND (m.scope = 'personal' OR (m.scope = 'workspace' AND m.workspace_id = ?2))
                 GROUP BY m.id
                 ORDER BY max_seq ASC",
            )?;
            let rows = stmt
                .query_map(params![since_seq, workspace_id], |row| {
                    let item = map_memory_item(row)?;
                    let action = if item.state == MemoryState::Archived {
                        "removed".to_owned()
                    } else if item.rev <= 1 {
                        "added".to_owned()
                    } else {
                        "updated".to_owned()
                    };
                    Ok((item, action))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    /// Record injection usage without bumping `memory_revisions` (so HotResume delta doesn't trigger).
    pub fn record_memory_usage(&self, ids: &[String]) -> DbResult<()> {
        if ids.is_empty() {
            return Ok(());
        }
        self.with_write_tx(|conn| {
            let now = now_ms();
            for id in ids {
                conn.execute(
                    "UPDATE memory_items
                     SET last_used_at = ?1, use_count = use_count + 1
                     WHERE id = ?2 AND state = 'active'",
                    params![now, id],
                )?;
            }
            Ok(())
        })
    }

    /// Reconcile `SharedAgentsMd` workspace rules with the bullets parsed from `AGENTS.md` managed block.
    /// Returns `true` if any database row was added, updated, or archived.
    pub fn sync_shared_agents_md_rules(
        &self,
        workspace_id: &str,
        bullets: &[String],
    ) -> DbResult<bool> {
        let desired: Vec<String> = bullets
            .iter()
            .map(|b| b.trim().to_owned())
            .filter(|b| !b.is_empty())
            .collect();
        self.with_write(|conn| {
            let existing: Vec<MemoryItem> = {
                let sql = format!(
                    "SELECT {MEMORY_SELECT_COLS}
                     FROM memory_items
                     WHERE scope = 'workspace'
                       AND workspace_id = ?1
                       AND kind = 'rule'
                       AND storage = 'shared_agents_md'
                       AND state = 'active'
                     ORDER BY created_at ASC"
                );
                let mut stmt = conn.prepare(&sql)?;
                let mapped = stmt.query_map(params![workspace_id], map_memory_item)?;
                mapped.collect::<Result<Vec<_>, _>>()?
            };

            let existing_texts: Vec<&str> = existing.iter().map(|i| i.content_md.trim()).collect();
            let desired_refs: Vec<&str> = desired.iter().map(String::as_str).collect();
            if existing_texts == desired_refs {
                return Ok(false);
            }

            let now = now_ms();
            let source_json = serde_json::to_string(&MemorySource::Imported {
                path: "AGENTS.md".to_owned(),
            })?;
            let mut remaining_existing: Vec<MemoryItem> = existing;

            crate::tx::tx_immediate(conn, |conn| {
                for bullet in &desired {
                    if let Some(pos) = remaining_existing
                        .iter()
                        .position(|item| item.content_md.trim() == bullet.as_str())
                    {
                        remaining_existing.remove(pos);
                    } else {
                        let id = new_id("mem");
                        conn.execute(
                            "INSERT INTO memory_items (
                                id, scope, workspace_id, kind, storage, state,
                                content_md, source_json, last_used_at, use_count, rev,
                                created_at, updated_at
                             ) VALUES (?1, 'workspace', ?2, 'rule', 'shared_agents_md', 'active', ?3, ?4, NULL, 0, 1, ?5, ?5)",
                            params![id, workspace_id, bullet, source_json, now],
                        )?;
                        conn.execute(
                            "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                             VALUES (?1, 1, ?2, 'active', 'agents_md_sync', ?3)",
                            params![id, bullet, now],
                        )?;
                    }
                }
                for removed in remaining_existing {
                    let next_rev = removed.rev + 1;
                    conn.execute(
                        "UPDATE memory_items SET state = 'archived', rev = ?1, updated_at = ?2 WHERE id = ?3",
                        params![i64::from(next_rev), now, removed.id],
                    )?;
                    conn.execute(
                        "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                         VALUES (?1, ?2, ?3, 'archived', 'agents_md_sync', ?4)",
                        params![removed.id, i64::from(next_rev), removed.content_md, now],
                    )?;
                }
                Ok(true)
            })
        })
    }

    /// List active `SharedAgentsMd` rules for a workspace in deterministic order (used when writing AGENTS.md).
    pub fn list_shared_agents_md_rules(&self, workspace_id: &str) -> DbResult<Vec<MemoryItem>> {
        self.with_read(|conn| {
            let sql = format!(
                "SELECT {MEMORY_SELECT_COLS}
                 FROM memory_items
                 WHERE scope = 'workspace'
                   AND workspace_id = ?1
                   AND kind = 'rule'
                   AND storage = 'shared_agents_md'
                   AND state = 'active'
                 ORDER BY created_at ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params![workspace_id], map_memory_item)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    /// Pure SQL + FTS5 data access returning workspace-isolated active `Memory` candidates
    /// alongside their BM25 FTS5 boost scores. Ranking & token budgeting live in `legato-daemon`.
    pub fn query_active_memory_candidates(
        &self,
        workspace_id: &str,
        excluded_ids: &[String],
        raw_query: &str,
    ) -> DbResult<(Vec<MemoryItem>, std::collections::HashMap<String, f64>)> {
        self.with_read(|conn| {
            let sql = format!(
                "SELECT {MEMORY_SELECT_COLS}
                 FROM memory_items
                 WHERE state = 'active'
                   AND kind = 'memory'
                   AND freshness_state != 'decayed_archived'
                   AND (scope = 'personal' OR (scope = 'workspace' AND workspace_id = ?1))
                 ORDER BY updated_at DESC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let mut candidates = stmt
                .query_map(params![workspace_id], map_memory_item)?
                .collect::<Result<Vec<_>, _>>()?;
            if !excluded_ids.is_empty() {
                candidates.retain(|i| !excluded_ids.iter().any(|e| e == &i.id));
            }
            let trimmed = raw_query.trim();
            let fts_scores = if trimmed.is_empty() || candidates.is_empty() {
                std::collections::HashMap::new()
            } else {
                search_memory_fts_ids(conn, trimmed)
            };
            Ok((candidates, fts_scores))
        })
    }

    /// List active `orchestration_pref` personal memories for intent perception (D1).
    pub fn list_orchestration_preferences(&self) -> DbResult<Vec<MemoryItem>> {
        self.with_read(|conn| {
            let sql = format!(
                "SELECT {MEMORY_SELECT_COLS}
                 FROM memory_items
                 WHERE state = 'active'
                   AND category = 'orchestration_pref'
                   AND freshness_state != 'decayed_archived'
                 ORDER BY use_count DESC, updated_at DESC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map([], map_memory_item)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    /// Transition a memory item to `suggested` (`pending_confirm`) so it cannot take effect until confirmed.
    pub fn mark_memory_suggested(&self, memory_id: &str) -> DbResult<MemoryItem> {
        let now = now_ms();
        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE memory_items
                 SET state = 'suggested', auto_mode = 'pending_confirm', updated_at = ?1
                 WHERE id = ?2",
                params![now, memory_id],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("memory_item {memory_id}")));
            }
            get_memory_item_conn(conn, memory_id)
        })
    }

    /// Update freshness state (used by async Dreaming: `stale_suspect`, `decayed_archived`, `fresh`).
    pub fn update_memory_freshness(
        &self,
        memory_id: &str,
        freshness: MemoryFreshnessState,
    ) -> DbResult<MemoryItem> {
        let now = now_ms();
        let f_str = enum_to_str(&freshness)?;
        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE memory_items SET freshness_state = ?1, updated_at = ?2 WHERE id = ?3",
                params![f_str, now, memory_id],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("memory_item {memory_id}")));
            }
            get_memory_item_conn(conn, memory_id)
        })
    }

    pub fn get_memory_auto_settings(&self) -> DbResult<MemoryAutoSettings> {
        self.with_read(|conn| {
            let row = conn
                .query_row(
                    "SELECT auto_extract_enabled, strict_confirm_all, claude_native_mode, dreaming_enabled
                     FROM memory_auto_settings WHERE id = 1",
                    [],
                    |row| {
                        let auto_extract: i64 = row.get(0)?;
                        let strict_confirm: i64 = row.get(1)?;
                        let mode_str: String = row.get(2)?;
                        let dreaming: i64 = row.get(3)?;
                        Ok(MemoryAutoSettings {
                            auto_extract_enabled: auto_extract != 0,
                            strict_confirm_all: strict_confirm != 0,
                            claude_native_mode: str_to_enum(&mode_str)
                                .unwrap_or(ClaudeNativeMemoryMode::CoexistDedup),
                            dreaming_enabled: dreaming != 0,
                        })
                    },
                )
                .optional()?;
            Ok(row.unwrap_or_default())
        })
    }

    pub fn set_memory_auto_settings(
        &self,
        settings: &MemoryAutoSettings,
    ) -> DbResult<MemoryAutoSettings> {
        let now = now_ms();
        let mode_str = enum_to_str(&settings.claude_native_mode)?;
        self.with_write(|conn| {
            conn.execute(
                "INSERT INTO memory_auto_settings (
                    id, auto_extract_enabled, strict_confirm_all, claude_native_mode, dreaming_enabled, updated_at
                 ) VALUES (1, ?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO UPDATE SET
                    auto_extract_enabled = excluded.auto_extract_enabled,
                    strict_confirm_all = excluded.strict_confirm_all,
                    claude_native_mode = excluded.claude_native_mode,
                    dreaming_enabled = excluded.dreaming_enabled,
                    updated_at = excluded.updated_at",
                params![
                    i64::from(settings.auto_extract_enabled),
                    i64::from(settings.strict_confirm_all),
                    mode_str,
                    i64::from(settings.dreaming_enabled),
                    now,
                ],
            )?;
            Ok(settings.clone())
        })
    }
}

pub(super) fn get_memory_item_conn(conn: &Connection, id: &str) -> DbResult<MemoryItem> {
    let sql = format!("SELECT {MEMORY_SELECT_COLS} FROM memory_items WHERE id = ?1");
    conn.query_row(&sql, params![id], map_memory_item)
        .optional()?
        .ok_or_else(|| DbError::NotFound(format!("memory_item {id}")))
}

pub(super) fn map_memory_item(row: &Row<'_>) -> rusqlite::Result<MemoryItem> {
    let scope: String = row.get(1)?;
    let kind: String = row.get(3)?;
    let storage: String = row.get(4)?;
    let state: String = row.get(5)?;
    let source_json: String = row.get(7)?;
    let category_str: String = row.get(8)?;
    let path_globs_json: String = row.get(9)?;
    let anchor_files_json: String = row.get(10)?;
    let freshness_str: String = row.get(11)?;
    let auto_mode_str: String = row.get(12)?;
    let confidence: Option<f64> = row.get(13)?;
    let supersedes_memory_id: Option<String> = row.get(14)?;
    let tags_text: String = row.get(15)?;
    let use_count: i64 = row.get(17)?;
    let rev: i64 = row.get(18)?;
    let source: MemorySource = serde_json::from_str(&source_json).unwrap_or(MemorySource::Manual);
    let path_globs: Vec<String> = serde_json::from_str(&path_globs_json).unwrap_or_default();
    let anchor_files: Vec<String> = serde_json::from_str(&anchor_files_json).unwrap_or_default();
    let tags: Vec<String> = tags_text
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    Ok(MemoryItem {
        id: row.get(0)?,
        scope: str_to_enum(&scope)?,
        workspace_id: row.get(2)?,
        kind: str_to_enum(&kind)?,
        storage: str_to_enum(&storage)?,
        state: str_to_enum(&state)?,
        content_md: row.get(6)?,
        source,
        category: str_to_enum(&category_str).unwrap_or(MemoryCategory::General),
        path_globs,
        anchor_files,
        freshness_state: str_to_enum(&freshness_str).unwrap_or(MemoryFreshnessState::Fresh),
        auto_mode: str_to_enum(&auto_mode_str).unwrap_or(MemoryAutoMode::Manual),
        confidence,
        supersedes_memory_id,
        tags,
        last_used_at: row.get(16)?,
        use_count: u32::try_from(use_count).unwrap_or(0),
        rev: u32::try_from(rev).unwrap_or(1),
        created_at: row.get(19)?,
        updated_at: row.get(20)?,
    })
}

fn search_memory_fts_ids(
    conn: &Connection,
    raw_query: &str,
) -> std::collections::HashMap<String, f64> {
    let mut scores = std::collections::HashMap::new();
    let tokens: Vec<String> = raw_query
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .map(str::trim)
        .filter(|s| s.chars().count() >= 2)
        .take(16)
        .map(|s| format!("\"{}\"", s.replace('"', "")))
        .collect();
    if tokens.is_empty() {
        return scores;
    }
    let fts_expr = tokens.join(" OR ");
    let Ok(mut stmt) = conn.prepare(
        "SELECT memory_id, bm25(memory_items_fts) AS rank
         FROM memory_items_fts
         WHERE memory_items_fts MATCH ?1
         ORDER BY rank ASC
         LIMIT 64",
    ) else {
        return scores;
    };
    if let Ok(rows) = stmt.query_map(params![fts_expr], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
    }) {
        for (id, bm25) in rows.flatten() {
            let boost = (3.0 / (1.0 + bm25.abs().min(50.0) * 0.1)) + 1.0;
            scores.insert(id, boost);
        }
    }
    scores
}
