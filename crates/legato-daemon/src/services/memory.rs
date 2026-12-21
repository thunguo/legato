pub mod dreaming;
pub mod extraction;
pub mod import_export;

use std::path::PathBuf;
use std::sync::Arc;

use legato_db::Store;
use legato_protocol::{
    ErrorCode, MemoryAutoSettings, MemoryDeleteResult, MemoryExportToCliParams,
    MemoryExportToCliResult, MemoryImportApplyParams, MemoryImportApplyResult,
    MemoryImportScanParams, MemoryImportScanResult, MemoryItem, MemoryKind, MemoryListParams,
    MemoryListResult, MemoryPreviewInjectionParams, MemoryPreviewInjectionResult,
    MemoryResolveSuggestionParams, MemoryRevisionsResult, MemoryScope, MemorySource, MemoryState,
    MemoryStorage, MemoryUndoResult, MemoryUpdatedEvent, MemoryUpsertParams, PushEvent, RpcError,
    RuleCategory, RuleDeleteResult, RuleListParams, RuleListResult, RuleMemory,
    RulePromoteFromRunParams, RuleUpsertParams,
};

use crate::execution::context_spine::{RULES_TOKEN_WARNING_THRESHOLD, preview_memory_injection};
use crate::infra::EventPublisher;
use crate::infra::error::MemoryError;
use crate::infra::memory_support::agents_md::{
    flush_workspace_shared_rules_to_disk, sync_workspace_from_agents_md,
};
use crate::infra::memory_support::ranking::{
    estimate_memory_tokens, rank_active_memories_for_prompt,
};
use crate::infra::SmallModel;

use self::import_export::{export_memory_to_cli, scan_import_candidates};

/// Single source of truth for rules, personal/workspace memories, `AGENTS.md` bidirectional sync,
/// injection preview, import/export, and agent-suggested memory proposals (`legato_remember`).
///
/// All blocking filesystem operations run inside `tokio::task::spawn_blocking` so tokio worker
/// threads are never stalled.
#[derive(Debug, Clone)]
pub struct MemoryService {
    store: Store,
    publisher: EventPublisher,
    small_model: Arc<SmallModel>,
    dreaming_lock: Arc<tokio::sync::Mutex<()>>,
}

