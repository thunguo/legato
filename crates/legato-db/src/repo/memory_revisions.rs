use legato_protocol::{
    MemoryItem, MemoryKind, MemoryListParams, MemoryResolveSuggestionParams, MemoryRevision,
    MemoryScope, MemorySource, MemoryState, MemoryStorage, MemoryUpsertParams, RuleCategory,
    RuleMemory, RuleScope,
};
use rusqlite::{Connection, OptionalExtension, params};

use super::memory::get_memory_item_conn;
use crate::codec::{enum_to_str, new_id, normalize_memory_text, now_ms, str_to_enum};
use crate::error::{DbError, DbResult};
use crate::pool::Store;

impl Store {
    /// Undo either a soft-delete (restores from `archived` to `active`) or the latest content edit
    /// (rolls back `content_md` to the previous revision). Always appends a monotonic revision row.
    pub fn undo_memory_item(&self, id: &str, changed_by: &str) -> DbResult<(MemoryItem, bool)> {
        self.with_write(|conn| {
            let current = get_memory_item_conn(conn, id)?;
            let revisions = list_memory_revisions_conn(conn, id)?;
            let now = now_ms();
            let next_rev = current.rev + 1;

            if current.state == MemoryState::Archived {
                let restore_content = revisions
                    .iter()
                    .find(|r| r.state != MemoryState::Archived)
                    .map(|r| r.content_md.clone())
                    .unwrap_or_else(|| current.content_md.clone());
                return crate::tx::tx_immediate(conn, |conn| {
                    conn.execute(
                        "UPDATE memory_items
                         SET state = 'active', content_md = ?1, rev = ?2, updated_at = ?3
                         WHERE id = ?4",
                        params![restore_content, i64::from(next_rev), now, id],
                    )?;
                    conn.execute(
                        "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                         VALUES (?1, ?2, ?3, 'active', ?4, ?5)",
                        params![id, i64::from(next_rev), restore_content, changed_by, now],
                    )?;
                    get_memory_item_conn(conn, id)
                })
                .map(|item| (item, true));
            }

            // Active item: roll back to the previous revision with different content (or the second latest rev).
            let previous = revisions
                .iter()
                .skip(1)
                .find(|r| r.state == MemoryState::Active && r.content_md != current.content_md)
                .or_else(|| {
                    revisions
                        .iter()
                        .skip(1)
                        .find(|r| r.content_md != current.content_md)
                })
                .ok_or_else(|| DbError::Invalid(format!("memory {id} has no previous revision")))?
                .clone();

            crate::tx::tx_immediate(conn, |conn| {
                conn.execute(
                    "UPDATE memory_items
                     SET state = 'active', content_md = ?1, rev = ?2, updated_at = ?3
                     WHERE id = ?4",
                    params![previous.content_md, i64::from(next_rev), now, id],
                )?;
                conn.execute(
                    "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                     VALUES (?1, ?2, ?3, 'active', ?4, ?5)",
                    params![id, i64::from(next_rev), previous.content_md, changed_by, now],
                )?;
                get_memory_item_conn(conn, id)
            })
            .map(|item| (item, false))
        })
    }

    pub fn list_memory_revisions(&self, memory_id: &str) -> DbResult<Vec<MemoryRevision>> {
        self.with_read(|conn| list_memory_revisions_conn(conn, memory_id))
    }

