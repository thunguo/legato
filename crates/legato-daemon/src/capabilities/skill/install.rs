use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use legato_protocol::{
    ErrorCode, McpCapabilityScope, PushEvent, RpcError, SkillInstallParams, SkillInstallResult,
    SkillPreviewParams, SkillPreviewResult, SkillSourceKind, SkillUpdateParams, SkillUpdateResult,
};
use tokio::process::Command;
use uuid::Uuid;

use super::store::{
    SkillRecord, copy_dir_contents, extract_zip_safely, inspect_skill_dir, locate_skill_root,
    normalize_git_source, render_starter_skill_md, replace_skill_dir_readonly,
    resolve_safe_relative_path,
};
use super::{SkillHub, StagedSkill};

impl SkillHub {
    // Preview & Install (All 6 Sources)
    // -----------------------------------------------------------------------

    pub async fn preview(
        &self,
        params: SkillPreviewParams,
    ) -> Result<SkillPreviewResult, RpcError> {
        let staged = stage_skill_source(StageSkillSource {
            source_kind: params.source_kind,
            path: params.path.as_deref(),
            zip_path: params.zip_path.as_deref(),
            git_url: params.git_url.as_deref(),
            git_ref: params.git_ref.as_deref(),
            git_subdir: params.git_subdir.as_deref(),
            name: params.name.as_deref(),
            description: params.description.as_deref(),
            content_md: params.content_md.as_deref(),
        })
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
        let staged = stage_skill_source(StageSkillSource {
            source_kind: params.source_kind,
            path: params.path.as_deref(),
            zip_path: params.zip_path.as_deref(),
            git_url: params.git_url.as_deref(),
            git_ref: params.git_ref.as_deref(),
            git_subdir: params.git_subdir.as_deref(),
            name: params.name.as_deref(),
            description: params.description.as_deref(),
            content_md: params.content_md.as_deref(),
        })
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

        let store = self.config_store.clone();
        let home_override = user_home_override.map(Path::to_path_buf);
        let staged_root = staged.root.clone();
        let git_commit = staged.git_commit;
        let _temp_guard = staged._temp;
        let view = tokio::task::spawn_blocking(move || {
            let _keep_temp = _temp_guard;
            let dest_dir = store.skill_dir(&slug);
            replace_skill_dir_readonly(&staged_root, &dest_dir).map_err(|e| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!(
                        "failed to write skill directory '{}': {e}",
                        dest_dir.display()
                    ),
                )
            })?;
            store
                .record_revision(
                    &id,
                    &staged_root,
                    &rev_note,
                    &record.content_hash,
                    git_commit,
                )
                .map_err(|e| {
                    RpcError::new(
                        ErrorCode::InternalError,
                        format!("failed to record skill revision: {e}"),
                    )
                })?;
            let saved = store.upsert_record(record).map_err(|e| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed to persist skills.json: {e}"),
                )
            })?;
            Ok::<_, RpcError>(super::build_live_view_for_store(
                &store,
                &saved,
                None,
                home_override.as_deref(),
            ))
        })
        .await
        .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))??;

        self.publisher
            .emit(PushEvent::SkillStateChanged(view.clone()));

        Ok(SkillInstallResult {
            skill: view,
            warnings,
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
                stage_skill_source(StageSkillSource {
                    source_kind: SkillSourceKind::Git,
                    git_url: Some(url),
                    git_ref: rec.git_ref.as_deref(),
                    git_subdir: rec.git_subdir.as_deref(),
                    ..Default::default()
                })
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
                stage_skill_source(StageSkillSource {
                    source_kind: rec.source_kind,
                    path: Some(src),
                    ..Default::default()
                })
                .await?
            }
            SkillSourceKind::Zip => {
                let src = rec.source_path.as_deref().ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        "Zip skill has no recorded archive path to re-import from",
                    )
                })?;
                stage_skill_source(StageSkillSource {
                    source_kind: SkillSourceKind::Zip,
                    zip_path: Some(src),
                    ..Default::default()
                })
                .await?
            }
            SkillSourceKind::CreatedInLegato => {
                let view = self
                    .build_live_view_async(rec, None, user_home_override.map(Path::to_path_buf))
                    .await;
                return Ok(SkillUpdateResult {
                    skill: view,
                    updated: false,
                    previous_hash: previous_hash.clone(),
                    new_hash: previous_hash,
                    message:
                        "Skill was created locally in Legato; edit directly in the built-in editor."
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
            let view = self
                .build_live_view_async(rec, None, user_home_override.map(Path::to_path_buf))
                .await;
            return Ok(SkillUpdateResult {
                skill: view,
                updated: false,
                previous_hash,
                new_hash,
                message: "Already up to date.".to_owned(),
            });
        }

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

        let store = self.config_store.clone();
        let home_override = user_home_override.map(Path::to_path_buf);
        let staged_root = staged.root;
        let _temp_guard = staged._temp;
        let note_for_rev = note.clone();
        let new_hash_for_rev = new_hash.clone();
        let view = tokio::task::spawn_blocking(move || {
            let _keep_temp = _temp_guard;
            let dest_dir = store.skill_dir(&rec.slug);
            replace_skill_dir_readonly(&staged_root, &dest_dir).map_err(|e| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed to apply skill update: {e}"),
                )
            })?;
            store
                .record_revision(
                    &rec.id,
                    &staged_root,
                    &note_for_rev,
                    &new_hash_for_rev,
                    rec.git_commit.clone(),
                )
                .map_err(|e| {
                    RpcError::new(
                        ErrorCode::InternalError,
                        format!("failed recording update revision: {e}"),
                    )
                })?;
            let saved = store.upsert_record(rec).map_err(|e| {
                RpcError::new(ErrorCode::InternalError, format!("persist failed: {e}"))
            })?;
            Ok::<_, RpcError>(super::build_live_view_for_store(
                &store,
                &saved,
                None,
                home_override.as_deref(),
            ))
        })
        .await
        .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))??;
        self.publisher
            .emit(PushEvent::SkillStateChanged(view.clone()));

        Ok(SkillUpdateResult {
            skill: view,
            updated: true,
            previous_hash,
            new_hash,
            message: note,
        })
    }
}