impl MemoryService {
    #[must_use]
    pub fn new(store: Store, publisher: EventPublisher, small_model: Arc<SmallModel>) -> Self {
        Self {
            store,
            publisher,
            small_model,
            dreaming_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub async fn settings_get(&self) -> Result<MemoryAutoSettings, RpcError> {
        self.store
            .run_read(Store::get_memory_auto_settings)
            .await
            .map_err(RpcError::from)
    }

    pub async fn settings_set(
        &self,
        settings: MemoryAutoSettings,
    ) -> Result<MemoryAutoSettings, RpcError> {
        self.store
            .run_write(move |s| s.set_memory_auto_settings(&settings))
            .await
            .map_err(RpcError::from)
    }

    // -----------------------------------------------------------------------
    // Legacy `rule.*` endpoints
    // -----------------------------------------------------------------------

    pub async fn list_rules(&self, params: RuleListParams) -> Result<RuleListResult, RpcError> {
        let rules = self
            .store
            .run_read(move |s| s.list_rules(params.scope, params.scope_id.as_deref()))
            .await
            .map_err(RpcError::from)?;
        Ok(RuleListResult { rules })
    }

    pub async fn upsert_rule(&self, params: RuleUpsertParams) -> Result<RuleMemory, RpcError> {
        self.store
            .run_write(move |s| {
                s.upsert_rule(
                    params.id.as_deref(),
                    params.scope,
                    params.scope_id.as_deref(),
                    params.category,
                    &params.title,
                    &params.content_md,
                    params.pinned,
                    None,
                )
            })
            .await
            .map_err(RpcError::from)
    }

    pub async fn promote_rule_from_run(
        &self,
        params: RulePromoteFromRunParams,
    ) -> Result<RuleMemory, RpcError> {
        self.store
            .run_write(move |s| {
                let run = s.get_run(&params.run_id)?;
                let content = params
                    .excerpt
                    .filter(|s| !s.trim().is_empty())
                    .or(run.summary_md)
                    .unwrap_or_else(|| run.prompt.clone());
                s.upsert_rule(
                    None,
                    params.scope,
                    params.scope_id.as_deref(),
                    RuleCategory::Decision,
                    &params.title,
                    &content,
                    true,
                    Some(&run.id),
                )
            })
            .await
            .map_err(RpcError::from)
    }

    pub async fn delete_rule(&self, rule_id: &str) -> Result<RuleDeleteResult, RpcError> {
        let rid = rule_id.to_owned();
        let deleted = self
            .store
            .run_write(move |s| s.delete_rule(&rid))
            .await
            .map_err(RpcError::from)?;
        Ok(RuleDeleteResult { deleted })
    }

    // -----------------------------------------------------------------------
    // Unified `memory.*` endpoints
    // -----------------------------------------------------------------------

    pub async fn list(&self, params: MemoryListParams) -> Result<MemoryListResult, RpcError> {
        let store_for_sync = self.store.clone();
        let ws_filter = params
            .workspace_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        tokio::task::spawn_blocking(move || {
            if let Some(ws_id) = ws_filter {
                if let Ok(ws) = store_for_sync.get_workspace(&ws_id) {
                    let _ = sync_workspace_from_agents_md(
                        &store_for_sync,
                        &ws.id,
                        std::path::Path::new(&ws.root_path),
                    );
                }
            } else if let Ok(workspaces) = store_for_sync.list_workspaces() {
                for ws in workspaces {
                    let _ = sync_workspace_from_agents_md(
                        &store_for_sync,
                        &ws.id,
                        std::path::Path::new(&ws.root_path),
                    );
                }
            }
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;

        let (items, global_rev) = self
            .store
            .run_read(move |s| {
                let items = s.list_memory_items(&params)?;
                let global_rev = s.current_memory_rev()?;
                Ok((items, global_rev))
            })
            .await
            .map_err(RpcError::from)?;
        let rules_tokens_est: usize = items
            .iter()
            .filter(|i| i.kind == MemoryKind::Rule && i.state == MemoryState::Active)
            .map(|i| estimate_memory_tokens(&i.content_md))
            .sum();
        Ok(MemoryListResult {
            items,
            global_rev,
            rules_tokens_est,
            rules_over_budget: rules_tokens_est > RULES_TOKEN_WARNING_THRESHOLD,
        })
    }

    pub async fn upsert(&self, params: MemoryUpsertParams) -> Result<MemoryItem, RpcError> {
        let (previous, item) = self
            .store
            .run_write(move |s| {
                let previous = params
                    .id
                    .as_deref()
                    .and_then(|id| s.get_memory_item(id).ok());
                let item = s.upsert_memory_item(&params, "user")?;
                Ok((previous, item))
            })
            .await
            .map_err(RpcError::from)?;

        let mut workspaces_to_flush: Vec<String> = Vec::new();
        if item.storage == MemoryStorage::SharedAgentsMd
            && let Some(ref ws_id) = item.workspace_id
        {
            workspaces_to_flush.push(ws_id.clone());
        }
        if let Some(ref prev) = previous
            && prev.storage == MemoryStorage::SharedAgentsMd
            && let Some(ref prev_ws) = prev.workspace_id
            && !workspaces_to_flush.contains(prev_ws)
        {
            workspaces_to_flush.push(prev_ws.clone());
        }

        if !workspaces_to_flush.is_empty() {
            let store_for_flush = self.store.clone();
            let flush_result: Result<(), MemoryError> = tokio::task::spawn_blocking(move || {
                for ws_id in &workspaces_to_flush {
                    flush_workspace_shared_rules_to_disk(&store_for_flush, ws_id)?;
                }
                Ok(())
            })
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;

            if let Err(err) = flush_result {
                // Roll back DB write so SQLite and AGENTS.md never diverge on read-only error.
                let item_id = item.id.clone();
                let _ = self
                    .store
                    .run_write(move |s| {
                        if let Some(ref prev) = previous {
                            let _ = s.upsert_memory_item(
                                &MemoryUpsertParams {
                                    id: Some(prev.id.clone()),
                                    scope: prev.scope,
                                    workspace_id: prev.workspace_id.clone(),
                                    kind: prev.kind,
                                    storage: Some(prev.storage),
                                    content_md: prev.content_md.clone(),
                                    source: Some(prev.source.clone()),
                                    ..Default::default()
                                },
                                "rollback_agents_md_error",
                            );
                        } else {
                            let _ = s.delete_memory_item(&item_id, "rollback_agents_md_error");
                        }
                        Ok(())
                    })
                    .await;
                return Err(RpcError::from(err));
            }
        }

        let global_rev = self
            .store
            .run_read(Store::current_memory_rev)
            .await
            .unwrap_or(0);
        self.publisher
            .emit(PushEvent::MemoryUpdated(MemoryUpdatedEvent {
                workspace_id: item.workspace_id.clone(),
                memory_id: Some(item.id.clone()),
                global_rev,
            }));
        Ok(item)
    }

    pub async fn delete(&self, id: &str) -> Result<MemoryDeleteResult, RpcError> {
        let mid = id.to_owned();
        let deleted_item = self
            .store
            .run_write(move |s| s.delete_memory_item(&mid, "user"))
            .await
            .map_err(RpcError::from)?;
        let deleted = deleted_item.is_some();
        if let Some(ref item) = deleted_item {
            if item.storage == MemoryStorage::SharedAgentsMd
                && let Some(ref ws_id) = item.workspace_id
            {
                let store_for_flush = self.store.clone();
                let ws_id = ws_id.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    flush_workspace_shared_rules_to_disk(&store_for_flush, &ws_id)
                })
                .await;
            }
            let global_rev = self
                .store
                .run_read(Store::current_memory_rev)
                .await
                .unwrap_or(0);
            self.publisher
                .emit(PushEvent::MemoryUpdated(MemoryUpdatedEvent {
                    workspace_id: item.workspace_id.clone(),
                    memory_id: Some(item.id.clone()),
                    global_rev,
                }));
        }
        Ok(MemoryDeleteResult {
            deleted,
            item: deleted_item,
        })
    }

    pub async fn undo(&self, id: &str) -> Result<MemoryUndoResult, RpcError> {
        let mid = id.to_owned();
        let (item, restored_from_archive) = self
            .store
            .run_write(move |s| s.undo_memory_item(&mid, "user"))
            .await
            .map_err(RpcError::from)?;
        if item.storage == MemoryStorage::SharedAgentsMd
            && let Some(ref ws_id) = item.workspace_id
        {
            let store_for_flush = self.store.clone();
            let ws_id = ws_id.clone();
            let _ = tokio::task::spawn_blocking(move || {
                flush_workspace_shared_rules_to_disk(&store_for_flush, &ws_id)
            })
            .await;
        }
        let global_rev = self
            .store
            .run_read(Store::current_memory_rev)
            .await
            .unwrap_or(0);
        self.publisher
            .emit(PushEvent::MemoryUpdated(MemoryUpdatedEvent {
                workspace_id: item.workspace_id.clone(),
                memory_id: Some(item.id.clone()),
                global_rev,
            }));
        Ok(MemoryUndoResult {
            item,
            restored_from_archive,
        })
    }

    pub async fn revisions(&self, memory_id: &str) -> Result<MemoryRevisionsResult, RpcError> {
        let mid = memory_id.to_owned();
        let revisions = self
            .store
            .run_read(move |s| s.list_memory_revisions(&mid))
            .await
            .map_err(RpcError::from)?;
        Ok(MemoryRevisionsResult { revisions })
    }

    pub async fn resolve_suggestion(
        &self,
        params: MemoryResolveSuggestionParams,
    ) -> Result<MemoryItem, RpcError> {
        let item = self
            .store
            .run_write(move |s| s.resolve_memory_suggestion(&params))
            .await
            .map_err(RpcError::from)?;
        if item.storage == MemoryStorage::SharedAgentsMd
            && let Some(ref ws_id) = item.workspace_id
        {
            let store_for_flush = self.store.clone();
            let ws_id = ws_id.clone();
            let _ = tokio::task::spawn_blocking(move || {
                flush_workspace_shared_rules_to_disk(&store_for_flush, &ws_id)
            })
            .await;
        }
        let global_rev = self
            .store
            .run_read(Store::current_memory_rev)
            .await
            .unwrap_or(0);
        self.publisher
            .emit(PushEvent::MemoryUpdated(MemoryUpdatedEvent {
                workspace_id: item.workspace_id.clone(),
                memory_id: Some(item.id.clone()),
                global_rev,
            }));
        Ok(item)
    }

    pub async fn preview_injection(
        &self,
        params: MemoryPreviewInjectionParams,
    ) -> Result<MemoryPreviewInjectionResult, RpcError> {
        let tid = params
            .thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let wid = params
            .workspace_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let (ws_id, cwd) = if let Some(tid) = tid {
            self.store
                .run_read(move |s| {
                    let thr = s.get_thread(&tid)?;
                    let ws = s.get_workspace(&thr.workspace_id)?;
                    Ok((ws.id, Some(PathBuf::from(ws.root_path))))
                })
                .await
                .map_err(RpcError::from)?
        } else if let Some(wid) = wid {
            self.store
                .run_read(move |s| {
                    let ws = s.get_workspace(&wid)?;
                    Ok((ws.id, Some(PathBuf::from(ws.root_path))))
                })
                .await
                .map_err(RpcError::from)?
        } else {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "thread_id or workspace_id is required for memory.preview_injection",
            ));
        };
        let store = self.store.clone();
        let agent_id = params.agent_id;
        let prompt = params.prompt;
        let excluded = params.excluded_memory_ids;
        tokio::task::spawn_blocking(move || {
            preview_memory_injection(
                &store,
                &ws_id,
                agent_id.as_deref(),
                cwd.as_deref(),
                &prompt,
                &excluded,
            )
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    pub async fn import_scan(
        &self,
        params: MemoryImportScanParams,
    ) -> Result<MemoryImportScanResult, RpcError> {
        let wid = params
            .workspace_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let (ws_id, ws_root) = if let Some(wid) = wid {
            self.store
                .run_read(move |s| {
                    let ws = s.get_workspace(&wid)?;
                    Ok((Some(ws.id), Some(PathBuf::from(ws.root_path))))
                })
                .await
                .map_err(RpcError::from)?
        } else {
            (None, None)
        };
        let store = self.store.clone();
        let candidates = tokio::task::spawn_blocking(move || {
            scan_import_candidates(&store, ws_id.as_deref(), ws_root.as_deref(), None)
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
        .map_err(RpcError::from)?;
        let unimported_count = candidates.iter().filter(|c| !c.already_imported).count();
        Ok(MemoryImportScanResult {
            candidates,
            unimported_count,
        })
    }

    pub async fn import_apply(
        &self,
        params: MemoryImportApplyParams,
    ) -> Result<MemoryImportApplyResult, RpcError> {
        let fallback_ws = params.workspace_id.clone();
        let items_to_import = params.items;
        let (imported, skipped, shared_workspaces) = self
            .store
            .run_write(move |s| {
                let mut imported = Vec::new();
                let mut skipped = 0usize;
                let mut shared_workspaces: Vec<String> = Vec::new();
                for item in items_to_import {
                    let ws = if item.scope == MemoryScope::Workspace {
                        item.workspace_id.clone().or_else(|| fallback_ws.clone())
                    } else {
                        None
                    };
                    let storage = item.storage.unwrap_or(MemoryStorage::Local);
                    match s.upsert_memory_item(
                        &MemoryUpsertParams {
                            id: None,
                            scope: item.scope,
                            workspace_id: ws.clone(),
                            kind: item.kind,
                            storage: Some(storage),
                            content_md: item.content_md,
                            source: Some(MemorySource::Imported {
                                path: item.source_path,
                            }),
                            ..Default::default()
                        },
                        "import",
                    ) {
                        Ok(created) => {
                            if created.storage == MemoryStorage::SharedAgentsMd
                                && let Some(ref w) = created.workspace_id
                                && !shared_workspaces.contains(w)
                            {
                                shared_workspaces.push(w.clone());
                            }
                            imported.push(created);
                        }
                        Err(_) => skipped += 1,
                    }
                }
                Ok((imported, skipped, shared_workspaces))
            })
            .await
            .map_err(RpcError::from)?;
        if !shared_workspaces.is_empty() {
            let store = self.store.clone();
            let _ = tokio::task::spawn_blocking(move || {
                for ws_id in &shared_workspaces {
                    let _ = flush_workspace_shared_rules_to_disk(&store, ws_id);
                }
            })
            .await;
        }
        if !imported.is_empty() {
            let global_rev = self
                .store
                .run_read(Store::current_memory_rev)
                .await
                .unwrap_or(0);
            self.publisher
                .emit(PushEvent::MemoryUpdated(MemoryUpdatedEvent {
                    workspace_id: params.workspace_id,
                    memory_id: None,
                    global_rev,
                }));
        }
        Ok(MemoryImportApplyResult { imported, skipped })
    }

    pub async fn export_to_cli(
        &self,
        params: MemoryExportToCliParams,
    ) -> Result<MemoryExportToCliResult, RpcError> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || export_memory_to_cli(&store, &params, None))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
            .map_err(RpcError::from)
    }

    // -----------------------------------------------------------------------
    // Service methods consumed by built-in MCP tools (`legato_remember`, `legato_recall`)
    // -----------------------------------------------------------------------

    /// Propose a candidate memory on behalf of a running agent (`legato_remember`).
    /// Always remains `Suggested` until the user explicitly accepts; never activates silently.
    pub async fn suggest_from_agent(
        &self,
        scope: MemoryScope,
        workspace_id: Option<&str>,
        kind: MemoryKind,
        content: &str,
        source: MemorySource,
        run_id: Option<&str>,
    ) -> Result<Option<MemoryItem>, RpcError> {
        let ws = workspace_id.map(str::to_owned);
        let content_owned = content.to_owned();
        let rid = run_id.map(str::to_owned);
        let created = self
            .store
            .run_write(move |s| {
                s.create_suggested_memory(
                    scope,
                    ws.as_deref(),
                    kind,
                    &content_owned,
                    source,
                    rid.as_deref(),
                )
            })
            .await
            .map_err(RpcError::from)?;
        if let Some(ref item) = created {
            self.publisher
                .emit(PushEvent::MemorySuggested(item.clone()));
        }
        Ok(created)
    }

    /// Recall ranked active memories + active matching rules for `legato_recall`.
    pub async fn recall(
        &self,
        workspace_id: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<(Vec<MemoryItem>, Vec<MemoryItem>), RpcError> {
        let ws = workspace_id.map(str::to_owned);
        let q = query.to_owned();
        self.store
            .run_read(move |s| {
                let mut memories = rank_active_memories_for_prompt(
                    s,
                    ws.as_deref().unwrap_or(""),
                    &q,
                    &[],
                    limit,
                    4_000,
                )?;
                if ws.is_none() {
                    memories.retain(|m| m.scope == MemoryScope::Personal);
                }
                let mut rules = s.list_memory_items(&MemoryListParams {
                    scope: if ws.is_none() {
                        Some(MemoryScope::Personal)
                    } else {
                        None
                    },
                    workspace_id: ws.clone(),
                    kind: Some(MemoryKind::Rule),
                    state: Some(MemoryState::Active),
                    query: if q.is_empty() { None } else { Some(q) },
                })?;
                if ws.is_none() {
                    rules.retain(|r| r.scope == MemoryScope::Personal);
                }
                rules.truncate(limit);
                Ok((memories, rules))
            })
            .await
            .map_err(RpcError::from)
    }

    /// List active memories for built-in MCP `legato_list_memory`.
    pub async fn list_active(
        &self,
        scope: Option<MemoryScope>,
        workspace_id: Option<&str>,
        kind: Option<MemoryKind>,
    ) -> Result<Vec<MemoryItem>, RpcError> {
        let ws = workspace_id.map(str::to_owned);
        self.store
            .run_read(move |s| {
                let eff_scope = if ws.is_none() {
                    Some(MemoryScope::Personal)
                } else {
                    scope
                };
                let mut items = s.list_memory_items(&MemoryListParams {
                    scope: eff_scope,
                    workspace_id: ws.clone(),
                    kind,
                    state: Some(MemoryState::Active),
                    query: None,
                })?;
                if ws.is_none() {
                    items.retain(|i| i.scope == MemoryScope::Personal);
                }
                Ok(items)
            })
            .await
            .map_err(RpcError::from)
    }
}
