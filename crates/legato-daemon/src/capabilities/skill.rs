mod disclosure;
pub mod frontmatter;
mod install;
pub mod scanner;
pub mod store;

#[cfg(test)]
mod tests;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use legato_db::Store;
use legato_protocol::{
    ErrorCode, McpCapabilityScope, PushEvent, RpcError, SkillDeleteParams, SkillDeleteResult,
    SkillDetectedNativeEntry, SkillHistoryParams, SkillHistoryResult, SkillListParams,
    SkillListResult, SkillReadParams, SkillReadResult, SkillRollbackParams, SkillSaveParams,
    SkillSaveResult, SkillScriptInfo, SkillSetScopeParams, SkillView,
};
use tempfile::TempDir;

use crate::capabilities::skill::scanner::{classify_legato_skill_sync, scan_native_skills};
use crate::capabilities::skill::store::{
    InspectedSkillDir, SkillConfigStore, SkillRecord, inspect_skill_dir,
    parse_and_validate_skill_md, read_skill_text_file, replace_skill_dir_readonly,
    resolve_safe_relative_path, set_tree_readonly, set_tree_writable,
};
use crate::infra::EventPublisher;

/// Lightweight snapshot of an active Skill dispatched to one Harness run via progressive disclosure.
#[derive(Debug, Clone)]
pub struct ActiveRunSkill {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub root_path: PathBuf,
    pub skill_md_path: PathBuf,
    pub scripts: Vec<SkillScriptInfo>,
    pub files_count: usize,
}

/// Staged Skill directory ready for preview, installation, or update.
pub(super) struct StagedSkill {
    pub(super) _temp: TempDir,
    pub(super) root: PathBuf,
    pub(super) inspected: InspectedSkillDir,
    pub(super) source_path: Option<String>,
    pub(super) git_url: Option<String>,
    pub(super) git_ref: Option<String>,
    pub(super) git_subdir: Option<String>,
    pub(super) git_commit: Option<String>,
}

/// Central Legato Skill Hub managing Skill lifecycle (install, validate, edit, history/rollback,
/// update, uninstall), native detection/import across all 7 Harnesses, and progressive disclosure
/// dispatch (`skill_list` / `skill_read` / `skill_files` + compact system context).
#[derive(Debug)]
pub struct SkillHub {
    pub(super) config_store: SkillConfigStore,
    db: Store,
    pub(super) publisher: EventPublisher,
}

impl SkillHub {
    pub fn new(
        legato_home: &Path,
        db: Store,
        publisher: EventPublisher,
    ) -> std::io::Result<Arc<Self>> {
        let config_store = SkillConfigStore::open(legato_home)?;
        Ok(Arc::new(Self {
            config_store,
            db,
            publisher,
        }))
    }

    pub fn index_path(&self) -> &Path {
        self.config_store.index_path()
    }

    pub fn skills_root(&self) -> &Path {
        self.config_store.skills_root()
    }

    // -----------------------------------------------------------------------
    // Listing, Native Scan & Scope Management
    // -----------------------------------------------------------------------

    pub async fn list(
        &self,
        params: SkillListParams,
        strict_harnesses: Vec<String>,
        user_home_override: Option<&Path>,
    ) -> SkillListResult {
        let store = self.config_store.clone();
        let home_override = user_home_override.map(Path::to_path_buf);
        let skills = tokio::task::spawn_blocking(move || {
            let records = store.list_records();
            let ws_root = params.workspace_root.as_deref().map(Path::new);
            let native_entries = scan_native_skills(&records, ws_root, home_override.as_deref());

            let mut skills = Vec::with_capacity(records.len());
            for rec in &records {
                if let Some(ref ws_id) = params.workspace_id
                    && rec.scope == McpCapabilityScope::Workspace
                    && !rec.workspace_ids.iter().any(|w| w == ws_id)
                {
                    continue;
                }
                let (sync_state, source_diverged) =
                    classify_legato_skill_sync(rec, &native_entries);
                skills.push(store.build_view(rec, sync_state, source_diverged));
            }
            skills
        })
        .await
        .unwrap_or_default();

        SkillListResult {
            skills,
            strict_harnesses,
        }
    }