#[derive(Default)]
struct StageSkillSource<'a> {
    source_kind: SkillSourceKind,
    path: Option<&'a str>,
    zip_path: Option<&'a str>,
    git_url: Option<&'a str>,
    git_ref: Option<&'a str>,
    git_subdir: Option<&'a str>,
    name: Option<&'a str>,
    description: Option<&'a str>,
    content_md: Option<&'a str>,
}

async fn stage_skill_source(src: StageSkillSource<'_>) -> Result<StagedSkill, RpcError> {
    let StageSkillSource {
        source_kind,
        path,
        zip_path,
        git_url,
        git_ref,
        git_subdir,
        name,
        description,
        content_md,
    } = src;
    if source_kind != SkillSourceKind::Git {
        let path_owned = path.map(str::to_owned);
        let zip_owned = zip_path.map(str::to_owned);
        let name_owned = name.map(str::to_owned);
        let desc_owned = description.map(str::to_owned);
        let content_owned = content_md.map(str::to_owned);
        return tokio::task::spawn_blocking(move || {
            stage_local_skill_source_sync(
                source_kind,
                path_owned.as_deref(),
                zip_owned.as_deref(),
                name_owned.as_deref(),
                desc_owned.as_deref(),
                content_owned.as_deref(),
            )
        })
        .await
        .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
    }

    let raw_url = git_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            RpcError::new(
                ErrorCode::InvalidParams,
                "missing `git_url` for Git install",
            )
        })?;
    let (repo_url, resolved_ref, resolved_subdir) =
        normalize_git_source(raw_url, git_ref, git_subdir);

    let (temp, stage_root, clone_dir) = tokio::task::spawn_blocking(|| {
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
        let clone_dir = temp.path().join("repo");
        Ok::<_, RpcError>((temp, stage_root, clone_dir))
    })
    .await
    .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))??;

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
            let rm_dir = clone_dir.clone();
            let _ = tokio::task::spawn_blocking(move || {
                crate::infra::sandbox::safe_remove_temp_dir(&rm_dir)
            })
            .await;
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

    tokio::task::spawn_blocking(move || {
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
    })
    .await
    .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?
}

fn stage_local_skill_source_sync(
    source_kind: SkillSourceKind,
    path: Option<&str>,
    zip_path: Option<&str>,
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
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("failed writing SKILL.md: {e}"),
                )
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
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        "missing `zip_path` for zip install",
                    )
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
        SkillSourceKind::Git => unreachable!("Git source handled in async stage_skill_source"),
    }
}
