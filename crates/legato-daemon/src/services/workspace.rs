use std::path::PathBuf;
use std::sync::Arc;

use legato_db::{EffectScope, ExternalOperation, Store};
use legato_protocol::{
    ErrorCode, ForgeContextItem, GitCommitParams, GitCommitResult, GitDiffParams, GitDiffResult,
    GitFetchForgeParams, GitGenerateCommitParams, GitGenerateCommitResult, GitPushParams,
    GitPushResult, GitStageParams, GitStatusParams, GitStatusSummary, GitTurnDiffParams,
    GitTurnDiffResult, IsolationMode, Project, ProjectCreateParams, PushEvent, RpcError, RunShape,
    RunStartParams, RunStartResult, SnapshotListResult, SnapshotRestoreResult, SpotlightStatus,
    TerminalBlock, TerminalListResult, TerminalRunParams, TerminalTroubleshootParams, Workspace,
    WorkspaceCreateParams, WorkspaceGetHarnessPermissionsParams,
    WorkspaceGetHarnessPermissionsResult, WorkspaceListFilesParams, WorkspaceListFilesResult,
    WorkspaceListResult, WorkspaceOpenExternalParams, WorkspaceOpenExternalResult,
    WorkspaceReadFileParams, WorkspaceReadFileResult, WorkspaceSetHarnessPermissionParams,
    WorkspaceSetHarnessPermissionResult, WorkspaceWriteFileParams, WorkspaceWriteFileResult,
    WorktreeSpotlightEnableParams, WorktreeSpotlightWorkspaceParams,
};

use crate::execution::engine::RunEngine;
use crate::execution::git_ops::{
    git_commit, git_diff_file, git_fetch_forge_context, git_generate_commit_message, git_push,
    git_stage_paths, git_status,
};
use crate::execution::isolation::{
    compute_turn_or_session_diff, disable_spotlight, enable_spotlight, open_in_external_editor,
    read_safe_workspace_file_with_meta, restore_snapshot, spotlight_status,
    write_safe_workspace_file_checked,
};
use crate::execution::terminal::{TerminalManager, redact_secrets};
use crate::infra::EventPublisher;
use crate::infra::sandbox::list_safe_workspace_files;

/// Workspace, project, safe file I/O, snapshots, Git operations, Spotlight mirror, and terminal blocks.
#[derive(Debug, Clone)]
pub struct WorkspaceService {
    store: Store,
    home_dir: PathBuf,
    publisher: EventPublisher,
    terminals: Arc<TerminalManager>,
    run_engine: Arc<RunEngine>,
}

impl WorkspaceService {
    #[must_use]
    pub fn new(
        store: Store,
        home_dir: PathBuf,
        publisher: EventPublisher,
        terminals: Arc<TerminalManager>,
        run_engine: Arc<RunEngine>,
    ) -> Self {
        Self {
            store,
            home_dir,
            publisher,
            terminals,
            run_engine,
        }
    }

    pub async fn list(&self) -> Result<WorkspaceListResult, RpcError> {
        self.store
            .run_read(|s| {
                let workspaces = s.list_workspaces()?;
                let projects = s.list_projects(None)?;
                Ok(WorkspaceListResult {
                    workspaces,
                    projects,
                })
            })
            .await
            .map_err(RpcError::from)
    }

