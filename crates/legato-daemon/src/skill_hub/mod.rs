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
    ErrorCode, McpCapabilityScope, PushEvent, RpcError,
    SkillDeleteParams, SkillDeleteResult, SkillDetectedNativeEntry, SkillHistoryParams,
    SkillHistoryResult, SkillInstallParams, SkillInstallResult, SkillListParams, SkillListResult,
    SkillPreviewParams, SkillPreviewResult, SkillReadParams, SkillReadResult, SkillRollbackParams,
    SkillSaveParams, SkillSaveResult, SkillScriptInfo, SkillSetScopeParams, SkillSourceKind,
    SkillUpdateParams, SkillUpdateResult, SkillView,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::process::Command;
use uuid::Uuid;

use crate::attention_bus::EventPublisher;
use crate::skill_hub::scanner::{
    classify_legato_skill_sync, native_skill_fingerprints_for_harness, scan_native_skills,
};
use crate::skill_hub::store::{
    InspectedSkillDir, SkillConfigStore, SkillRecord, copy_dir_contents, extract_zip_safely,
    inspect_skill_dir, locate_skill_root, normalize_git_source, parse_and_validate_skill_md,
    read_skill_text_file, render_starter_skill_md, replace_skill_dir_readonly,
    resolve_safe_relative_path, sanitize_skill_slug, set_tree_readonly, set_tree_writable,
};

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
struct StagedSkill {
    _temp: TempDir,
    root: PathBuf,
    inspected: InspectedSkillDir,
    source_path: Option<String>,
    git_url: Option<String>,
    git_ref: Option<String>,
    git_subdir: Option<String>,
    git_commit: Option<String>,
}

/// Central Legato Skill Hub managing Skill lifecycle (install, validate, edit, history/rollback,
/// update, uninstall), native detection/import across all 7 Harnesses, and progressive disclosure
/// dispatch (`skill_list` / `skill_read` / `skill_files` + compact system context).
#[derive(Debug)]
pub struct SkillHub {
    config_store: SkillConfigStore,
    db: Store,
    publisher: EventPublisher,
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

    pub fn list(
        &self,
        params: SkillListParams,
        strict_harnesses: Vec<String>,
        user_home_override: Option<&Path>,
    ) -> SkillListResult {
        let records = self.config_store.list_records();
        let ws_root = params.workspace_root.as_deref().map(Path::new);
        let native_entries = scan_native_skills(&records, ws_root, user_home_override);

        let mut skills = Vec::with_capacity(records.len());
        for rec in &records {
            if let Some(ref ws_id) = params.workspace_id
                && rec.scope == McpCapabilityScope::Workspace
                && !rec.workspace_ids.iter().any(|w| w == ws_id)
            {
                continue;
            }
            let (sync_state, source_diverged) = classify_legato_skill_sync(rec, &native_entries);
            skills.push(self.config_store.build_view(rec, sync_state, source_diverged));
        }

        SkillListResult {
            skills,
            strict_harnesses,
        }
    }

    pub fn scan_native(
        &self,
        workspace_root: Option<&Path>,
        user_home_override: Option<&Path>,
    ) -> Vec<SkillDetectedNativeEntry> {
        let records = self.config_store.list_records();
        scan_native_skills(&records, workspace_root, user_home_override)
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
    // Preview & Install (All 6 Sources)
    // -----------------------------------------------------------------------

    pub async fn preview(&self, params: SkillPreviewParams) -> Result<SkillPreviewResult, RpcError> {
        let staged = stage_skill_source(
            params.source_kind,
            params.path.as_deref(),
            params.zip_path.as_deref(),
            params.git_url.as_deref(),
            params.git_ref.as_deref(),
            params.git_subdir.as_deref(),
            params.name.as_deref(),
            params.description.as_deref(),
            params.content_md.as_deref(),
        )
        .await?;

        Ok(SkillPreviewResult {
            valid: staged.inspected.valid,
            slug: staged.inspected.slug,
            name: staged.inspected.name,
            description: staged.inspected.description,
            content_hash: staged.inspected.content_hash,
            scripts: staged.inspected.scripts,
            files: staged.inspected.files,
            issues: staged.inspected.issues,
        })
    }

    pub async fn install(
        &self,
        params: SkillInstallParams,
        user_home_override: Option<&Path>,
    ) -> Result<SkillInstallResult, RpcError> {
        let staged = stage_skill_source(
            params.source_kind,
            params.path.as_deref(),
            params.zip_path.as_deref(),
            params.git_url.as_deref(),
            params.git_ref.as_deref(),
            params.git_subdir.as_deref(),
            params.name.as_deref(),
            params.description.as_deref(),
            params.content_md.as_deref(),
        )
        .await?;

        if !staged.inspected.valid {
            let errs: Vec<String> = staged
                .inspected
                .issues
                .iter()
                .filter(|i| i.severity == "error")
                .map(|i| i.message.clone())
                .collect();
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!("Skill validation failed: {}", errs.join(" | ")),
            ));
        }