    /// Create a `Suggested` memory item (used by `legato_remember`).
    /// Strictly enforces D2: NEVER creates an `Active` item, caps at 3 suggestions per run,
    /// and deduplicates against existing non-archived items.
    pub fn create_suggested_memory(
        &self,
        scope: MemoryScope,
        workspace_id: Option<&str>,
        kind: MemoryKind,
        content_md: &str,
        source: MemorySource,
        run_id: Option<&str>,
    ) -> DbResult<Option<MemoryItem>> {
        let content = content_md.trim();
        if content.is_empty() {
            return Ok(None);
        }
        let ws = match scope {
            MemoryScope::Personal => None,
            MemoryScope::Workspace => workspace_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        };
        let effective_scope = if scope == MemoryScope::Workspace && ws.is_none() {
            MemoryScope::Personal
        } else {
            scope
        };

        self.with_write(|conn| {
            // Cap at 3 suggestions per run.
            if let Some(rid) = run_id.filter(|s| !s.is_empty()) {
                let needle = format!("\"run_id\":\"{rid}\"");
                let count: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM memory_items WHERE source_json LIKE ?1",
                    params![format!("%{needle}%")],
                    |row| row.get(0),
                )?;
                if count >= 3 {
                    return Ok(None);
                }
            }

            // Deduplicate against active or already-suggested items in Personal or same workspace.
            let normalized = normalize_memory_text(content);
            let existing_texts: Vec<String> = {
                let mut stmt = conn.prepare(
                    "SELECT content_md FROM memory_items
                     WHERE state != 'archived'
                       AND (scope = 'personal' OR (?1 IS NOT NULL AND workspace_id = ?1))",
                )?;
                let mapped = stmt.query_map(params![ws], |row| row.get::<_, String>(0))?;
                mapped.collect::<Result<Vec<_>, _>>()?
            };
            if existing_texts
                .iter()
                .any(|t| normalize_memory_text(t) == normalized)
            {
                return Ok(None);
            }

            let id = new_id("mem");
            let now = now_ms();
            let source_json = serde_json::to_string(&source)?;
            crate::tx::tx_immediate(conn, |conn| {
                conn.execute(
                    "INSERT INTO memory_items (
                        id, scope, workspace_id, kind, storage, state,
                        content_md, source_json, last_used_at, use_count, rev,
                        created_at, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, 'local', 'suggested', ?5, ?6, NULL, 0, 1, ?7, ?7)",
                    params![
                        id,
                        enum_to_str(&effective_scope)?,
                        ws,
                        enum_to_str(&kind)?,
                        content,
                        source_json,
                        now,
                    ],
                )?;
                conn.execute(
                    "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                     VALUES (?1, 1, ?2, 'suggested', 'agent_suggested', ?3)",
                    params![id, content, now],
                )?;
                get_memory_item_conn(conn, &id)
            })
            .map(Some)
        })
    }

    /// Accept (with optional overrides & optional replacement of conflicting item) or dismiss a suggestion.
    pub fn resolve_memory_suggestion(
        &self,
        p: &MemoryResolveSuggestionParams,
    ) -> DbResult<MemoryItem> {
        self.with_write(|conn| {
            let current = get_memory_item_conn(conn, &p.id)?;
            if current.state != MemoryState::Suggested {
                return Err(DbError::Invalid(format!(
                    "memory {} is not in suggested state",
                    p.id
                )));
            }
            let now = now_ms();
            let next_rev = current.rev + 1;

            crate::tx::tx_immediate(conn, |conn| {
                if !p.accept {
                    conn.execute(
                        "UPDATE memory_items
                         SET state = 'archived', rev = ?1, updated_at = ?2
                         WHERE id = ?3",
                        params![i64::from(next_rev), now, current.id],
                    )?;
                    conn.execute(
                        "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                         VALUES (?1, ?2, ?3, 'archived', 'user_dismiss', ?4)",
                        params![current.id, i64::from(next_rev), current.content_md, now],
                    )?;
                    return get_memory_item_conn(conn, &current.id);
                }

                let scope = p.scope.unwrap_or(current.scope);
                let kind = p.kind.unwrap_or(current.kind);
                let content = p
                    .content_md
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&current.content_md)
                    .to_owned();
                let (workspace_id, storage) = match scope {
                    MemoryScope::Personal => (None, MemoryStorage::Local),
                    MemoryScope::Workspace => {
                        let ws = p
                            .workspace_id
                            .as_deref()
                            .or(current.workspace_id.as_deref())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| {
                                DbError::Invalid("workspace_id required for workspace memory".into())
                            })?
                            .to_owned();
                        let requested = p.storage.unwrap_or(current.storage);
                        let storage = if kind == MemoryKind::Rule {
                            requested
                        } else {
                            MemoryStorage::Local
                        };
                        (Some(ws), storage)
                    }
                };

                let effective_replace_id = p
                    .replace_memory_id
                    .as_deref()
                    .or(current.supersedes_memory_id.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != current.id);
                if let Some(replace_id) = effective_replace_id
                    && let Ok(old_item) = get_memory_item_conn(conn, replace_id)
                {
                    let old_next_rev = old_item.rev + 1;
                    conn.execute(
                        "UPDATE memory_items SET state = 'archived', rev = ?1, updated_at = ?2 WHERE id = ?3",
                        params![i64::from(old_next_rev), now, old_item.id],
                    )?;
                    conn.execute(
                        "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                         VALUES (?1, ?2, ?3, 'archived', 'replaced_by_suggestion', ?4)",
                        params![old_item.id, i64::from(old_next_rev), old_item.content_md, now],
                    )?;
                }

                conn.execute(
                    "UPDATE memory_items
                     SET scope = ?1,
                         workspace_id = ?2,
                         kind = ?3,
                         storage = ?4,
                         state = 'active',
                         auto_mode = CASE WHEN auto_mode = 'pending_confirm' THEN 'auto_active' ELSE auto_mode END,
                         freshness_state = 'fresh',
                         content_md = ?5,
                         rev = ?6,
                         updated_at = ?7
                     WHERE id = ?8",
                    params![
                        enum_to_str(&scope)?,
                        workspace_id,
                        enum_to_str(&kind)?,
                        enum_to_str(&storage)?,
                        content,
                        i64::from(next_rev),
                        now,
                        current.id,
                    ],
                )?;
                conn.execute(
                    "INSERT INTO memory_revisions (memory_id, rev, content_md, state, changed_by, created_at)
                     VALUES (?1, ?2, ?3, 'active', 'user_accept', ?4)",
                    params![current.id, i64::from(next_rev), content, now],
                )?;
                get_memory_item_conn(conn, &current.id)
            })
        })
    }

    // -----------------------------------------------------------------------
    // Legacy `rule.*` compatibility shims backed by `memory_items`
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_rule(
        &self,
        id: Option<&str>,
        scope: RuleScope,
        scope_id: Option<&str>,
        category: RuleCategory,
        title: &str,
        content_md: &str,
        pinned: bool,
        source_run_id: Option<&str>,
    ) -> DbResult<RuleMemory> {
        let t = title.trim();
        let c = content_md.trim();
        let body = if !t.is_empty() && !c.is_empty() && !c.starts_with(t) {
            format!("{t}: {c}")
        } else if !c.is_empty() {
            c.to_owned()
        } else {
            t.to_owned()
        };
        let (mem_scope, workspace_id) = match scope {
            RuleScope::Global => (MemoryScope::Personal, None),
            RuleScope::Project | RuleScope::Thread => {
                let resolved_ws = self.with_read(|conn| {
                    let default_ws: Option<String> = conn
                        .query_row(
                            "SELECT id FROM workspaces ORDER BY created_at ASC LIMIT 1",
                            [],
                            |r| r.get(0),
                        )
                        .optional()?;
                    crate::migrations::resolve_legacy_workspace_id(
                        conn,
                        scope_id,
                        default_ws.as_deref(),
                    )
                })?;
                match resolved_ws {
                    Some(ws) => (MemoryScope::Workspace, Some(ws)),
                    None => (MemoryScope::Personal, None),
                }
            }
        };
        let kind = if category == RuleCategory::Instruction {
            MemoryKind::Rule
        } else {
            MemoryKind::Memory
        };
        let source = match source_run_id {
            Some(rid) => MemorySource::AgentSuggested {
                agent_id: String::new(),
                run_id: rid.to_owned(),
                thread_id: String::new(),
            },
            None => MemorySource::Manual,
        };
        let item = self.upsert_memory_item(
            &MemoryUpsertParams {
                id: id.map(str::to_owned),
                scope: mem_scope,
                workspace_id,
                kind,
                storage: Some(MemoryStorage::Local),
                content_md: body,
                source: Some(source),
                category: None,
                path_globs: None,
                anchor_files: None,
                auto_mode: None,
                confidence: None,
                supersedes_memory_id: None,
                tags: None,
            },
            "legacy_rule_rpc",
        )?;
        let mut legacy = memory_item_to_legacy_rule(&item);
        legacy.category = category;
        legacy.pinned = pinned;
        if let Some(run_id) = source_run_id {
            legacy.source_run_id = Some(run_id.to_owned());
        }
        Ok(legacy)
    }

    pub fn list_rules(
        &self,
        scope: Option<RuleScope>,
        scope_id: Option<&str>,
    ) -> DbResult<Vec<RuleMemory>> {
        let mem_scope = scope.map(|s| match s {
            RuleScope::Global => MemoryScope::Personal,
            RuleScope::Project | RuleScope::Thread => MemoryScope::Workspace,
        });
        let resolved_ws = if let Some(sid) = scope_id.map(str::trim).filter(|s| !s.is_empty()) {
            self.with_read(|conn| {
                Ok(
                    crate::migrations::resolve_legacy_workspace_id(conn, Some(sid), None)?
                        .or_else(|| Some(sid.to_owned())),
                )
            })?
        } else {
            None
        };
        let items = self.list_memory_items(&MemoryListParams {
            scope: mem_scope,
            workspace_id: resolved_ws,
            kind: None,
            state: Some(MemoryState::Active),
            query: None,
        })?;
        Ok(items.iter().map(memory_item_to_legacy_rule).collect())
    }

    pub fn delete_rule(&self, rule_id: &str) -> DbResult<bool> {
        Ok(self
            .delete_memory_item(rule_id, "legacy_rule_rpc")?
            .is_some())
    }

    // -----------------------------------------------------------------------
}