    pub async fn scan_native(
        &self,
        workspace_root: Option<&Path>,
        user_home_override: Option<&Path>,
    ) -> Vec<SkillDetectedNativeEntry> {
        let store = self.config_store.clone();
        let ws_root = workspace_root.map(Path::to_path_buf);
        let home_override = user_home_override.map(Path::to_path_buf);
        tokio::task::spawn_blocking(move || {
            let records = store.list_records();
            scan_native_skills(&records, ws_root.as_deref(), home_override.as_deref())
        })
        .await
        .unwrap_or_default()
    }

    pub fn find_by_source_or_slug(&self, source_path: &str, slug: &str) -> Option<SkillRecord> {
        let records = self.config_store.list_records();
        records
            .iter()
            .find(|r| r.source_path.as_deref() == Some(source_path))
            .or_else(|| records.iter().find(|r| r.slug.eq_ignore_ascii_case(slug)))
            .cloned()
    }

    // -----------------------------------------------------------------------
    // Built-in Editor: Read, Save, History & Rollback
    // -----------------------------------------------------------------------

    pub async fn read(
        &self,
        params: SkillReadParams,
        user_home_override: Option<&Path>,
    ) -> Result<SkillReadResult, RpcError> {
        let rec = self.require_record(&params.skill_id)?;
        let store = self.config_store.clone();
        let home_override = user_home_override.map(Path::to_path_buf);
        tokio::task::spawn_blocking(move || {
            let dir = store.skill_dir(&rec.slug);
            let inspected = inspect_skill_dir(&dir).map_err(|e| {
                RpcError::new(
                    ErrorCode::NotFound,
                    format!("failed to inspect skill '{}': {e}", rec.slug),
                )
            })?;
            let skill_md = read_skill_text_file(&dir, "SKILL.md").map_err(|e| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed reading SKILL.md: {e}"),
                )
            })?;

            let (file_path, file_content) = if let Some(rel) = params
                .relative_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let txt = read_skill_text_file(&dir, rel)
                    .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e))?;
                (Some(rel.to_owned()), Some(txt))
            } else {
                (None, None)
            };

            let view = build_live_view_for_store(&store, &rec, None, home_override.as_deref());
            Ok(SkillReadResult {
                skill: view,
                skill_md,
                files: inspected.files,
                file_path,
                file_content,
            })
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    pub async fn save(
        &self,
        params: SkillSaveParams,
        user_home_override: Option<&Path>,
    ) -> Result<SkillSaveResult, RpcError> {
        let mut rec = self.require_record(&params.skill_id)?;
        let store = self.config_store.clone();
        let home_override = user_home_override.map(Path::to_path_buf);
        let result = tokio::task::spawn_blocking(move || {
            let dir = store.skill_dir(&rec.slug);
            let rel = params
                .relative_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("SKILL.md");

            let is_skill_md = rel.eq_ignore_ascii_case("SKILL.md");
            let mut validation_issues = Vec::new();
            if is_skill_md {
                let parsed = parse_and_validate_skill_md(&params.content_md);
                validation_issues = parsed.issues.clone();
                if validation_issues.iter().any(|i| i.severity == "error") {
                    let errs: Vec<String> = validation_issues
                        .iter()
                        .filter(|i| i.severity == "error")
                        .map(|i| i.message.clone())
                        .collect();
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        format!("SKILL.md validation failed: {}", errs.join(" | ")),
                    ));
                }
                if let Some(n) = parsed.name {
                    rec.name = n;
                }
                if let Some(d) = parsed.description {
                    rec.description = d;
                }
            }

            let target = resolve_safe_relative_path(&dir, rel)
                .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e))?;

            set_tree_writable(&dir);
            if let Some(parent) = target.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let write_res = fs::write(&target, &params.content_md);
            if let Err(err) = write_res {
                set_tree_readonly(&dir);
                return Err(RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed writing '{rel}': {err}"),
                ));
            }

            let inspected = inspect_skill_dir(&dir).map_err(|e| {
                set_tree_readonly(&dir);
                RpcError::new(ErrorCode::InternalError, format!("re-inspect failed: {e}"))
            })?;
            rec.content_hash = inspected.content_hash.clone();
            rec.updated_at = Utc::now().timestamp_millis();

            let note = params
                .note
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Edited {rel}"));
            let revision = store
                .record_revision(
                    &rec.id,
                    &dir,
                    &note,
                    &rec.content_hash,
                    rec.git_commit.clone(),
                )
                .map_err(|e| {
                    set_tree_readonly(&dir);
                    RpcError::new(ErrorCode::InternalError, format!("snapshot failed: {e}"))
                })?;
            set_tree_readonly(&dir);

            let saved = store.upsert_record(rec).map_err(|e| {
                RpcError::new(ErrorCode::InternalError, format!("persist failed: {e}"))
            })?;
            let view = build_live_view_for_store(&store, &saved, None, home_override.as_deref());
            Ok(SkillSaveResult {
                skill: view,
                revision,
                validation_issues,
            })
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;

        self.publisher
            .emit(PushEvent::SkillStateChanged(result.skill.clone()));
        Ok(result)
    }

    pub async fn history(
        &self,
        params: SkillHistoryParams,
    ) -> Result<SkillHistoryResult, RpcError> {
        let rec = self.require_record(&params.skill_id)?;
        let store = self.config_store.clone();
        let skill_id = rec.id.clone();
        let revisions = tokio::task::spawn_blocking(move || store.list_revisions(&skill_id))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;
        Ok(SkillHistoryResult {
            skill_id: rec.id,
            revisions,
        })
    }

    pub async fn rollback(
        &self,
        params: SkillRollbackParams,
        user_home_override: Option<&Path>,
    ) -> Result<SkillSaveResult, RpcError> {
        let mut rec = self.require_record(&params.skill_id)?;
        let store = self.config_store.clone();
        let home_override = user_home_override.map(Path::to_path_buf);
        let result = tokio::task::spawn_blocking(move || {
            let Some(rev_dir) = store.revision_dir(&rec.id, &params.revision_id) else {
                return Err(RpcError::new(
                    ErrorCode::NotFound,
                    format!(
                        "revision '{}' not found for skill '{}'",
                        params.revision_id, rec.id
                    ),
                ));
            };

            let inspected = inspect_skill_dir(&rev_dir).map_err(|e| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed to inspect revision snapshot: {e}"),
                )
            })?;
            let dest_dir = store.skill_dir(&rec.slug);
            replace_skill_dir_readonly(&rev_dir, &dest_dir).map_err(|e| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed to restore revision snapshot: {e}"),
                )
            })?;

            rec.name = inspected.name;
            rec.description = inspected.description;
            rec.content_hash = inspected.content_hash;
            rec.updated_at = Utc::now().timestamp_millis();

            let revision = store
                .record_revision(
                    &rec.id,
                    &rev_dir,
                    &format!("Rollback to {}", params.revision_id),
                    &rec.content_hash,
                    rec.git_commit.clone(),
                )
                .map_err(|e| {
                    RpcError::new(
                        ErrorCode::InternalError,
                        format!("failed to record rollback revision: {e}"),
                    )
                })?;

            let saved = store.upsert_record(rec).map_err(|e| {
                RpcError::new(ErrorCode::InternalError, format!("persist failed: {e}"))
            })?;
            let view = build_live_view_for_store(&store, &saved, None, home_override.as_deref());
            Ok(SkillSaveResult {
                skill: view,
                revision,
                validation_issues: inspected.issues,
            })
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;

        self.publisher
            .emit(PushEvent::SkillStateChanged(result.skill.clone()));
        Ok(result)
    }

    // -----------------------------------------------------------------------
    // Scope & Safe Uninstall (Never Touches Native Original Files!)
    // -----------------------------------------------------------------------

    pub async fn set_scope(
        &self,
        params: SkillSetScopeParams,
        user_home_override: Option<&Path>,
    ) -> Result<SkillView, RpcError> {
        let mut rec = self.require_record(&params.skill_id)?;
        rec.scope = params.scope;
        rec.workspace_ids = if params.scope == McpCapabilityScope::Global {
            Vec::new()
        } else {
            params.workspace_ids
        };
        if let Some(harnesses) = params.harnesses {
            rec.harnesses = harnesses;
        }
        if let Some(enabled) = params.enabled {
            rec.enabled = enabled;
        }
        rec.updated_at = Utc::now().timestamp_millis();

        let store = self.config_store.clone();
        let home_override = user_home_override.map(Path::to_path_buf);
        let view = tokio::task::spawn_blocking(move || {
            let saved = store.upsert_record(rec).map_err(|e| {
                RpcError::new(ErrorCode::InternalError, format!("persist failed: {e}"))
            })?;
            Ok::<_, RpcError>(build_live_view_for_store(
                &store,
                &saved,
                None,
                home_override.as_deref(),
            ))
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        self.publisher
            .emit(PushEvent::SkillStateChanged(view.clone()));
        Ok(view)
    }

    pub async fn delete(&self, params: SkillDeleteParams) -> Result<SkillDeleteResult, RpcError> {
        let rec = self.require_record(&params.skill_id)?;
        let slug = rec.slug.clone();
        let name = rec.name.clone();
        let warnings = self
            .db
            .run_read(move |s| s.find_workflows_referencing_skill(&slug, &name))
            .await
            .unwrap_or_default();

        if !warnings.is_empty() && !params.force {
            return Ok(SkillDeleteResult {
                deleted: false,
                warnings,
                removed_revisions: 0,
            });
        }

        let store = self.config_store.clone();
        let removed_revisions = tokio::task::spawn_blocking(move || {
            // Remove ONLY Legato's managed copy and revision history; NEVER touch native `source_path`!
            let dir = store.skill_dir(&rec.slug);
            if dir.exists() {
                set_tree_writable(&dir);
                crate::infra::sandbox::safe_remove_managed_skill_dir(&dir).map_err(|e| {
                    RpcError::new(
                        ErrorCode::InternalError,
                        format!("failed removing managed skill dir '{}': {e}", dir.display()),
                    )
                })?;
            }
            let removed_revisions = store.remove_history(&rec.id).unwrap_or(0);
            store.remove_record(&rec.id).map_err(|e| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed removing skill from index: {e}"),
                )
            })?;
            Ok::<_, RpcError>(removed_revisions)
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;

        Ok(SkillDeleteResult {
            deleted: true,
            warnings,
            removed_revisions,
        })
    }

    // Internal helpers
    // -----------------------------------------------------------------------

    pub(super) fn require_record(&self, skill_id: &str) -> Result<SkillRecord, RpcError> {
        self.config_store
            .get_record(skill_id)
            .or_else(|| self.config_store.get_by_slug(skill_id))
            .ok_or_else(|| {
                RpcError::new(ErrorCode::NotFound, format!("skill '{skill_id}' not found"))
            })
    }

    pub(super) async fn build_live_view_async(
        &self,
        rec: SkillRecord,
        workspace_root: Option<PathBuf>,
        user_home_override: Option<PathBuf>,
    ) -> SkillView {
        let store = self.config_store.clone();
        let fallback_rec = rec.clone();
        tokio::task::spawn_blocking(move || {
            build_live_view_for_store(
                &store,
                &rec,
                workspace_root.as_deref(),
                user_home_override.as_deref(),
            )
        })
        .await
        .unwrap_or_else(|_| {
            self.config_store.build_view(
                &fallback_rec,
                legato_protocol::CapabilitySyncState::LegatoOnly,
                false,
            )
        })
    }
}

pub(super) fn build_live_view_for_store(
    config_store: &SkillConfigStore,
    rec: &SkillRecord,
    workspace_root: Option<&Path>,
    user_home_override: Option<&Path>,
) -> SkillView {
    let records = config_store.list_records();
    let native_entries = scan_native_skills(&records, workspace_root, user_home_override);
    let (sync_state, source_diverged) = classify_legato_skill_sync(rec, &native_entries);
    config_store.build_view(rec, sync_state, source_diverged)
}
