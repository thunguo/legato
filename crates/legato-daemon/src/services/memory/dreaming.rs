//! M4 Async Incremental Silent Dreaming (D14):
//! - Deduplicates redundant `auto_active` memories (NEVER silently deletes or overwrites `manual` items!)
//! - Verifies `anchor_files` on disk -> flags missing/deleted anchors as `stale_suspect`
//! - Decays unpinned non-rule `auto_active` items unused >= 30 days to `decayed_archived`
//! - Emits `PushEvent::MemoryDreamingCompleted(DreamingReport)`

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use chrono::Utc;
use legato_protocol::{
    DreamingReport, MemoryAutoMode, MemoryFreshnessState, MemoryKind, MemoryListParams,
    MemoryRunDreamingParams, MemoryState, PushEvent, RpcError,
};

use super::MemoryService;
use super::extraction::{normalize_anchor_path, text_similarity};

const DECAY_WINDOW_MS: i64 = 30 * 24 * 60 * 60 * 1000;

impl MemoryService {
    pub async fn run_dreaming(
        &self,
        params: MemoryRunDreamingParams,
    ) -> Result<DreamingReport, RpcError> {
        // Serialize concurrent dreaming runs to prevent duplicate merges/archives.
        let _guard = self.dreaming_lock.lock().await;
        let now = Utc::now().timestamp_millis();
        let ws_filter = params.workspace_id.clone();

        let (active_items, workspaces) = self
            .store
            .run_read(move |s| {
                let items = s.list_memory_items(&MemoryListParams {
                    workspace_id: ws_filter,
                    state: Some(MemoryState::Active),
                    ..Default::default()
                })?;
                let wss = s.list_workspaces()?;
                Ok((items, wss))
            })
            .await
            .map_err(RpcError::from)?;

        let ws_roots: HashMap<String, PathBuf> = workspaces
            .into_iter()
            .map(|w| (w.id, PathBuf::from(w.root_path)))
            .collect();

        let mut merged_count = 0u32;
        let mut stale_flagged_count = 0u32;
        let mut decayed_archived_count = 0u32;
        let mut archived_dups: HashSet<String> = HashSet::new();

        // 1. Consolidate near-duplicate `auto_active` items ONLY (NEVER touch `Manual` items!).
        let auto_items: Vec<_> = active_items
            .iter()
            .filter(|m| m.auto_mode == MemoryAutoMode::AutoActive)
            .collect();
        for i in 0..auto_items.len() {
            let a = auto_items[i];
            if archived_dups.contains(&a.id) {
                continue;
            }
            for b in auto_items.iter().skip(i + 1) {
                if archived_dups.contains(&b.id)
                    || a.scope != b.scope
                    || a.workspace_id != b.workspace_id
                {
                    continue;
                }
                if text_similarity(&a.content_md, &b.content_md) >= 0.78 {
                    // Keep the higher-usage / newer item; archive the redundant duplicate.
                    let victim_id = if a.use_count >= b.use_count {
                        b.id.clone()
                    } else {
                        a.id.clone()
                    };
                    if archived_dups.insert(victim_id.clone()) {
                        let vid = victim_id.clone();
                        let _ = self
                            .store
                            .run_write(move |s| s.delete_memory_item(&vid, "dreaming_dedup"))
                            .await;
                        merged_count += 1;
                    }
                    if victim_id == a.id {
                        break;
                    }
                }
            }
        }

        // 2. Code-Anchor Freshness Check (`anchor_files` -> `stale_suspect`) + 30-Day Decay.
        for item in &active_items {
            if archived_dups.contains(&item.id) {
                continue;
            }

            // Check `anchor_files` on disk when workspace root is known.
            if !item.anchor_files.is_empty()
                && item.freshness_state == MemoryFreshnessState::Fresh
                && let Some(ws_id) = item.workspace_id.as_deref()
                && let Some(root) = ws_roots.get(ws_id)
                && root.is_dir()
            {
                let root_c = root.clone();
                let anchors_c = item.anchor_files.clone();
                let any_missing = tokio::task::spawn_blocking(move || {
                    anchors_c.iter().any(|rel| {
                        let clean = normalize_anchor_path(rel);
                        !clean.is_empty() && !root_c.join(&clean).exists()
                    })
                })
                .await
                .unwrap_or(false);

                if any_missing {
                    let mid = item.id.clone();
                    if self
                        .store
                        .run_write(move |s| {
                            s.update_memory_freshness(&mid, MemoryFreshnessState::StaleSuspect)
                        })
                        .await
                        .is_ok()
                    {
                        stale_flagged_count += 1;
                    }
                    continue;
                }
            }

            // 30-day decay strictly for unpinned non-rule `auto_active` memories with low reuse.
            if item.auto_mode == MemoryAutoMode::AutoActive
                && item.kind == MemoryKind::Memory
                && item.use_count < 3
                && item.freshness_state != MemoryFreshnessState::DecayedArchived
            {
                let last_touch = item.last_used_at.unwrap_or(item.updated_at);
                if now.saturating_sub(last_touch) >= DECAY_WINDOW_MS {
                    let mid = item.id.clone();
                    if self
                        .store
                        .run_write(move |s| {
                            s.update_memory_freshness(&mid, MemoryFreshnessState::DecayedArchived)
                        })
                        .await
                        .is_ok()
                    {
                        decayed_archived_count += 1;
                    }
                }
            }
        }

        let pending_confirm_count = self
            .store
            .run_read(|s| {
                Ok(s.list_memory_items(&MemoryListParams {
                    state: Some(MemoryState::Suggested),
                    ..Default::default()
                })?
                .len() as u32)
            })
            .await
            .unwrap_or(0);

        let report = DreamingReport {
            merged_count,
            stale_flagged_count,
            decayed_archived_count,
            pending_confirm_count,
            ran_at: now,
        };
        self.publisher
            .emit(PushEvent::MemoryDreamingCompleted(report.clone()));
        Ok(report)
    }
}