fn list_memory_revisions_conn(conn: &Connection, memory_id: &str) -> DbResult<Vec<MemoryRevision>> {
    let mut stmt = conn.prepare(
        "SELECT seq, memory_id, rev, content_md, state, changed_by, created_at
         FROM memory_revisions
         WHERE memory_id = ?1
         ORDER BY seq DESC",
    )?;
    let rows = stmt
        .query_map(params![memory_id], |row| {
            let rev: i64 = row.get(2)?;
            let state: String = row.get(4)?;
            Ok(MemoryRevision {
                seq: row.get(0)?,
                memory_id: row.get(1)?,
                rev: u32::try_from(rev).unwrap_or(1),
                content_md: row.get(3)?,
                state: str_to_enum(&state)?,
                changed_by: row.get(5)?,
                created_at: row.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn memory_item_to_legacy_rule(item: &MemoryItem) -> RuleMemory {
    let scope = match item.scope {
        MemoryScope::Personal => RuleScope::Global,
        MemoryScope::Workspace => RuleScope::Project,
    };
    let category = match item.kind {
        MemoryKind::Rule => RuleCategory::Instruction,
        MemoryKind::Memory => RuleCategory::Preference,
    };
    let title: String = item.content_md.chars().take(48).collect();
    RuleMemory {
        id: item.id.clone(),
        scope,
        scope_id: item.workspace_id.clone(),
        category,
        title,
        content_md: item.content_md.clone(),
        pinned: item.kind == MemoryKind::Rule,
        source_run_id: match &item.source {
            MemorySource::AgentSuggested { run_id, .. } => Some(run_id.clone()),
            _ => None,
        },
        created_at: item.created_at,
        updated_at: item.updated_at,
    }
}