        let warnings: Vec<String> = staged
            .inspected
            .issues
            .iter()
            .filter(|i| i.severity != "error")
            .map(|i| i.message.clone())
            .collect();

        let now = Utc::now().timestamp_millis();
        let existing = params
            .overwrite_skill_id
            .as_deref()
            .and_then(|id| self.config_store.get_record(id));

        let (id, slug, created_at, scope, workspace_ids, harnesses, enabled, rev_note) =
            if let Some(prev) = existing {
                let scope = params.scope.unwrap_or(prev.scope);
                let mut ws_ids = prev.workspace_ids.clone();
                if let Some(ref wid) = params.workspace_id
                    && !ws_ids.iter().any(|w| w == wid)
                {
                    ws_ids.push(wid.clone());
                }
                let harnesses = params.harnesses.unwrap_or(prev.harnesses);
                let enabled = params.enabled.unwrap_or(prev.enabled);
                (
                    prev.id,
                    prev.slug,
                    prev.created_at,
                    scope,
                    ws_ids,
                    harnesses,
                    enabled,
                    "Updated via re-import".to_owned(),
                )
            } else {
                let id = format!("skill_{}", Uuid::new_v4().simple());
                let slug = self
                    .config_store
                    .allocate_unique_slug(&staged.inspected.slug, None);
                let scope = params.scope.unwrap_or(McpCapabilityScope::Global);
                let workspace_ids = params
                    .workspace_id
                    .filter(|w| !w.trim().is_empty())
                    .into_iter()
                    .collect();
                let harnesses = params.harnesses.unwrap_or_default();
                let enabled = params.enabled.unwrap_or(true);
                (
                    id,
                    slug,
                    now,
                    scope,
                    workspace_ids,
                    harnesses,
                    enabled,
                    format!("Initial install ({:?})", params.source_kind),
                )
            };