    pub async fn create(&self, params: WorkspaceCreateParams) -> Result<Workspace, RpcError> {
        if params.name.trim().is_empty() || params.root_path.trim().is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "workspace name and root_path are required",
            ));
        }
        self.store
            .run_write(move |s| {
                s.create_workspace(
                    &params.name,
                    &params.root_path,
                    params.mode,
                    params.default_isolation,
                )
            })
            .await
            .map_err(RpcError::from)
    }

    pub async fn create_project(&self, params: ProjectCreateParams) -> Result<Project, RpcError> {
        self.store
            .run_write(move |s| {
                s.create_project(
                    &params.workspace_id,
                    &params.name,
                    &params.path,
                    params.git_remote.as_deref(),
                    params.default_branch.as_deref(),
                )
            })
            .await
            .map_err(RpcError::from)
    }

    pub async fn get_harness_permissions(
        &self,
        params: WorkspaceGetHarnessPermissionsParams,
    ) -> Result<WorkspaceGetHarnessPermissionsResult, RpcError> {
        let permissions = self
            .store
            .run_read(move |s| {
                s.list_workspace_harness_permissions(&params.workspace_id, params.context_kind)
            })
            .await
            .map_err(RpcError::from)?;
        Ok(WorkspaceGetHarnessPermissionsResult { permissions })
    }

    pub async fn set_harness_permission(
        &self,
        params: WorkspaceSetHarnessPermissionParams,
    ) -> Result<WorkspaceSetHarnessPermissionResult, RpcError> {
        if params.workspace_id.trim().is_empty() || params.agent_id.trim().is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "workspace_id and agent_id are required",
            ));
        }
        let permission = self
            .store
            .run_write(move |s| {
                s.upsert_workspace_harness_permission(
                    &params.workspace_id,
                    params.context_kind,
                    &params.agent_id,
                    &params.selection,
                    params.smart_risk_assist,
                )
            })
            .await
            .map_err(RpcError::from)?;
        Ok(WorkspaceSetHarnessPermissionResult { permission })
    }

    async fn workspace_root(&self, workspace_id: &str) -> Result<PathBuf, RpcError> {
        let wid = workspace_id.to_owned();
        let ws = self
            .store
            .run_read(move |s| s.get_workspace(&wid))
            .await
            .map_err(RpcError::from)?;
        Ok(PathBuf::from(ws.root_path))
    }

    pub async fn resolve_workspace_or_worktree(
        &self,
        workspace_id: &str,
        worktree_path: Option<&str>,
    ) -> Result<PathBuf, RpcError> {
        if let Some(wt) = worktree_path {
            let wt_path = PathBuf::from(wt);
            let managed_wt = self.home_dir.join("worktrees");
            let managed_sb = self.home_dir.join("sandboxes");
            if wt_path.is_dir()
                && (wt_path.starts_with(&managed_wt) || wt_path.starts_with(&managed_sb))
            {
                return Ok(wt_path);
            }
        }
        self.workspace_root(workspace_id).await
    }

    pub async fn list_files(
        &self,
        params: WorkspaceListFilesParams,
    ) -> Result<WorkspaceListFilesResult, RpcError> {
        let root = self.workspace_root(&params.workspace_id).await?;
        let query = params.query;
        let limit = usize::try_from(params.limit.unwrap_or(50)).unwrap_or(50);
        let files = tokio::task::spawn_blocking(move || {
            list_safe_workspace_files(&root, query.as_deref(), limit)
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;
        Ok(WorkspaceListFilesResult { files })
    }

    pub async fn read_file(
        &self,
        params: WorkspaceReadFileParams,
    ) -> Result<WorkspaceReadFileResult, RpcError> {
        let base = self
            .resolve_workspace_or_worktree(&params.workspace_id, params.worktree_path.as_deref())
            .await?;
        let rel = params.rel_path.clone();
        let (content, mtime_ms) =
            tokio::task::spawn_blocking(move || read_safe_workspace_file_with_meta(&base, &rel))
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        Ok(WorkspaceReadFileResult {
            rel_path: params.rel_path,
            content,
            mtime_ms,
        })
    }

    pub async fn write_file(
        &self,
        params: WorkspaceWriteFileParams,
    ) -> Result<WorkspaceWriteFileResult, RpcError> {
        let base = self
            .resolve_workspace_or_worktree(&params.workspace_id, params.worktree_path.as_deref())
            .await?;
        let rel = params.rel_path.clone();
        let body = params.content;
        let expected_mtime = params.expected_mtime_ms;
        let (bytes_written, mtime_ms) = tokio::task::spawn_blocking(move || {
            write_safe_workspace_file_checked(&base, &rel, &body, expected_mtime)
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        Ok(WorkspaceWriteFileResult {
            rel_path: params.rel_path,
            bytes_written,
            mtime_ms,
        })
    }

    pub async fn open_external(
        &self,
        params: WorkspaceOpenExternalParams,
    ) -> Result<WorkspaceOpenExternalResult, RpcError> {
        let base = self
            .resolve_workspace_or_worktree(&params.workspace_id, params.worktree_path.as_deref())
            .await?;
        let target = match &params.rel_path {
            Some(rel) if !rel.trim().is_empty() => base.join(rel),
            _ => base,
        };
        let target_str = target.display().to_string();
        let editor = params.editor;
        let line = params.line;
        let launched =
            tokio::task::spawn_blocking(move || open_in_external_editor(editor, &target, line))
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        Ok(WorkspaceOpenExternalResult {
            launched,
            target_path: target_str,
        })
    }

    pub async fn list_snapshots(&self, thread_id: &str) -> Result<SnapshotListResult, RpcError> {
        let tid = thread_id.to_owned();
        let snapshots = self
            .store
            .run_read(move |s| s.list_snapshots(&tid))
            .await
            .map_err(RpcError::from)?;
        Ok(SnapshotListResult { snapshots })
    }

    pub async fn restore_snapshot(
        &self,
        snapshot_id: String,
    ) -> Result<SnapshotRestoreResult, RpcError> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || restore_snapshot(&store, &snapshot_id))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    pub async fn git_status(&self, params: GitStatusParams) -> Result<GitStatusSummary, RpcError> {
        let root = self.workspace_root(&params.workspace_id).await?;
        tokio::task::spawn_blocking(move || git_status(&root))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    pub async fn git_diff(&self, params: GitDiffParams) -> Result<GitDiffResult, RpcError> {
        let root = self.workspace_root(&params.workspace_id).await?;
        let path = params.path;
        let staged = params.staged;
        tokio::task::spawn_blocking(move || git_diff_file(&root, &path, staged))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    pub async fn git_stage(&self, params: GitStageParams) -> Result<GitStatusSummary, RpcError> {
        let root = self.workspace_root(&params.workspace_id).await?;
        let paths = params.paths;
        let stage = params.stage;
        tokio::task::spawn_blocking(move || git_stage_paths(&root, &paths, stage))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    pub async fn git_generate_commit(
        &self,
        params: GitGenerateCommitParams,
    ) -> Result<GitGenerateCommitResult, RpcError> {
        let root = self.workspace_root(&params.workspace_id).await?;
        tokio::task::spawn_blocking(move || git_generate_commit_message(&root))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    pub async fn git_commit(&self, params: GitCommitParams) -> Result<GitCommitResult, RpcError> {
        let root = self.workspace_root(&params.workspace_id).await?;
        let msg = params.message;
        tokio::task::spawn_blocking(move || git_commit(&root, &msg))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    pub async fn git_push(&self, params: GitPushParams) -> Result<GitPushResult, RpcError> {
        let root = self.workspace_root(&params.workspace_id).await?;
        let remote = params.remote;
        let branch = params.branch;
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            crate::execution::external_effects::dispatch(
                &store,
                EffectScope::Workspace(&params.workspace_id),
                ExternalOperation::GitPush,
                |key| git_push(&root, remote.as_deref(), branch.as_deref(), key),
            )
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    pub async fn git_fetch_forge(
        &self,
        params: GitFetchForgeParams,
    ) -> Result<ForgeContextItem, RpcError> {
        let root = self.workspace_root(&params.workspace_id).await?;
        let kind = params.kind;
        let number = params.number;
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            crate::execution::external_effects::dispatch(
                &store,
                EffectScope::Workspace(&params.workspace_id),
                ExternalOperation::ForgeRead,
                |_| git_fetch_forge_context(&root, kind, &number),
            )
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    pub async fn terminal_run(&self, params: TerminalRunParams) -> Result<TerminalBlock, RpcError> {
        let root = self.workspace_root(&params.workspace_id).await?;
        self.terminals
            .run_command(
                self.store.clone(),
                params.workspace_id,
                root,
                params.command,
            )
            .await
    }

    pub async fn terminal_list(&self, workspace_id: &str) -> TerminalListResult {
        let blocks = self.terminals.list_blocks(workspace_id).await;
        TerminalListResult { blocks }
    }

    pub async fn terminal_troubleshoot(
        &self,
        params: TerminalTroubleshootParams,
    ) -> Result<RunStartResult, RpcError> {
        let block = self.terminals.get_block(&params.block_id).await?;
        let redacted_cmd = redact_secrets(&block.command);
        let redacted_output = redact_secrets(&block.output);
        let tail: String = redacted_output
            .chars()
            .rev()
            .take(4_000)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let note = params
            .extra_note
            .filter(|s| !s.trim().is_empty())
            .map(|s| format!("\nAdditional context: {s}\n"))
            .unwrap_or_default();
        let prompt = format!(
            "Troubleshoot the following failed terminal command and suggest a concrete fix.\n\n\
             Command: `{redacted_cmd}`\nExit code: {}\n{note}\nOutput (secrets redacted):\n```\n{tail}\n```",
            block.exit_code.unwrap_or(-1)
        );
        self.run_engine
            .start_run(RunStartParams {
                board_enabled: None,
                drawing: None,
                title_input: None,
                thread_id: params.thread_id,
                prompt,
                shape: RunShape::Single,
                agents: vec![params.agent],
                isolation_mode: IsolationMode::DirectSnapshot,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                references: vec![],
                excluded_memory_ids: Vec::new(),
                sandbox_auto_allow: None,
                auto_verify: None,
                verify_command: None,
            })
            .await
    }

    pub async fn git_turn_diff(
        &self,
        params: GitTurnDiffParams,
    ) -> Result<GitTurnDiffResult, RpcError> {
        let root = self.workspace_root(&params.workspace_id).await?;
        let run_id = params.run_id;
        let scope = params.scope;
        tokio::task::spawn_blocking(move || {
            compute_turn_or_session_diff(&root, run_id.as_deref(), scope)
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    pub async fn spotlight_status(
        &self,
        params: WorktreeSpotlightWorkspaceParams,
    ) -> Result<SpotlightStatus, RpcError> {
        let home = self.home_dir.clone();
        let wid = params.workspace_id;
        tokio::task::spawn_blocking(move || spotlight_status(&home, &wid))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))
    }

    pub async fn spotlight_enable(
        &self,
        params: WorktreeSpotlightEnableParams,
    ) -> Result<SpotlightStatus, RpcError> {
        let main_root = self.workspace_root(&params.workspace_id).await?;
        let (wt_path, lease_id, label) = if let Some(lid) = params.lease_id.clone() {
            let lid_c = lid.clone();
            let lease = self
                .store
                .run_read(move |s| s.get_worktree_lease(&lid_c))
                .await
                .map_err(RpcError::from)?;
            (
                PathBuf::from(lease.worktree_path),
                Some(lid),
                params.label.or(lease.strategy_summary),
            )
        } else if let Some(raw_wt) = params.worktree_path.clone() {
            let wt = self
                .resolve_workspace_or_worktree(&params.workspace_id, Some(&raw_wt))
                .await?;
            (wt, None, params.label)
        } else {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "worktree.spotlight_enable requires lease_id or worktree_path",
            ));
        };

        let home = self.home_dir.clone();
        let wid = params.workspace_id.clone();
        let status = tokio::task::spawn_blocking(move || {
            enable_spotlight(
                &home,
                &wid,
                &main_root,
                &wt_path,
                lease_id.as_deref(),
                label.as_deref(),
            )
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        self.publisher
            .emit(PushEvent::SpotlightChanged(status.clone()));
        Ok(status)
    }

    pub async fn spotlight_disable(
        &self,
        params: WorktreeSpotlightWorkspaceParams,
    ) -> Result<SpotlightStatus, RpcError> {
        let main_root = self.workspace_root(&params.workspace_id).await?;
        let home = self.home_dir.clone();
        let wid = params.workspace_id.clone();
        let status =
            tokio::task::spawn_blocking(move || disable_spotlight(&home, &wid, &main_root))
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        self.publisher
            .emit(PushEvent::SpotlightChanged(status.clone()));
        Ok(status)
    }

    /// Pack text files from a workspace into a bounded Markdown digest for CLI `legato pack`.
    pub async fn pack(
        &self,
        params: legato_protocol::WorkspacePackParams,
    ) -> Result<legato_protocol::WorkspacePackResult, RpcError> {
        let root = if let Some(wid) = params.workspace_id.as_deref() {
            self.workspace_root(wid).await?
        } else if let Some(rp) = params.root_path.as_deref() {
            PathBuf::from(rp)
        } else {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "workspace.pack requires workspace_id or root_path",
            ));
        };
        let max_bytes = params
            .max_bytes
            .unwrap_or(128 * 1024)
            .clamp(4096, 1024 * 1024);
        let root_clone = root.clone();
        tokio::task::spawn_blocking(move || pack_workspace_markdown(&root_clone, max_bytes))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    pub async fn list_worktree_leases(
        &self,
        params: legato_protocol::WorktreeListLeasesParams,
    ) -> Result<legato_protocol::WorktreeListLeasesResult, RpcError> {
        let leases = self
            .store
            .run_read(move |s| {
                let all = s.list_all_worktree_leases()?;
                if let Some(wid) = params.workspace_id.as_deref()
                    && let Ok(ws) = s.get_workspace(wid)
                {
                    return Ok(all
                        .into_iter()
                        .filter(|l| l.repo_root == ws.root_path)
                        .collect());
                }
                Ok(all)
            })
            .await
            .map_err(RpcError::from)?;
        Ok(legato_protocol::WorktreeListLeasesResult { leases })
    }
}

fn pack_workspace_markdown(
    root: &std::path::Path,
    max_bytes: usize,
) -> Result<legato_protocol::WorkspacePackResult, RpcError> {
    if !root.is_dir() {
        return Err(RpcError::new(
            ErrorCode::NotFound,
            format!("directory not found: {}", root.display()),
        ));
    }
    let mut out = format!("# Legato Workspace Pack: {}\n\n", root.display());
    let mut files_included = 0usize;
    let mut truncated = false;
    let walker = ignore::WalkBuilder::new(root)
        .hidden(true)
        .git_ignore(true)
        .max_depth(Some(8))
        .build();
    for entry in walker.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Ok(rel) = p.strip_prefix(root) else {
            continue;
        };
        let rel_str = rel.display().to_string();
        if rel_str.contains("node_modules") || rel_str.contains("target/") {
            continue;
        }
        let Ok(bytes) = std::fs::read(p) else {
            continue;
        };
        if bytes.len() > 64 * 1024 || bytes.contains(&0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let section = format!("## `{rel_str}`\n```\n{text}\n```\n\n");
        if out.len() + section.len() > max_bytes {
            truncated = true;
            break;
        }
        out.push_str(&section);
        files_included += 1;
    }
    Ok(legato_protocol::WorkspacePackResult {
        root_path: root.display().to_string(),
        files_included,
        truncated,
        packed_markdown: out,
    })
}