        let dest_dir = self.config_store.skill_dir(&slug);
        replace_skill_dir_readonly(&staged.root, &dest_dir).map_err(|e| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("failed to write skill directory '{}': {e}", dest_dir.display()),
            )
        })?;

        let record = SkillRecord {
            id: id.clone(),
            slug: slug.clone(),
            name: staged.inspected.name.clone(),
            description: staged.inspected.description.clone(),
            source_kind: params.source_kind,
            source_harness: params.source_harness,
            source_path: staged.source_path,
            git_url: staged.git_url,
            git_ref: staged.git_ref,
            git_subdir: staged.git_subdir,
            git_commit: staged.git_commit.clone(),
            content_hash: staged.inspected.content_hash.clone(),
            scope,
            workspace_ids,
            harnesses,
            enabled,
            created_at,
            updated_at: now,
        };

        self.config_store
            .record_revision(
                &id,
                &staged.root,
                &rev_note,
                &record.content_hash,
                staged.git_commit,
            )
            .map_err(|e| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed to record skill revision: {e}"),
                )
            })?;

        let saved = self.config_store.upsert_record(record).map_err(|e| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("failed to persist skills.json: {e}"),
            )
        })?;

        let view = self.build_live_view(&saved, None, user_home_override);
        self.publisher.emit(PushEvent::SkillStateChanged(view.clone()));

        Ok(SkillInstallResult {
            skill: view,
            warnings,
        })
    }

    // -----------------------------------------------------------------------
    // Built-in Editor: Read, Save, History & Rollback
    // -----------------------------------------------------------------------

    pub fn read(
        &self,
        params: SkillReadParams,
        user_home_override: Option<&Path>,
    ) -> Result<SkillReadResult, RpcError> {
        let rec = self.require_record(&params.skill_id)?;
        let dir = self.config_store.skill_dir(&rec.slug);
        let inspected = inspect_skill_dir(&dir).map_err(|e| {
            RpcError::new(
                ErrorCode::NotFound,
                format!("failed to inspect skill '{}': {e}", rec.slug),
            )
        })?;
        let skill_md = read_skill_text_file(&dir, "SKILL.md").map_err(|e| {
            RpcError::new(ErrorCode::InternalError, format!("failed reading SKILL.md: {e}"))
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

        let view = self.build_live_view(&rec, None, user_home_override);
        Ok(SkillReadResult {
            skill: view,
            skill_md,
            files: inspected.files,
            file_path,
            file_content,
        })
    }

    pub fn save(
        &self,
        params: SkillSaveParams,
        user_home_override: Option<&Path>,
    ) -> Result<SkillSaveResult, RpcError> {
        let mut rec = self.require_record(&params.skill_id)?;
        let dir = self.config_store.skill_dir(&rec.slug);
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
        let revision = self
            .config_store
            .record_revision(&rec.id, &dir, &note, &rec.content_hash, rec.git_commit.clone())
            .map_err(|e| {
                set_tree_readonly(&dir);
                RpcError::new(ErrorCode::InternalError, format!("snapshot failed: {e}"))
            })?;
        set_tree_readonly(&dir);

        let saved = self.config_store.upsert_record(rec).map_err(|e| {
            RpcError::new(ErrorCode::InternalError, format!("persist failed: {e}"))
        })?;
        let view = self.build_live_view(&saved, None, user_home_override);
        self.publisher.emit(PushEvent::SkillStateChanged(view.clone()));

        Ok(SkillSaveResult {
            skill: view,
            revision,
            validation_issues,
        })
    }

    pub fn history(&self, params: SkillHistoryParams) -> Result<SkillHistoryResult, RpcError> {
        let rec = self.require_record(&params.skill_id)?;
        let revisions = self.config_store.list_revisions(&rec.id);
        Ok(SkillHistoryResult {
            skill_id: rec.id,
            revisions,
        })
    }

    pub fn rollback(
        &self,
        params: SkillRollbackParams,
        user_home_override: Option<&Path>,
    ) -> Result<SkillSaveResult, RpcError> {
        let mut rec = self.require_record(&params.skill_id)?;
        let Some(rev_dir) = self
            .config_store
            .revision_dir(&rec.id, &params.revision_id)
        else {
            return Err(RpcError::new(
                ErrorCode::NotFound,
                format!("revision '{}' not found for skill '{}'", params.revision_id, rec.id),
            ));
        };

        let inspected = inspect_skill_dir(&rev_dir).map_err(|e| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("failed to inspect revision snapshot: {e}"),
            )
        })?;
        let dest_dir = self.config_store.skill_dir(&rec.slug);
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

        let revision = self
            .config_store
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

        let saved = self.config_store.upsert_record(rec).map_err(|e| {
            RpcError::new(ErrorCode::InternalError, format!("persist failed: {e}"))
        })?;
        let view = self.build_live_view(&saved, None, user_home_override);
        self.publisher.emit(PushEvent::SkillStateChanged(view.clone()));

        Ok(SkillSaveResult {
            skill: view,
            revision,
            validation_issues: inspected.issues,
        })
    }

    // -----------------------------------------------------------------------
    // Update (Git Pull / Local Source Re-Sync)
    // -----------------------------------------------------------------------

    pub async fn update(
        &self,
        params: SkillUpdateParams,
        user_home_override: Option<&Path>,
    ) -> Result<SkillUpdateResult, RpcError> {
        let mut rec = self.require_record(&params.skill_id)?;
        let previous_hash = rec.content_hash.clone();

        let staged = match rec.source_kind {
            SkillSourceKind::Git => {
                let url = rec.git_url.as_deref().ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        "Git skill record is missing `git_url`",
                    )
                })?;
                stage_skill_source(
                    SkillSourceKind::Git,
                    None,
                    None,
                    Some(url),
                    rec.git_ref.as_deref(),
                    rec.git_subdir.as_deref(),
                    None,
                    None,
                    None,
                )
                .await?
            }
            SkillSourceKind::LocalDir
            | SkillSourceKind::LocalFile
            | SkillSourceKind::NativeImport
            | SkillSourceKind::ProjectSkill => {
                let src = rec.source_path.as_deref().ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        "Local/native skill has no recorded `source_path` to re-sync from",
                    )
                })?;
                stage_skill_source(
                    rec.source_kind,
                    Some(src),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                )
                .await?
            }
            SkillSourceKind::Zip => {
                let src = rec.source_path.as_deref().ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        "Zip skill has no recorded archive path to re-import from",
                    )
                })?;
                stage_skill_source(
                    SkillSourceKind::Zip,
                    None,
                    Some(src),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                )
                .await?
            }
            SkillSourceKind::CreatedInLegato => {
                let view = self.build_live_view(&rec, None, user_home_override);
                return Ok(SkillUpdateResult {
                    skill: view,
                    updated: false,
                    previous_hash: previous_hash.clone(),
                    new_hash: previous_hash,
                    message: "Skill was created locally in Legato; edit directly in the built-in editor."
                        .to_owned(),
                });
            }
        };

        if !staged.inspected.valid {
            let errs: Vec<String> = staged
                .inspected
                .issues
                .iter()
                .filter(|i| i.severity == "error")
                .map(|i| i.message.clone())
                .collect();
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!("Upstream skill failed validation: {}", errs.join(" | ")),
            ));
        }

        let new_hash = staged.inspected.content_hash.clone();
        if new_hash == previous_hash && staged.git_commit == rec.git_commit {
            let view = self.build_live_view(&rec, None, user_home_override);
            return Ok(SkillUpdateResult {
                skill: view,
                updated: false,
                previous_hash,
                new_hash,
                message: "Already up to date.".to_owned(),
            });
        }

        let dest_dir = self.config_store.skill_dir(&rec.slug);
        replace_skill_dir_readonly(&staged.root, &dest_dir).map_err(|e| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("failed to apply skill update: {e}"),
            )
        })?;

        rec.name = staged.inspected.name;
        rec.description = staged.inspected.description;
        rec.content_hash = new_hash.clone();
        if staged.git_commit.is_some() {
            rec.git_commit = staged.git_commit.clone();
        }
        rec.updated_at = Utc::now().timestamp_millis();

        let note = match (&rec.source_kind, &staged.git_commit) {
            (SkillSourceKind::Git, Some(sha)) => {
                format!("Pulled git update ({})", &sha[..sha.len().min(8)])
            }
            (SkillSourceKind::Git, None) => "Pulled git update".to_owned(),
            _ => "Synced changes from original source".to_owned(),
        };
        self.config_store
            .record_revision(&rec.id, &staged.root, &note, &new_hash, rec.git_commit.clone())
            .map_err(|e| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed recording update revision: {e}"),
                )
            })?;

        let saved = self.config_store.upsert_record(rec).map_err(|e| {
            RpcError::new(ErrorCode::InternalError, format!("persist failed: {e}"))
        })?;
        let view = self.build_live_view(&saved, None, user_home_override);
        self.publisher.emit(PushEvent::SkillStateChanged(view.clone()));

        Ok(SkillUpdateResult {
            skill: view,
            updated: true,
            previous_hash,
            new_hash,
            message: note,
        })
    }

    // -----------------------------------------------------------------------
    // Scope & Safe Uninstall (Never Touches Native Original Files!)
    // -----------------------------------------------------------------------

    pub fn set_scope(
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

        let saved = self.config_store.upsert_record(rec).map_err(|e| {
            RpcError::new(ErrorCode::InternalError, format!("persist failed: {e}"))
        })?;
        let view = self.build_live_view(&saved, None, user_home_override);
        self.publisher.emit(PushEvent::SkillStateChanged(view.clone()));
        Ok(view)
    }

    pub fn delete(&self, params: SkillDeleteParams) -> Result<SkillDeleteResult, RpcError> {
        let rec = self.require_record(&params.skill_id)?;
        let warnings = self
            .db
            .find_workflows_referencing_skill(&rec.slug, &rec.name)
            .unwrap_or_default();

        if !warnings.is_empty() && !params.force {
            return Ok(SkillDeleteResult {
                deleted: false,
                warnings,
                removed_revisions: 0,
            });
        }

        // Remove ONLY Legato's managed copy and revision history; NEVER touch native `source_path`!
        let dir = self.config_store.skill_dir(&rec.slug);
        if dir.exists() {
            set_tree_writable(&dir);
            fs::remove_dir_all(&dir).map_err(|e| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed removing managed skill dir '{}': {e}", dir.display()),
                )
            })?;
        }
        let removed_revisions = self
            .config_store
            .remove_history(&rec.id)
            .unwrap_or(0);
        self.config_store.remove_record(&rec.id).map_err(|e| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("failed removing skill from index: {e}"),
            )
        })?;

        Ok(SkillDeleteResult {
            deleted: true,
            warnings,
            removed_revisions,
        })
    }

    // -----------------------------------------------------------------------
    // Progressive Disclosure Dispatch & MCP Hub Built-in Skill Tools
    // -----------------------------------------------------------------------

    /// Resolve the exact set of active Legato-managed Skills for one Harness run, applying:
    /// - Enabled flag, Global/Workspace scope, and Harness allowlist
    /// - Default overlay + dedup when `strict_mode == false` (same name/slug AND content hash skipped)
    pub fn resolve_active_skills_for_run(
        &self,
        agent_id: &str,
        workspace_id: &str,
        workspace_root: &Path,
        strict_mode: bool,
        user_home_override: Option<&Path>,
    ) -> Vec<ActiveRunSkill> {
        let native_fps = if strict_mode {
            Vec::new()
        } else {
            native_skill_fingerprints_for_harness(agent_id, Some(workspace_root), user_home_override)
        };

        let mut out = Vec::new();
        for rec in self.config_store.list_records() {
            if !rec.enabled {
                continue;
            }
            if rec.scope == McpCapabilityScope::Workspace
                && !rec.workspace_ids.iter().any(|w| w == workspace_id)
            {
                continue;
            }
            if !rec.harnesses.is_empty()
                && !rec
                    .harnesses
                    .iter()
                    .any(|h| h.eq_ignore_ascii_case(agent_id))
            {
                continue;
            }
            if !strict_mode
                && native_fps.iter().any(|(nslug, nname, nhash)| {
                    (nslug.eq_ignore_ascii_case(&rec.slug)
                        || nname.eq_ignore_ascii_case(&rec.name))
                        && nhash == &rec.content_hash
                })
            {
                continue;
            }

            let root_path = self.config_store.skill_dir(&rec.slug);
            let skill_md_path = root_path.join("SKILL.md");
            if !skill_md_path.is_file() {
                continue;
            }
            let inspected = inspect_skill_dir(&root_path).ok();
            let scripts = inspected
                .as_ref()
                .map(|i| i.scripts.clone())
                .unwrap_or_default();
            let files_count = inspected.as_ref().map(|i| i.files.len()).unwrap_or(1);

            out.push(ActiveRunSkill {
                id: rec.id,
                slug: rec.slug,
                name: rec.name,
                description: rec.description,
                root_path,
                skill_md_path,
                scripts,
                files_count,
            });
        }
        out
    }

    /// Build the compact progressive-disclosure system prompt block containing ONLY each active
    /// Skill's slug/name and one-line description (NEVER the full `SKILL.md` instructions).
    pub fn build_progressive_disclosure_prompt(skills: &[ActiveRunSkill]) -> Option<String> {
        if skills.is_empty() {
            return None;
        }
        let mut out = String::from(
            "## Legato Managed Skills (Progressive Disclosure)\n\
             The following skills are available for this run. Only their names and one-line summaries are listed below.\n\
             When a task matches a skill, call the MCP Hub tool `skill_read` (with `skill` slug/name) to load its full `SKILL.md` instructions on demand, or `skill_list` / `skill_files` to inspect bundled files.\n\
             For skills with scripts, `skill_read` and `skill_files` return read-only absolute paths inside Legato's capability library that you may execute via your shell.\n\n",
        );
        for sk in skills {
            let one_line = sk
                .description
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let script_badge = if sk.scripts.is_empty() {
                String::new()
            } else {
                format!(" [{} script(s)]", sk.scripts.len())
            };
            out.push_str(&format!("- `{}` ({}){}: {}\n", sk.slug, sk.name, script_badge, one_line));
        }
        Some(out)
    }

    /// JSON tool definitions exposed by Legato MCP Hub for progressive Skill disclosure.
    pub fn built_in_skill_tool_defs() -> Vec<Value> {
        vec![
            json!({
                "name": "skill_list",
                "description": "List all Legato-managed Skills active for this run (name, slug, one-line description, read-only directory path, and script summary).",
                "inputSchema": {
                    "type": "object",
                    "properties": {}
                }
            }),
            json!({
                "name": "skill_read",
                "description": "Read the full SKILL.md instructions and metadata (including read-only absolute paths to any bundled executable scripts) for a specific Legato-managed Skill.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "skill": {
                            "type": "string",
                            "description": "Skill slug or name from `skill_list` or the Legato Managed Skills prompt section."
                        }
                    },
                    "required": ["skill"]
                }
            }),
            json!({
                "name": "skill_files",
                "description": "List all supporting files/scripts inside a Legato-managed Skill directory (with read-only absolute paths), or read one supporting text file by relative `path`.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "skill": {
                            "type": "string",
                            "description": "Skill slug or name."
                        },
                        "path": {
                            "type": "string",
                            "description": "Optional relative path inside the skill directory to read as UTF-8 text."
                        }
                    },
                    "required": ["skill"]
                }
            }),
        ]
    }

    /// Execute one of `skill_list` / `skill_read` / `skill_files` scoped strictly to `active_skills`.
    pub fn execute_skill_tool(
        tool_name: &str,
        args: &Value,
        active_skills: &[ActiveRunSkill],
    ) -> Result<Value, (i32, String)> {
        match tool_name {
            "skill_list" => {
                let items: Vec<Value> = active_skills
                    .iter()
                    .map(|sk| {
                        json!({
                            "slug": sk.slug,
                            "name": sk.name,
                            "description": sk.description,
                            "root_path": sk.root_path.display().to_string(),
                            "has_scripts": !sk.scripts.is_empty(),
                            "scripts": sk.scripts.iter().map(|s| json!({
                                "relative_path": s.relative_path,
                                "absolute_path": s.absolute_path,
                                "kind": s.kind,
                                "executable": s.executable
                            })).collect::<Vec<_>>(),
                            "files_count": sk.files_count
                        })
                    })
                    .collect();
                let encoded = serde_json::to_string_pretty(&json!({ "skills": items }))
                    .unwrap_or_else(|_| "{\"skills\":[]}".to_owned());
                Ok(json!({ "content": [{ "type": "text", "text": encoded }] }))
            }
            "skill_read" => {
                let query = args
                    .get("skill")
                    .or_else(|| args.get("name"))
                    .or_else(|| args.get("slug"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| (-32602, "missing required argument `skill`".to_owned()))?;
                let sk = find_active_skill(active_skills, query).ok_or_else(|| {
                    (
                        -32602,
                        format!("skill '{query}' is not active in this run; call `skill_list` first"),
                    )
                })?;
                let body = read_skill_text_file(&sk.root_path, "SKILL.md")
                    .map_err(|e| (-32000, e))?;
                let inspected = inspect_skill_dir(&sk.root_path).ok();
                let payload = json!({
                    "slug": sk.slug,
                    "name": sk.name,
                    "description": sk.description,
                    "root_path": sk.root_path.display().to_string(),
                    "skill_md_path": sk.skill_md_path.display().to_string(),
                    "read_only": true,
                    "scripts": sk.scripts,
                    "files": inspected.map(|i| i.files).unwrap_or_default(),
                    "content": body
                });
                let encoded = serde_json::to_string_pretty(&payload).unwrap_or_default();
                Ok(json!({ "content": [{ "type": "text", "text": encoded }] }))
            }
            "skill_files" => {
                let query = args
                    .get("skill")
                    .or_else(|| args.get("name"))
                    .or_else(|| args.get("slug"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| (-32602, "missing required argument `skill`".to_owned()))?;
                let sk = find_active_skill(active_skills, query).ok_or_else(|| {
                    (
                        -32602,
                        format!("skill '{query}' is not active in this run; call `skill_list` first"),
                    )
                })?;
                if let Some(rel) = args
                    .get("path")
                    .or_else(|| args.get("relative_path"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let abs = resolve_safe_relative_path(&sk.root_path, rel)
                        .map_err(|e| (-32602, e))?;
                    let content = read_skill_text_file(&sk.root_path, rel)
                        .map_err(|e| (-32602, e))?;
                    let payload = json!({
                        "skill": sk.slug,
                        "relative_path": rel,
                        "absolute_path": abs.display().to_string(),
                        "read_only": true,
                        "content": content
                    });
                    let encoded = serde_json::to_string_pretty(&payload).unwrap_or_default();
                    Ok(json!({ "content": [{ "type": "text", "text": encoded }] }))
                } else {
                    let inspected = inspect_skill_dir(&sk.root_path)
                        .map_err(|e| (-32000, format!("failed listing skill files: {e}")))?;
                    let payload = json!({
                        "skill": sk.slug,
                        "root_path": sk.root_path.display().to_string(),
                        "read_only": true,
                        "scripts": inspected.scripts,
                        "files": inspected.files
                    });
                    let encoded = serde_json::to_string_pretty(&payload).unwrap_or_default();
                    Ok(json!({ "content": [{ "type": "text", "text": encoded }] }))
                }
            }
            other => Err((-32601, format!("unknown built-in skill tool '{other}'"))),
        }
    }

    /// Expose all globally enabled skills when `legato mcp` runs standalone without `--run`.
    pub fn global_active_skills(&self) -> Vec<ActiveRunSkill> {
        let mut out = Vec::new();
        for rec in self.config_store.list_records() {
            if !rec.enabled || rec.scope != McpCapabilityScope::Global {
                continue;
            }
            let root_path = self.config_store.skill_dir(&rec.slug);
            let skill_md_path = root_path.join("SKILL.md");
            if !skill_md_path.is_file() {
                continue;
            }
            let inspected = inspect_skill_dir(&root_path).ok();
            out.push(ActiveRunSkill {
                id: rec.id,
                slug: rec.slug,
                name: rec.name,
                description: rec.description,
                root_path,
                skill_md_path,
                scripts: inspected.as_ref().map(|i| i.scripts.clone()).unwrap_or_default(),
                files_count: inspected.as_ref().map(|i| i.files.len()).unwrap_or(1),
            });
        }
        out
    }

    // -----------------------------------------------------------------------
    // Internal helpers
    // -----------------------------------------------------------------------

    fn require_record(&self, skill_id: &str) -> Result<SkillRecord, RpcError> {
        self.config_store
            .get_record(skill_id)
            .or_else(|| self.config_store.get_by_slug(skill_id))
            .ok_or_else(|| {
                RpcError::new(ErrorCode::NotFound, format!("skill '{skill_id}' not found"))
            })
    }

    fn build_live_view(
        &self,
        rec: &SkillRecord,
        workspace_root: Option<&Path>,
        user_home_override: Option<&Path>,
    ) -> SkillView {
        let records = self.config_store.list_records();
        let native_entries = scan_native_skills(&records, workspace_root, user_home_override);
        let (sync_state, source_diverged) = classify_legato_skill_sync(rec, &native_entries);
        self.config_store
            .build_view(rec, sync_state, source_diverged)
    }
}

fn find_active_skill<'a>(skills: &'a [ActiveRunSkill], query: &str) -> Option<&'a ActiveRunSkill> {
    let q = query.trim().trim_start_matches('$');
    skills
        .iter()
        .find(|s| s.slug.eq_ignore_ascii_case(q) || s.name.eq_ignore_ascii_case(q))
        .or_else(|| {
            let norm = sanitize_skill_slug(q);
            skills.iter().find(|s| s.slug == norm)
        })
}

#[allow(clippy::too_many_arguments)]
async fn stage_skill_source(
    source_kind: SkillSourceKind,
    path: Option<&str>,
    zip_path: Option<&str>,
    git_url: Option<&str>,
    git_ref: Option<&str>,
    git_subdir: Option<&str>,
    name: Option<&str>,
    description: Option<&str>,
    content_md: Option<&str>,
) -> Result<StagedSkill, RpcError> {
    let temp = tempfile::tempdir().map_err(|e| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("failed creating staging dir: {e}"),
        )
    })?;
    let stage_root = temp.path().join("staged");
    fs::create_dir_all(&stage_root).map_err(|e| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("failed creating staging subdir: {e}"),
        )
    })?;

    match source_kind {
        SkillSourceKind::CreatedInLegato => {
            let md = if let Some(raw) = content_md.map(str::trim).filter(|s| !s.is_empty()) {
                raw.to_owned()
            } else {
                let n = name
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        RpcError::new(
                            ErrorCode::InvalidParams,
                            "Creating a skill requires `name` (or full `content_md` with frontmatter)",
                        )
                    })?;
                let d = description
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        RpcError::new(
                            ErrorCode::InvalidParams,
                            "Creating a skill requires `description` (or full `content_md` with frontmatter)",
                        )
                    })?;
                render_starter_skill_md(n, d, None)
            };
            fs::write(stage_root.join("SKILL.md"), md).map_err(|e| {
                RpcError::new(ErrorCode::InternalError, format!("failed writing SKILL.md: {e}"))
            })?;
            let inspected = inspect_skill_dir(&stage_root)
                .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;
            Ok(StagedSkill {
                _temp: temp,
                root: stage_root,
                inspected,
                source_path: None,
                git_url: None,
                git_ref: None,
                git_subdir: None,
                git_commit: None,
            })
        }
        SkillSourceKind::LocalDir
        | SkillSourceKind::NativeImport
        | SkillSourceKind::ProjectSkill => {
            let raw_path = path
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    RpcError::new(ErrorCode::InvalidParams, "missing local skill `path`")
                })?;
            let p = PathBuf::from(raw_path);
            if p.is_file() {
                fs::copy(&p, stage_root.join("SKILL.md")).map_err(|e| {
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        format!("failed reading skill file '{}': {e}", p.display()),
                    )
                })?;
            } else if p.is_dir() {
                let root = locate_skill_root(&p)
                    .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e))?;
                copy_dir_contents(&root, &stage_root).map_err(|e| {
                    RpcError::new(
                        ErrorCode::InternalError,
                        format!("failed copying skill dir '{}': {e}", root.display()),
                    )
                })?;
            } else {
                return Err(RpcError::new(
                    ErrorCode::NotFound,
                    format!("skill path '{}' does not exist", p.display()),
                ));
            }
            let inspected = inspect_skill_dir(&stage_root)
                .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;
            Ok(StagedSkill {
                _temp: temp,
                root: stage_root,
                inspected,
                source_path: Some(raw_path.to_owned()),
                git_url: None,
                git_ref: None,
                git_subdir: None,
                git_commit: None,
            })
        }
        SkillSourceKind::LocalFile => {
            let raw_path = path
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    RpcError::new(ErrorCode::InvalidParams, "missing `path` to SKILL.md file")
                })?;
            let p = PathBuf::from(raw_path);
            if !p.is_file() {
                return Err(RpcError::new(
                    ErrorCode::NotFound,
                    format!("skill file '{}' does not exist", p.display()),
                ));
            }
            fs::copy(&p, stage_root.join("SKILL.md")).map_err(|e| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed reading '{}': {e}", p.display()),
                )
            })?;
            let inspected = inspect_skill_dir(&stage_root)
                .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;
            Ok(StagedSkill {
                _temp: temp,
                root: stage_root,
                inspected,
                source_path: Some(raw_path.to_owned()),
                git_url: None,
                git_ref: None,
                git_subdir: None,
                git_commit: None,
            })
        }
        SkillSourceKind::Zip => {
            let raw_zip = zip_path
                .or(path)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    RpcError::new(ErrorCode::InvalidParams, "missing `zip_path` for zip install")
                })?;
            let zp = PathBuf::from(raw_zip);
            if !zp.is_file() {
                return Err(RpcError::new(
                    ErrorCode::NotFound,
                    format!("zip archive '{}' does not exist", zp.display()),
                ));
            }
            let unpacked = temp.path().join("unzipped");
            extract_zip_safely(&zp, &unpacked)
                .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e))?;
            let found_root = locate_skill_root(&unpacked)
                .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e))?;
            copy_dir_contents(&found_root, &stage_root).map_err(|e| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed staging extracted zip skill: {e}"),
                )
            })?;
            let inspected = inspect_skill_dir(&stage_root)
                .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;
            Ok(StagedSkill {
                _temp: temp,
                root: stage_root,
                inspected,
                source_path: Some(raw_zip.to_owned()),
                git_url: None,
                git_ref: None,
                git_subdir: None,
                git_commit: None,
            })
        }
        SkillSourceKind::Git => {
            let raw_url = git_url
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    RpcError::new(ErrorCode::InvalidParams, "missing `git_url` for Git install")
                })?;
            let (repo_url, resolved_ref, resolved_subdir) =
                normalize_git_source(raw_url, git_ref, git_subdir);

            let clone_dir = temp.path().join("repo");
            let mut cmd = Command::new("git");
            cmd.arg("clone").arg("--depth").arg("1");
            if let Some(ref br) = resolved_ref {
                cmd.arg("--branch").arg(br);
            }
            cmd.arg(&repo_url).arg(&clone_dir);
            cmd.env("GIT_TERMINAL_PROMPT", "0");

            let output = tokio::time::timeout(std::time::Duration::from_secs(60), cmd.output())
                .await
                .map_err(|_| RpcError::new(ErrorCode::InternalError, "git clone timed out"))?
                .map_err(|e| {
                    RpcError::new(
                        ErrorCode::InternalError,
                        format!("failed to launch git clone: {e}"),
                    )
                })?;

            if !output.status.success() {
                // Retry full clone + checkout if `resolved_ref` was a commit SHA rather than branch/tag.
                if let Some(ref target_ref) = resolved_ref {
                    let _ = fs::remove_dir_all(&clone_dir);
                    let full = Command::new("git")
                        .args(["clone", &repo_url])
                        .arg(&clone_dir)
                        .env("GIT_TERMINAL_PROMPT", "0")
                        .output()
                        .await
                        .map_err(|e| {
                            RpcError::new(
                                ErrorCode::InternalError,
                                format!("git clone fallback failed: {e}"),
                            )
                        })?;
                    if !full.status.success() {
                        let stderr = String::from_utf8_lossy(&full.stderr);
                        return Err(RpcError::new(
                            ErrorCode::InvalidParams,
                            format!("git clone failed: {}", stderr.trim()),
                        ));
                    }
                    let co = Command::new("git")
                        .current_dir(&clone_dir)
                        .args(["checkout", target_ref])
                        .output()
                        .await
                        .map_err(|e| {
                            RpcError::new(
                                ErrorCode::InternalError,
                                format!("git checkout failed: {e}"),
                            )
                        })?;
                    if !co.status.success() {
                        let stderr = String::from_utf8_lossy(&co.stderr);
                        return Err(RpcError::new(
                            ErrorCode::InvalidParams,
                            format!("git checkout '{target_ref}' failed: {}", stderr.trim()),
                        ));
                    }
                } else {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        format!("git clone failed: {}", stderr.trim()),
                    ));
                }
            }

            let rev_out = Command::new("git")
                .current_dir(&clone_dir)
                .args(["rev-parse", "HEAD"])
                .output()
                .await
                .ok();
            let git_commit = rev_out
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                .filter(|s| !s.is_empty());

            let search_dir = if let Some(ref sub) = resolved_subdir {
                resolve_safe_relative_path(&clone_dir, sub)
                    .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e))?
            } else {
                clone_dir.clone()
            };
            if !search_dir.is_dir() {
                return Err(RpcError::new(
                    ErrorCode::NotFound,
                    format!(
                        "git subdirectory '{}' not found in repository",
                        resolved_subdir.as_deref().unwrap_or("")
                    ),
                ));
            }
            let found_root = locate_skill_root(&search_dir)
                .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e))?;
            copy_dir_contents(&found_root, &stage_root).map_err(|e| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed staging git skill: {e}"),
                )
            })?;
            let inspected = inspect_skill_dir(&stage_root)
                .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;

            Ok(StagedSkill {
                _temp: temp,
                root: stage_root,
                inspected,
                source_path: None,
                git_url: Some(repo_url),
                git_ref: resolved_ref,
                git_subdir: resolved_subdir,
                git_commit,
            })
        }
    }
}
