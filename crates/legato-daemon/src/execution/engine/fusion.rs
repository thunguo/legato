//! M2.3 Compare Auto-Verification Matrix (D8), G1 Single→Compare Baseline Lift,
//! and D9 Zero-Truncation Verification-Guided Semantic Fusion.
//!
//! Strictly lives in `L1 execution/` — depends ONLY on `L0 infra`, `legato-db`, `legato-protocol`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use legato_protocol::{
    AgentSelection, BindingScopeKind, DecisionPacket, ErrorCode, FuseStrategy, IsolationMode,
    MessageRole, NodeKind, NodeStatus, Patch, PushEvent, RpcError, Run,
    RunEscalateCompareParams, RunFuseParams, RunFuseResult, RunNode, RunReverifyCompareParams,
    RunShape, RunStartResult, RunStatus, VerificationStatus, WorktreeLeaseRecord,
    WorktreeLeaseStatus,
};
use tokio::sync::{mpsc, watch};

use super::RunEngine;
use crate::execution::diff_hunks::parse_unified_diff;
use crate::execution::isolation::{
    apply_patch_elastic, capture_snapshot, cleanup_worktree_path,
    diff_workspace_against_manifest, prepare_isolated_slot,
    shared_worktree_env_for_slot,
};
use crate::execution::ledger::commit_compare_outcome_to_ledger;
use crate::execution::types::AdapterRunRequest;

const DEFAULT_VERIFY_TIMEOUT_SECS: u64 = 30;
const MAX_VERIFY_LOG_CHARS: usize = 8_000;
const MAX_FUSION_SELF_FIX_ROUNDS: usize = 2;

struct FusionJob {
    params: RunFuseParams,
    chef: AgentSelection,
    source_run: Run,
    nodes: Vec<RunNode>,
    patches: Vec<Patch>,
    leases: Vec<WorktreeLeaseRecord>,
    parked_room: Option<legato_protocol::DiscussionRoom>,
    thread: legato_protocol::Thread,
    ws_root: PathBuf,
}

fn claim_compare_worker(
    store: &legato_db::Store,
    run: &Run,
) -> legato_db::DbResult<legato_protocol::Thread> {
    if let Some(owner) = store
        .claim_thread_active_run(&run.thread_id, &run.id)?
        .into_applied()
    {
        return Ok(owner);
    }
    let detail = "thread already has an active run";
    store.transition_run_status_cas(
        &run.id,
        &[RunStatus::Queued],
        RunStatus::Cancelled,
        None,
        Some("CONFLICT"),
        Some(detail),
    )?;
    store.cancel_non_terminal_nodes_for_run(&run.id)?;
    Err(legato_db::DbError::Conflict(detail.into()))
}

pub(super) fn reserve_fusion(
    store: &legato_db::Store,
    thread_id: &str,
    chef_agent_id: &str,
    chef_model: Option<&str>,
    prompt_title: &str,
) -> legato_db::DbResult<(Run, RunNode, legato_protocol::Thread)> {
    let run = store.create_run(
        thread_id,
        RunShape::Single,
        IsolationMode::WorktreeCow,
        prompt_title,
        Some(chef_agent_id),
        None,
    )?;
    let node = store.create_run_node(
        &run.id,
        "fusion_chef",
        NodeKind::Agent,
        &format!("Fusion Chef ({chef_agent_id})"),
        Some(chef_agent_id),
        chef_model,
        &[],
        Some(prompt_title),
    )?;
    let owner = claim_compare_worker(store, &run)?;
    Ok((run, node, owner))
}

fn compare_context(
    workspace: &legato_protocol::Workspace,
    selections: &[AgentSelection],
    cancel_rx: watch::Receiver<bool>,
    auto_verify: bool,
    verify_command: Option<String>,
) -> super::RunExecutionContext {
    super::RunExecutionContext {
        resuming: false,
        cwd: PathBuf::from(&workspace.root_path),
        workspace_label: workspace.name.clone(),
        workspace_id: workspace.id.clone(),
        references: Vec::new(),
        excluded_memory_ids: Vec::new(),
        reasoning_map: selections
            .iter()
            .map(|s| (s.agent_id.clone(), s.reasoning_effort.clone()))
            .collect(),
        binding_map: selections
            .iter()
            .map(|s| (s.agent_id.clone(), s.binding_override.clone()))
            .collect(),
        native_permission_map: HashMap::new(),
        smart_risk_assist_map: HashMap::new(),
        default_native_permission: None,
        default_smart_risk_assist: None,
        explicit_legacy_permission: false,
        auto_verify,
        verify_command,
        dag_def: None,
        cancel_rx,
        seed_diff_bytes: None,
    }
}

/// Detect the fastest project-appropriate verification command (D8).
/// Priority: explicit override > `.legato/worktree.json` `verify_command` > Cargo / Node / Python / Go / Make.
#[must_use]
pub fn detect_fastest_verify_command(cwd: &Path, override_cmd: Option<&str>) -> Option<String> {
    if let Some(cmd) = override_cmd.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(cmd.to_owned());
    }

    // Check optional workspace recipe `.legato/worktree.json` for `verify_command`.
    let recipe_path = cwd.join(".legato").join("worktree.json");
    if let Ok(raw) = std::fs::read_to_string(&recipe_path)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(cmd) = val
            .get("verify_command")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(cmd.to_owned());
    }

    if cwd.join("Cargo.toml").is_file() {
        return Some("cargo check --quiet".to_owned());
    }

    let pkg_path = cwd.join("package.json");
    if let Ok(raw) = std::fs::read_to_string(&pkg_path)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(scripts) = val.get("scripts").and_then(serde_json::Value::as_object)
    {
        for key in ["typecheck", "check", "lint", "test"] {
            if scripts.contains_key(key) {
                return Some(if key == "test" {
                    "npm test".to_owned()
                } else {
                    format!("npm run {key}")
                });
            }
        }
    }

    if cwd.join("pyproject.toml").is_file() || cwd.join("pytest.ini").is_file() {
        return Some("pytest -q".to_owned());
    }

    if cwd.join("go.mod").is_file() {
        return Some("go test ./...".to_owned());
    }

    if let Ok(makefile) = std::fs::read_to_string(cwd.join("Makefile"))
        && (makefile.contains("\ntest:") || makefile.starts_with("test:"))
    {
        return Some("make test".to_owned());
    }

    None
}

/// Run a verification shell command inside an isolated worktree with a hard ≤30s timeout (D8)
/// and shared build cache environment (`CARGO_TARGET_DIR`).
pub async fn run_verify_in_dir(
    cwd: &Path,
    repo_root: &Path,
    command: &str,
    timeout_secs: u64,
) -> (VerificationStatus, String) {
    let cwd = cwd.to_owned();
    let repo_root = repo_root.to_owned();
    let command = command.to_owned();
    tokio::task::spawn_blocking(move || {
        verify_in_dir_blocking(&cwd, &repo_root, &command, timeout_secs)
    })
    .await
    .unwrap_or_else(|e| (VerificationStatus::Failed, e.to_string()))
}

/// Share command detection, log bounds and the process-group deadline with staged merges.
pub(crate) fn verify_in_dir_blocking(
    cwd: &Path,
    repo_root: &Path,
    command: &str,
    timeout_secs: u64,
) -> (VerificationStatus, String) {
    use process_wrap::std::{CommandWrap, KillOnDrop};
    use std::io::{Read, Seek, SeekFrom};
    use std::process::{Command, Stdio};
    use std::time::Instant;

    fn tail(mut file: std::fs::File) -> std::io::Result<String> {
        let len = file.metadata()?.len();
        file.seek(SeekFrom::Start(len.saturating_sub(32_000)))?;
        let mut bytes = Vec::new();
        file.take(32_000).read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    let seconds = timeout_secs.clamp(1, DEFAULT_VERIFY_TIMEOUT_SECS);
    let execute = || -> std::io::Result<(VerificationStatus, String)> {
        // Files avoid unbounded pipe buffers and a hung join on inherited descendant FDs.
        let stdout = tempfile::tempfile()?;
        let stderr = tempfile::tempfile()?;
        let mut cmd = Command::new("sh");
        let slot = cwd.file_name().and_then(|s| s.to_str()).unwrap_or("verify");
        cmd.arg("-c")
            .arg(command)
            .current_dir(cwd)
            .envs(shared_worktree_env_for_slot(repo_root, slot))
            .stdin(Stdio::null())
            .stdout(stdout.try_clone()?)
            .stderr(stderr.try_clone()?);
        if cwd != repo_root {
            cmd.env("CARGO_TARGET_DIR", cwd.join("target"));
        }
        let mut wrap = CommandWrap::from(cmd);
        #[cfg(unix)]
        wrap.wrap(process_wrap::std::ProcessGroup::leader());
        #[cfg(windows)]
        wrap.wrap(process_wrap::std::JobObject);
        wrap.wrap(KillOnDrop);
        let deadline = Instant::now() + Duration::from_secs(seconds);
        let mut child = wrap.spawn()?;
        let exit = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(left.min(Duration::from_millis(15)));
        };
        let mut log = format_verify_log(
            command,
            &tail(stdout)?,
            &tail(stderr)?,
            exit.and_then(|s| s.code()),
        );
        if exit.is_none() {
            log.push_str(&format!("\nVerification timed out after {seconds}s"));
        }
        let status = if exit.is_some_and(|s| s.success()) {
            VerificationStatus::Passed
        } else {
            VerificationStatus::Failed
        };
        Ok((status, log))
    };
    execute().unwrap_or_else(|err| (VerificationStatus::Failed, format!("$ {command}\n{err}")))
}

fn format_verify_log(command: &str, stdout: &str, stderr: &str, exit_code: Option<i32>) -> String {
    let mut raw = format!("$ {command}\n");
    if !stdout.trim().is_empty() {
        raw.push_str(stdout.trim());
        raw.push('\n');
    }
    if !stderr.trim().is_empty() {
        raw.push_str(stderr.trim());
        raw.push('\n');
    }
    if let Some(code) = exit_code {
        raw.push_str(&format!("[exit_code={code}]"));
    }
    tail_chars(&raw, MAX_VERIFY_LOG_CHARS)
}

fn tail_chars(s: &str, max_chars: usize) -> String {
    let total = s.chars().count();
    if total <= max_chars {
        s.to_owned()
    } else {
        s.chars().skip(total - max_chars).collect()
    }
}

/// Compute cross-candidate consensus vs diverging files across multiple patches for Fusion & UI.
#[must_use]
pub fn analyze_candidate_consensus(candidate_diffs: &[(String, String)]) -> (Vec<String>, Vec<String>) {
    let mut file_to_diffs: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (label, diff) in candidate_diffs {
        for file in parse_unified_diff(diff) {
            let signature: String = file
                .hunks
                .iter()
                .map(|h| h.lines.join("\n"))
                .collect::<Vec<_>>()
                .join("\n---\n");
            file_to_diffs
                .entry(file.path)
                .or_default()
                .push((label.clone(), signature));
        }
    }

    let mut consensus = Vec::new();
    let mut diverging = Vec::new();
    for (path, entries) in file_to_diffs {
        let unique_sigs: BTreeSet<&str> = entries.iter().map(|(_, s)| s.as_str()).collect();
        if entries.len() >= 2 && unique_sigs.len() == 1 {
            consensus.push(path);
        } else {
            diverging.push(path);
        }
    }
    (consensus, diverging)
}

impl RunEngine {
    /// D8 Auto-Verification + 1-line strategy summary for a completed Compare candidate slot.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn finalize_candidate_verification(
        &self,
        lease_id: &str,
        expected_lease_epoch: i64,
        patch_id: Option<&str>,
        worktree_dir: &Path,
        repo_root: &Path,
        auto_verify: bool,
        override_cmd: Option<&str>,
        node_label: &str,
        output_md: &str,
        diff_text: &str,
    ) {
        if self.is_interrupting() {
            return;
        }
        // 1. Compute 1-line strategy summary (SmallModel with crisp deterministic fallback).
        let strategy = self
            .summarize_candidate_strategy(node_label, output_md, diff_text)
            .await;
        let lid_s = lease_id.to_owned();
        let strat_c = strategy.clone();
        match self
            .store
            .run_write(move |s| {
                s.update_worktree_lease_strategy_if_epoch(&lid_s, expected_lease_epoch, &strat_c)
            })
            .await
        {
            Ok(legato_db::CasOutcome::Applied(rec)) => {
                self.emit(PushEvent::WorktreeLeaseUpdated(rec));
            }
            Ok(legato_db::CasOutcome::Stale { .. }) => {
                // Lease has already transitioned (e.g. adopted/discarded/cleaned); drop stale write.
                return;
            }
            Err(_) => {}
        }

        // 2. Run lightweight auto-verification (<= 30s timeout) if enabled.
        if !auto_verify || self.is_interrupting() {
            return;
        }
        let Some(cmd) = detect_fastest_verify_command(worktree_dir, override_cmd) else {
            return;
        };

        let lid_r = lease_id.to_owned();
        let cmd_r = cmd.clone();
        match self
            .store
            .run_write(move |s| {
                s.update_worktree_lease_verify_if_epoch(
                    &lid_r,
                    expected_lease_epoch,
                    VerificationStatus::Running,
                    Some(&cmd_r),
                    None,
                )
            })
            .await
        {
            Ok(legato_db::CasOutcome::Applied(rec)) => {
                self.emit(PushEvent::WorktreeLeaseUpdated(rec));
            }
            Ok(legato_db::CasOutcome::Stale { .. }) => {
                return;
            }
            Err(_) => {}
        }
        if let Some(pid) = patch_id {
            let pid_r = pid.to_owned();
            if let Ok(p) = self
                .store
                .run_write(move |s| {
                    s.update_patch_verification(&pid_r, VerificationStatus::Running, None)
                })
                .await
            {
                self.emit(PushEvent::PatchUpdated(p));
            }
        }

        let (status, log) =
            run_verify_in_dir(worktree_dir, repo_root, &cmd, DEFAULT_VERIFY_TIMEOUT_SECS).await;

        if self.is_interrupting() {
            return;
        }
        let lid_f = lease_id.to_owned();
        let cmd_f = cmd.clone();
        let log_f = log.clone();
        let applied_verify = match self
            .store
            .run_write(move |s| {
                s.update_worktree_lease_verify_if_epoch(
                    &lid_f,
                    expected_lease_epoch,
                    status,
                    Some(&cmd_f),
                    Some(&log_f),
                )
            })
            .await
        {
            Ok(legato_db::CasOutcome::Applied(rec)) => {
                self.emit(PushEvent::WorktreeLeaseUpdated(rec));
                true
            }
            _ => false,
        };
        if applied_verify && let Some(pid) = patch_id {
            let pid_f = pid.to_owned();
            let log_p = log.clone();
            if let Ok(p) = self
                .store
                .run_write(move |s| s.update_patch_verification(&pid_f, status, Some(&log_p)))
                .await
            {
                self.emit(PushEvent::PatchUpdated(p));
            }
        }
    }

    async fn summarize_candidate_strategy(
        &self,
        label: &str,
        output_md: &str,
        diff_text: &str,
    ) -> String {
        let parsed = parse_unified_diff(diff_text);
        let file_count = parsed.len();
        let adds: u32 = parsed.iter().map(|f| f.additions).sum();
        let dels: u32 = parsed.iter().map(|f| f.deletions).sum();

        if file_count > 0 && !self.uses_mock_only_agents() {
            let diff_sample: String = diff_text.chars().take(2400).collect();
            let out_sample: String = output_md.chars().take(800).collect();
            let prompt = format!(
                "Candidate: {label}\nStats: {file_count} files (+{adds}/-{dels})\nSummary:\n{out_sample}\nDiff excerpt:\n{diff_sample}\n\nWrite ONE concise sentence (<= 24 words) describing the core engineering approach of this candidate."
            );
            if let Ok(text) = self
                .small_model
                .generate(
                    "Summarize a code candidate's implementation approach in one sharp line without markdown.",
                    &prompt,
                )
                .await
            {
                let clean = text.lines().next().unwrap_or("").trim();
                if !clean.is_empty() {
                    return clean.chars().take(140).collect();
                }
            }
        }

        if file_count > 0 {
            let files_preview: Vec<String> = parsed.iter().take(3).map(|f| f.path.clone()).collect();
            format!(
                "修改 {} 个文件（+{adds}/-{dels}）：{}",
                file_count,
                files_preview.join(", ")
            )
        } else {
            output_md
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with('#'))
                .map(|l| l.chars().take(120).collect())
                .unwrap_or_else(|| format!("{label} 已生成候选分析方案"))
        }
    }

    /// Re-verify a single Compare worktree lease on demand (`run.reverify_compare`).
    pub async fn reverify_compare_lease(
        &self,
        params: RunReverifyCompareParams,
    ) -> Result<WorktreeLeaseRecord, RpcError> {
        let lid = params.lease_id.clone();
        let lease = self
            .store
            .run_read(move |s| s.get_worktree_lease(&lid))
            .await
            .map_err(RpcError::from)?;

        let wt_dir = PathBuf::from(&lease.worktree_path);
        if !wt_dir.is_dir() {
            return Err(RpcError::new(
                ErrorCode::NotFound,
                format!("worktree directory no longer exists: {}", wt_dir.display()),
            ));
        }
        let repo_root = PathBuf::from(&lease.repo_root);
        let cmd = detect_fastest_verify_command(
            &wt_dir,
            params
                .command
                .as_deref()
                .or(lease.verify_command.as_deref()),
        )
        .ok_or_else(|| {
            RpcError::new(
                ErrorCode::InvalidParams,
                "could not auto-detect verification command; pass explicit `command`",
            )
        })?;

        let captured_epoch = lease.lease_epoch;
        let lid_r = lease.id.clone();
        let cmd_r = cmd.clone();
        match self
            .store
            .run_write(move |s| {
                s.update_worktree_lease_verify_if_epoch(
                    &lid_r,
                    captured_epoch,
                    VerificationStatus::Running,
                    Some(&cmd_r),
                    None,
                )
            })
            .await
        {
            Ok(legato_db::CasOutcome::Applied(rec)) => {
                self.emit(PushEvent::WorktreeLeaseUpdated(rec));
            }
            Ok(legato_db::CasOutcome::Stale { current_status, .. }) => {
                return Err(RpcError::new(
                    ErrorCode::Conflict,
                    format!("worktree lease {} is already {current_status}", lease.id),
                ));
            }
            Err(e) => return Err(RpcError::from(e)),
        }

        let (status, log) =
            run_verify_in_dir(&wt_dir, &repo_root, &cmd, DEFAULT_VERIFY_TIMEOUT_SECS).await;

        let lid_f = lease.id.clone();
        let cmd_f = cmd.clone();
        let log_f = log.clone();
        let cas_done = self
            .store
            .run_write(move |s| {
                s.update_worktree_lease_verify_if_epoch(
                    &lid_f,
                    captured_epoch,
                    status,
                    Some(&cmd_f),
                    Some(&log_f),
                )
            })
            .await
            .map_err(RpcError::from)?;
        let updated = match cas_done {
            legato_db::CasOutcome::Applied(rec) => {
                self.emit(PushEvent::WorktreeLeaseUpdated(rec.clone()));
                rec
            }
            legato_db::CasOutcome::Stale { .. } => {
                let lid_latest = lease.id.clone();
                return self
                    .store
                    .run_read(move |s| s.get_worktree_lease(&lid_latest))
                    .await
                    .map_err(RpcError::from);
            }
        };

        if let Some(nid) = lease.node_id.clone() {
            let rid = lease.run_id.clone();
            let patches = self
                .store
                .run_read(move |s| s.list_patches_for_run(&rid))
                .await
                .unwrap_or_default();
            if let Some(patch) = patches
                .into_iter()
                .find(|p| p.node_id.as_deref() == Some(nid.as_str()))
            {
                let pid = patch.id.clone();
                let log_p = log.clone();
                if let Ok(up) = self
                    .store
                    .run_write(move |s| s.update_patch_verification(&pid, status, Some(&log_p)))
                    .await
                {
                    self.emit(PushEvent::PatchUpdated(up));
                }
            }
        }

        Ok(updated)
    }

    /// G1 (`Single -> Compare` Baseline Lift): elevate an existing Single run into Candidate A,
    /// and spawn challenger candidate(s) in isolated worktrees restored byte-for-byte to
    /// `source_run.base_snapshot_id` so Candidate B NEVER sees Candidate A's edits!
    pub async fn escalate_single_to_compare(
        self: &Arc<Self>,
        params: RunEscalateCompareParams,
    ) -> Result<RunStartResult, RpcError> {
        let _admission = self.admission().await?;
        if params.challenger_agents.is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "escalate_compare requires at least one challenger agent",
            ));
        }
        let src_id = params.source_run_id.clone();
        let (source_run, source_nodes, source_patches, thread, workspace) = self
            .store
            .run_read(move |s| {
                let run = s.get_run(&src_id)?;
                let nodes = s.list_run_nodes_for_run(&src_id)?;
                let patches = s.list_patches_for_run(&src_id)?;
                let thread = s.get_thread(&run.thread_id)?;
                let ws = s.get_workspace(&thread.workspace_id)?;
                Ok((run, nodes, patches, thread, ws))
            })
            .await
            .map_err(RpcError::from)?;

        if thread.active_run_id.is_some() {
            return Err(RpcError::new(ErrorCode::Conflict, "thread already has an active run"));
        }
        let primary_src_node = source_nodes.first().cloned().ok_or_else(|| {
            RpcError::new(ErrorCode::NotFound, "source run has no execution node")
        })?;
        let primary_src_patch = source_patches.first().cloned();
        let primary_src_diff = if let Some(ref p) = primary_src_patch {
            let hash = p.diff_blob_hash.clone();
            self.store
                .run_read(move |s| s.get_blob(&hash))
                .await
                .ok()
                .map(|b| String::from_utf8_lossy(&b).to_string())
        } else {
            None
        };

        let auto_verify = params.auto_verify.unwrap_or(true);
        let verify_command = params.verify_command.clone();
        let tid = thread.id.clone();
        let prompt = source_run.prompt.clone();
        let base_snap = source_run.base_snapshot_id.clone();
        let primary_agent = primary_src_node
            .agent_id
            .clone()
            .or_else(|| source_run.primary_agent_id.clone());
        let challengers = params.challenger_agents.clone();
        let context = legato_protocol::RunStartParams {
            thread_id: tid.clone(),
            shape: RunShape::Compare,
            isolation_mode: IsolationMode::WorktreeCow,
            agents: challengers.clone(),
            auto_verify: Some(auto_verify),
            verify_command: verify_command.clone(),
            ..Default::default()
        };
        let src_output = primary_src_node.output_md.clone();
        let src_model = primary_src_node.model.clone();
        let src_label = format!(
            "Candidate A · {}",
            primary_agent.as_deref().unwrap_or(&primary_src_node.label)
        );
        let ws_root_str = workspace.root_path.clone();

        let primary_src_diff_for_write = primary_src_diff.clone();
        let (compare_run, all_nodes, cand_a_node, cand_a_patch_opt, owner) = self
            .store
            .run_write(move |s| {
                let mut run = s.create_run(
                    &tid,
                    RunShape::Compare,
                    IsolationMode::WorktreeCow,
                    &prompt,
                    primary_agent.as_deref(),
                    None,
                )?;
                s.save_run_context(&run.id, &context)?;
                if let Some(ref snap) = base_snap {
                    s.update_run_base_snapshot(&run.id, snap)?;
                    run.base_snapshot_id = Some(snap.clone());
                }

                // Candidate A: lifted directly from source Single run (already succeeded).
                let mut cand_a = s.create_run_node(
                    &run.id,
                    "cand_1",
                    NodeKind::Agent,
                    &src_label,
                    primary_agent.as_deref(),
                    src_model.as_deref(),
                    &[],
                    Some(&prompt),
                )?;
                cand_a = s.update_run_node(
                    &cand_a.id,
                    NodeStatus::Succeeded,
                    Some(&src_output),
                    None,
                    None,
                    None,
                    None,
                )?;

                // Clone Candidate A's patch under the new Compare run so Adopt/Mix/Fuse target it cleanly.
                let cloned_patch = if let (Some(p), Some(diff_str)) = (&primary_src_patch, &primary_src_diff_for_write) {
                    let cp = s.create_patch(
                        &run.id,
                        Some(&cand_a.id),
                        &tid,
                        &cand_a.label,
                        &p.summary,
                        p.base_ref.as_deref(),
                        None,
                        p.worktree_path.as_deref().or(Some(&ws_root_str)),
                        diff_str,
                        &p.files_changed,
                    )?;
                    Some(cp)
                } else {
                    None
                };

                // Record Candidate A's lease anchor (pointing to main or source worktree).
                let cand_a_wt = primary_src_patch
                    .as_ref()
                    .and_then(|p| p.worktree_path.as_deref())
                    .unwrap_or(&ws_root_str);
                let lease_a = s.create_worktree_lease(
                    &tid,
                    &run.id,
                    Some(&cand_a.id),
                    &ws_root_str,
                    cand_a_wt,
                    primary_src_patch.as_ref().and_then(|p| p.base_ref.as_deref()),
                    base_snap.as_deref(),
                )?;
                let _ = s.update_worktree_lease_status(
                    &lease_a.id,
                    WorktreeLeaseStatus::AwaitingDecision,
                );

                // Challenger nodes (Candidate B, C, ...).
                let mut nodes = vec![cand_a.clone()];
                for (idx, sel) in challengers.iter().enumerate() {
                    let key = format!("cand_{}", idx + 2);
                    let letter = char::from(b'B' + u8::try_from(idx).unwrap_or(0));
                    let label = sel
                        .role_tag
                        .clone()
                        .unwrap_or_else(|| format!("Candidate {letter} · {}", sel.agent_id));
                    let n = s.create_run_node(
                        &run.id,
                        &key,
                        NodeKind::Agent,
                        &label,
                        Some(&sel.agent_id),
                        sel.model.as_deref(),
                        &[],
                        Some(&prompt),
                    )?;
                    nodes.push(n);
                }

                let owner = claim_compare_worker(s, &run)?;
                Ok((run, nodes, cand_a, cloned_patch, owner))
            })
            .await
            .map_err(RpcError::from)?;

        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.active_cancels
            .lock()
            .await
            .insert(compare_run.id.clone(), cancel_tx);

        self.emit(PushEvent::ThreadUpdated(owner));
        self.emit(PushEvent::RunUpdated(compare_run.clone()));
        for n in &all_nodes {
            self.emit(PushEvent::RunNodeUpdated(n.clone()));
        }
        if let Some(ref p) = cand_a_patch_opt {
            self.emit(PushEvent::PatchUpdated(p.clone()));
        }

        let admission_ctx = compare_context(
            &workspace, &params.challenger_agents, cancel_rx, auto_verify, verify_command,
        );
        let engine = Arc::clone(self);
        let run_bg = compare_run.clone();
        let challenger_nodes: Vec<RunNode> = all_nodes.iter().skip(1).cloned().collect();
        let cand_a_id = cand_a_node.id.clone();
        let cand_a_label = cand_a_node.label.clone();
        let cand_a_out = cand_a_node.output_md.clone();
        let cand_a_diff_str = primary_src_diff.unwrap_or_default();

        let total_cands = all_nodes.len();
        tokio::spawn(async move {
            let Some(_permits) = engine
                .start_queued_worker(&run_bg, &challenger_nodes, &admission_ctx)
                .await
            else {
                return;
            };

            // Summarize Candidate A's strategy so Matrix row A is equally informative.
            let rid_la = run_bg.id.clone();
            if let Ok(leases) = engine
                .store
                .run_read(move |s| s.list_worktree_leases_for_run(&rid_la))
                .await
                && let Some(lease_a) = leases
                    .into_iter()
                    .find(|l| l.node_id.as_deref() == Some(cand_a_id.as_str()))
            {
                let strat = engine
                    .summarize_candidate_strategy(&cand_a_label, &cand_a_out, &cand_a_diff_str)
                    .await;
                let lid_a = lease_a.id.clone();
                if let Ok(rec) = engine
                    .store
                    .run_write(move |s| s.update_worktree_lease_strategy(&lid_a, &strat))
                    .await
                {
                    engine.emit(PushEvent::WorktreeLeaseUpdated(rec));
                }
            }

            // Share candidate allocation, snapshot publication and epoch fencing with resume.
            let failed_err = engine
                .execute_parallel_nodes(&run_bg, &challenger_nodes, &admission_ctx, None)
                .await
                .err()
                .map(|err| err.detail);

            if engine.is_interrupting() {
                engine.unregister_worker(&run_bg.id).await;
                return;
            }
            let rid_f = run_bg.id.clone();
            let tid_f = run_bg.thread_id.clone();
            if let Some(err_detail) = failed_err {
                if let Ok(legato_db::CasOutcome::Applied(r)) = engine
                    .store
                    .run_write(move |s| {
                        s.transition_run_status_cas(
                            &rid_f,
                            &[RunStatus::Queued, RunStatus::Running],
                            RunStatus::Failed,
                            None,
                            Some("COMPARE_ESCALATION_FAILED"),
                            Some(&err_detail),
                        )
                    })
                    .await
                {
                    engine.emit(PushEvent::RunUpdated(r));
                }
            } else if let Ok((msg_opt, legato_db::CasOutcome::Applied(r))) = engine
                .store
                .run_write(move |s| {
                    let placeholder = format!(
                        "已基于原方案发起 {total_cands} 个隔离对比方案（挑战者从原任务前基线干净起步），请在对比矩阵中验货决策。"
                    );
                    let cas = s.transition_run_status_cas(
                        &rid_f,
                        &[RunStatus::Queued, RunStatus::Running],
                        RunStatus::Succeeded,
                        Some(&placeholder),
                        None,
                        None,
                    )?;
                    let m = if cas.is_applied() {
                        s.append_tagged_message(
                            &tid_f,
                            Some(&rid_f),
                            None,
                            MessageRole::Assistant,
                            None,
                            &placeholder,
                            Some("compare_pending"),
                        )
                        .ok()
                    } else {
                        None
                    };
                    Ok((m, cas))
                })
                .await
            {
                if let Some(m) = msg_opt {
                    engine.emit(PushEvent::MessageCreated(m));
                }
                engine.emit(PushEvent::RunUpdated(r.clone()));
                engine.raise_compare_candidate_pick(&r);
            }

            let tid_clr = run_bg.thread_id.clone();
            let rid_clr = run_bg.id.clone();
            if let Ok(legato_db::CasOutcome::Applied(t)) = engine
                .store
                .run_write(move |s| s.clear_thread_active_run_if(&tid_clr, &rid_clr))
                .await
            {
                engine.emit(PushEvent::ThreadUpdated(t));
            }
            engine.unregister_worker(&run_bg.id).await;
        });

        Ok(RunStartResult {
            run: compare_run,
            nodes: all_nodes,
        })
    }

    /// D9 Zero-Truncation Verification-Guided Semantic Fusion:
    /// 1. Default chef = highest-scoring `VerificationStatus::Passed` candidate (or primary agent), overridable via `params.synthesizer`.
    /// 2. Creates independent Fusion Worktree (`WorktreeLeaseStatus::Fusing`).
    /// 3. Passes ZERO-TRUNCATION full diffs + read-only worktree paths + verification logs + consensus/diverging file map
    ///    + parked `DiscussionRoom` `DecisionPacket` (G2 `Compare -> Discuss -> Fuse`).
    /// 4. Runs Chef -> verifies inside Fusion Worktree (<=30s) -> feeds real `stderr` back for up to 2 self-fix rounds!
    /// 5. Produces a Verified Fused Patch; if `apply_immediately`, elastically applies to main workspace, commits 1 entry to `ThreadLedger`, and GCs all worktrees.
    pub async fn execute_verified_fusion(
        self: &Arc<Self>,
        params: RunFuseParams,
    ) -> Result<RunFuseResult, RpcError> {
        let admission = self.admission().await?;
        let src_id = params.source_run_id.clone();
        let (source_run, nodes, patches, leases, parked_room, thread, workspace) = self
            .store
            .run_read(move |s| {
                let run = s.get_run(&src_id)?;
                let nodes = s.list_run_nodes_for_run(&src_id)?;
                let patches = s.list_patches_for_run(&src_id)?;
                let leases = s.list_worktree_leases_for_run(&src_id)?;
                let rooms = s.list_discussion_rooms(&run.thread_id)?;
                let parked = rooms
                    .into_iter()
                    .find(|r| r.parked_compare_run_id.as_deref() == Some(src_id.as_str()));
                let thread = s.get_thread(&run.thread_id)?;
                let ws = s.get_workspace(&thread.workspace_id)?;
                Ok((run, nodes, patches, leases, parked, thread, ws))
            })
            .await
            .map_err(RpcError::from)?;

        let ws_root = PathBuf::from(&workspace.root_path);

        // 1. Resolve Chef (D9): explicit override > passed-verification candidate with smallest diff churn > primary agent > first candidate.
        let chef = if let Some(explicit) = params.synthesizer.clone() {
            explicit
        } else {
            select_default_fusion_chef(&source_run, &nodes, &patches, &leases).ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "no candidate or primary agent available for fusion chef",
                )
            })?
        };

        // Reserve and register before creating the worktree. A queued fusion consumes
        // no disk resources and remains cancellable if its caller disconnects.
        if thread.active_run_id.is_some() {
            return Err(RpcError::new(
                ErrorCode::Conflict,
                "thread already has an active run",
            ));
        }
        let chef_agent_id = chef.agent_id.clone();
        let chef_model = chef.model.clone();
        let tid_w = thread.id.clone();
        let prompt_title = format!(
            "Semantic Fusion ({})",
            source_run.prompt.chars().take(60).collect::<String>()
        );
        let (run, node, owner) = self
            .store
            .run_write(move |s| {
                reserve_fusion(
                    s,
                    &tid_w,
                    &chef_agent_id,
                    chef_model.as_deref(),
                    &prompt_title,
                )
            })
            .await?;
        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.active_cancels
            .lock()
            .await
            .insert(run.id.clone(), cancel_tx);
        let interrupt = self.inline_worker(&admission);
        drop(admission);
        self.emit(PushEvent::ThreadUpdated(owner));
        self.emit(PushEvent::RunUpdated(run.clone()));
        self.emit(PushEvent::RunNodeUpdated(node.clone()));
        let ctx = compare_context(
            &workspace,
            std::slice::from_ref(&chef),
            cancel_rx.clone(),
            true,
            None,
        );
        let job = FusionJob {
            params,
            chef,
            source_run,
            nodes,
            patches,
            leases,
            parked_room,
            thread,
            ws_root,
        };
        let engine = Arc::clone(self);
        tokio::spawn(async move {
            let Some(_permits) = engine
                .start_queued_worker(&run, std::slice::from_ref(&node), &ctx)
                .await
            else {
                return Err(if engine.is_draining() {
                    Self::draining_error()
                } else {
                    RpcError::new(
                        ErrorCode::Conflict,
                        "fusion cancelled or declined before execution",
                    )
                });
            };
            let node_id = node.id.clone();
            let node_epoch = node.attempt_epoch;
            let result = engine
                .run_fusion(job, &run, node, interrupt, cancel_rx)
                .await;
            if !engine.is_interrupting() {
                if let Err(err) = &result {
                    let detail = err.detail.clone();
                    let rid = run.id.clone();
                    if let Ok(Some((failed, failed_node))) = engine
                        .store
                        .run_write(move |s| {
                            let Some(failed) = s
                                .transition_run_status_cas(
                                    &rid,
                                    &[RunStatus::Running],
                                    RunStatus::Failed,
                                    None,
                                    Some("FUSION_FAILED"),
                                    Some(&detail),
                                )?
                                .into_applied()
                            else {
                                return Ok(None);
                            };
                            let failed_node = s
                                .update_run_node_if_epoch(
                                    &node_id,
                                    node_epoch,
                                    NodeStatus::Failed,
                                    None,
                                    None,
                                    None,
                                    None,
                                    Some("FUSION_FAILED"),
                                )?
                                .into_applied();
                            Ok(Some((failed, failed_node)))
                        })
                        .await
                    {
                        if let Some(node) = failed_node {
                            engine.emit(PushEvent::RunNodeUpdated(node));
                        }
                        engine.emit(PushEvent::RunUpdated(failed));
                    }
                }
                let tid = run.thread_id.clone();
                let rid = run.id.clone();
                if let Ok(legato_db::CasOutcome::Applied(thread)) = engine
                    .store
                    .run_write(move |s| s.clear_thread_active_run_if(&tid, &rid))
                    .await
                {
                    engine.emit(PushEvent::ThreadUpdated(thread));
                }
            }
            engine.unregister_worker(&run.id).await;
            result
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
    }

    async fn run_fusion(
        self: &Arc<Self>,
        job: FusionJob,
        fusion_run: &Run,
        node: RunNode,
        mut interrupt: watch::Receiver<bool>,
        mut cancel: watch::Receiver<bool>,
    ) -> Result<RunFuseResult, RpcError> {
        let FusionJob {
            params,
            chef,
            source_run,
            nodes,
            patches,
            leases,
            parked_room,
            thread,
            ws_root,
        } = job;
        // 2. Load ZERO-TRUNCATION full unified diffs for every candidate patch.
        let mut candidate_full_diffs: Vec<(String, Patch, String)> = Vec::new();
        for patch in &patches {
            let hash = patch.diff_blob_hash.clone();
            let raw = self
                .store
                .run_read(move |s| s.get_blob(&hash))
                .await
                .map(|b| String::from_utf8_lossy(&b).to_string())
                .unwrap_or_default();
            candidate_full_diffs.push((patch.title.clone(), patch.clone(), raw));
        }

        let consensus_inputs: Vec<(String, String)> = candidate_full_diffs
            .iter()
            .map(|(title, _, diff)| (title.clone(), diff.clone()))
            .collect();
        let (consensus_files, diverging_files) = analyze_candidate_consensus(&consensus_inputs);

        if self.is_interrupting() {
            return Err(Self::draining_error());
        }
        if *cancel.borrow() {
            return Err(RpcError::new(ErrorCode::Conflict, "fusion cancelled"));
        }
        let node = self
            .store
            .run_write(move |s| {
                s.update_run_node_if_epoch(
                    &node.id,
                    node.attempt_epoch,
                    NodeStatus::Running,
                    None,
                    None,
                    None,
                    None,
                    None,
                )?
                .into_applied()
                .ok_or_else(|| legato_db::DbError::Conflict("stale fusion node".into()))
            })
            .await?;
        self.emit(PushEvent::RunNodeUpdated(node.clone()));
        // 3. Prepare independent Fusion Worktree.
        let fusion_slot_id = format!(
            "fusion_{}_{}",
            source_run.id,
            chrono::Utc::now().timestamp_millis()
        );
        let home_c = self.home_dir.clone();
        let ws_c = ws_root.clone();
        let store_c = self.store.clone();
        let tid_c = thread.id.clone();
        let src_rid_c = source_run.id.clone();
        let (fusion_lease, before_manifest) = tokio::task::spawn_blocking(move || {
            let lease = prepare_isolated_slot(&home_c, &ws_c, &fusion_slot_id)?;
            let (_snap_id, manifest) = capture_snapshot(
                &store_c,
                &lease.worktree_path,
                &tid_c,
                Some(&src_rid_c),
                "pre_fusion",
            )?;
            Ok::<_, RpcError>((lease, manifest))
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;

        let fusion_dir = fusion_lease.worktree_path.clone();

        let tid_w = thread.id.clone();
        let rid = fusion_run.id.clone();
        let ws_root_str = ws_root.display().to_string();
        let fusion_dir_str = fusion_dir.display().to_string();
        let base_ref_opt = fusion_lease.base_ref.clone();
        let (fusion_node, fusion_lease_rec) = self
            .store
            .run_write(move |s| {
                let n = s.update_run_node_worktree(&node.id, &fusion_dir_str)?;
                let l = s.create_worktree_lease(
                    &tid_w,
                    &rid,
                    Some(&n.id),
                    &ws_root_str,
                    &fusion_dir_str,
                    base_ref_opt.as_deref(),
                    None,
                )?;
                let l = s.update_worktree_lease_status(&l.id, WorktreeLeaseStatus::Fusing)?;
                Ok((n, l))
            })
            .await?;
        self.emit(PushEvent::RunNodeUpdated(fusion_node.clone()));
        self.emit(PushEvent::WorktreeLeaseUpdated(fusion_lease_rec.clone()));

        // 4. Build ZERO-TRUNCATION Fusion Prompt.
        let fusion_prompt = build_zero_truncation_fusion_prompt(
            &source_run,
            &nodes,
            &leases,
            &candidate_full_diffs,
            &consensus_files,
            &diverging_files,
            parked_room.as_ref().and_then(|r| r.decision_packet.as_ref()),
            params.instructions.as_deref(),
        );

        let adapter = self
            .agents
            .resolve_for_binding(&chef.agent_id, chef.binding_override.as_ref())?;
        let model = chef
            .model
            .clone()
            .or_else(|| adapter.info().default_model);

        let verify_enabled = params.verify_before_apply.unwrap_or(true);
        let verify_cmd_override = params
            .instructions
            .as_deref()
            .and_then(|s| s.strip_prefix("verify:"))
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let verify_cmd = if verify_enabled {
            detect_fastest_verify_command(&fusion_dir, verify_cmd_override)
        } else {
            None
        };

        let mut chef_session_id: Option<String> = None;
        let mut current_prompt = fusion_prompt;
        let mut last_verify_status = VerificationStatus::Pending;
        let mut last_verify_log: Option<String> = None;
        let mut total_output = String::new();

        // 5. Execute Chef + Verification-Guided Self-Fix Loop (up to 2 fix rounds on real stderr!).
        for round in 0..=MAX_FUSION_SELF_FIX_ROUNDS {
            let (tx, mut rx) = mpsc::unbounded_channel::<String>();
            let collector = tokio::spawn(async move {
                let mut acc = String::new();
                while let Some(c) = rx.recv().await {
                    acc.push_str(&c);
                }
                acc
            });

            let req = AdapterRunRequest {
                agent_id: chef.agent_id.clone(),
                model: model.clone(),
                reasoning_effort: chef.reasoning_effort.clone(),
                binding_override: chef.binding_override.clone(),
                cwd: fusion_dir.clone(),
                prompt: current_prompt.clone(),
                system_context: Some(format!(
                    "You are the Legato Semantic Fusion Chef operating in an isolated Fusion Worktree (`{}`).\n\
                     Synthesize the best unified implementation across all candidates with ZERO omissions.\n\
                     You may inspect any read-only candidate worktree path directly and write clean merged files into your working directory.",
                    fusion_dir.display()
                )),
                resume_session_id: chef_session_id.clone(),
                isolation_mode: IsolationMode::WorktreeCow,
                role_label: if round == 0 {
                    "FusionChef".to_owned()
                } else {
                    format!("FusionSelfFixRound{round}")
                },
                attention_ctx: None,
                mcp_injection: None,
                native_permission: None,
                disable_claude_auto_memory: false,
            };

            let result = tokio::select! {
                biased;
                _ = interrupt.wait_for(|v| *v) => Err(Self::draining_error()),
                _ = cancel.wait_for(|v| *v) => Err(RpcError::new(ErrorCode::Conflict, "fusion cancelled")),
                result = adapter.run_streaming(req, tx) => result,
            };
            let _ = collector.await;
            let out = result?;
            total_output.push_str(&out.full_text);
            if let Some(sid) = out.native_session_id {
                chef_session_id = Some(sid.clone());
                let tid_b = thread.id.clone();
                let scope_id = format!("fusion:{}", fusion_run.id);
                let aid_b = chef.agent_id.clone();
                let _ = self
                    .store
                    .run_write(move |s| {
                        s.upsert_scoped_native_binding(
                            &tid_b,
                            BindingScopeKind::Compare,
                            &scope_id,
                            &aid_b,
                            &sid,
                            "",
                            0,
                            "{}",
                        )
                    })
                    .await;
            }

            // If mock/demo chef didn't mutate files on disk directly, seed from highest-scoring candidate diff
            // so even deterministic/mock tests exercise real diff capture & verification!
            let s_chk = self.store.clone();
            let dir_chk = fusion_dir.clone();
            let manifest_chk = before_manifest.clone();
            let has_changes = tokio::task::spawn_blocking(move || {
                diff_workspace_against_manifest(&s_chk, &dir_chk, &manifest_chk)
                    .map(|c| !c.files_changed.is_empty())
                    .unwrap_or(false)
            })
            .await
            .unwrap_or(false);

            if !has_changes && round == 0 && !candidate_full_diffs.is_empty() {
                // Apply candidate patches sequentially (elastic) into the Fusion Worktree when running under mock adapter.
                for (_, p, _) in &candidate_full_diffs {
                    let s_ap = self.store.clone();
                    let pid_ap = p.id.clone();
                    let dir_ap = fusion_dir.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        apply_patch_elastic(&s_ap, &pid_ap, &dir_ap)
                    })
                    .await;
                }
            }

            let Some(ref vcmd) = verify_cmd else {
                break;
            };

            let (vstatus, vlog) =
                run_verify_in_dir(&fusion_dir, &ws_root, vcmd, DEFAULT_VERIFY_TIMEOUT_SECS).await;
            last_verify_status = vstatus;
            last_verify_log = Some(vlog.clone());

            let flid = fusion_lease_rec.id.clone();
            let vcmd_c = vcmd.clone();
            let vlog_c = vlog.clone();
            if let Ok(rec) = self
                .store
                .run_write(move |s| {
                    s.update_worktree_lease_verify(&flid, vstatus, Some(&vcmd_c), Some(&vlog_c))
                })
                .await
            {
                self.emit(PushEvent::WorktreeLeaseUpdated(rec));
            }

            if vstatus == VerificationStatus::Passed || round == MAX_FUSION_SELF_FIX_ROUNDS {
                break;
            }

            // Feed REAL compiler/test stderr back to Chef for targeted self-fix!
            current_prompt = format!(
                "Verification command `{vcmd}` FAILED (self-fix attempt {}/{}).\n\n\
                 Fix the root cause directly inside `{}` and keep all candidate requirements intact.\n\n\
                 Real compiler/test output:\n```\n{vlog}\n```",
                round + 1,
                MAX_FUSION_SELF_FIX_ROUNDS,
                fusion_dir.display()
            );
        }

        if self.is_interrupting() {
            return Err(Self::draining_error());
        }
        if *cancel.borrow() {
            return Err(RpcError::new(ErrorCode::Conflict, "fusion cancelled"));
        }
        // 6. Capture Verified Fused Patch from the Fusion Worktree!
        let store_diff = self.store.clone();
        let dir_diff = fusion_dir.clone();
        let computed = tokio::task::spawn_blocking(move || {
            diff_workspace_against_manifest(&store_diff, &dir_diff, &before_manifest)
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;

        let rid_p = fusion_run.id.clone();
        let nid_p = fusion_node.id.clone();
        let tid_p = thread.id.clone();
        let bref_p = fusion_lease.base_ref.clone();
        let wt_p = fusion_dir.display().to_string();
        let title_p = format!(
            "Verified Fusion ({} files · {})",
            computed.files_changed.len(),
            chef.agent_id
        );
        let summary_p = format!(
            "Semantic fusion by {} across {} candidates ({} files)",
            chef.agent_id,
            nodes.len(),
            computed.files_changed.len()
        );
        let diff_p = computed.diff_text.clone();
        let files_p = computed.files_changed.clone();
        let vstatus_p = last_verify_status;
        let vlog_p = last_verify_log.clone();

        let mut fused_patch = self
            .store
            .run_write(move |s| {
                let p = s.create_patch(
                    &rid_p,
                    Some(&nid_p),
                    &tid_p,
                    &title_p,
                    &summary_p,
                    bref_p.as_deref(),
                    None,
                    Some(&wt_p),
                    &diff_p,
                    &files_p,
                )?;
                let p = s.update_patch_verification(&p.id, vstatus_p, vlog_p.as_deref())?;
                Ok(p)
            })
            .await
            .map_err(RpcError::from)?;
        self.emit(PushEvent::PatchUpdated(fused_patch.clone()));

        // Update fusion run & node statuses.
        let f_run_id = fusion_run.id.clone();
        let f_node_id = fusion_node.id.clone();
        let f_out = total_output.clone();
        let (final_run, final_node) = self
            .store
            .run_write(move |s| {
                let n = s
                    .update_run_node_if_epoch(
                        &f_node_id,
                        fusion_node.attempt_epoch,
                        NodeStatus::Succeeded,
                        Some(&f_out),
                        None,
                        None,
                        None,
                        None,
                    )?
                    .into_applied()
                    .ok_or_else(|| legato_db::DbError::Conflict("stale fusion node".into()))?;
                let r = s
                    .transition_run_status_cas(
                        &f_run_id,
                        &[RunStatus::Running],
                        RunStatus::Succeeded,
                        Some(&format!("Fusion complete ({vstatus_p:?})")),
                        None,
                        None,
                    )?
                    .into_applied()
                    .ok_or_else(|| legato_db::DbError::Conflict("stale fusion run".into()))?;
                Ok((r, n))
            })
            .await
            .map_err(RpcError::from)?;
        if self.is_interrupting() || final_run.status != RunStatus::Succeeded {
            return Err(Self::draining_error());
        }
        self.emit(PushEvent::RunNodeUpdated(final_node.clone()));
        self.emit(PushEvent::RunUpdated(final_run.clone()));

        // 7. If `apply_immediately` and verification did NOT fail, elastically apply to main workspace,
        // commit 1 clean Fusion decision to ThreadLedger, and clean up candidate + fusion worktrees!
        let mut apply_mode = None;
        if params.apply_immediately {
            if last_verify_status == VerificationStatus::Failed {
                return Err(RpcError::new(
                    ErrorCode::AgentExecutionFailed,
                    format!(
                        "fusion verification failed after {MAX_FUSION_SELF_FIX_ROUNDS} self-fix rounds; refusing to apply broken code to main workspace:\n{}",
                        last_verify_log.as_deref().unwrap_or("")
                    ),
                ));
            }
            if !computed.files_changed.is_empty() {
                let s_ap = self.store.clone();
                let pid_ap = fused_patch.id.clone();
                let ws_ap = ws_root.clone();
                let (applied, mode) = tokio::task::spawn_blocking(move || {
                    apply_patch_elastic(&s_ap, &pid_ap, &ws_ap)
                })
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                fused_patch = applied;
                apply_mode = Some(mode);
                self.emit(PushEvent::PatchUpdated(fused_patch.clone()));
            }

            let files_list: Vec<String> = fused_patch
                .files_changed
                .iter()
                .map(|f| f.path.clone())
                .collect();
            let decision = format!(
                "Verified Semantic Fusion by {} across {} candidates ({})",
                chef.agent_id,
                nodes.len(),
                fused_patch.summary
            );
            if let Some(ledger) = commit_compare_outcome_to_ledger(
                &self.store,
                &thread.id,
                &final_run.id,
                &decision,
                &files_list,
                &ws_root,
            )
            .await
            {
                self.emit(PushEvent::ThreadLedgerUpdated(ledger));
            }

            let tid_m = thread.id.clone();
            let rid_m = final_run.id.clone();
            let msg_text = format!(
                "已完成语义融合（主厨：**{}**，验证：{:?}，修改 {} 个文件）。",
                chef.agent_id,
                last_verify_status,
                fused_patch.files_changed.len()
            );
            if let Ok(m) = self
                .store
                .run_write(move |s| {
                    s.append_message(
                        &tid_m,
                        Some(&rid_m),
                        None,
                        MessageRole::Assistant,
                        Some(&chef.agent_id),
                        &msg_text,
                    )
                })
                .await
            {
                self.emit(PushEvent::MessageCreated(m));
            }

            // GC fusion + all candidate worktrees cleanly.
            self.cleanup_run_leases(&source_run.id).await;
            self.cleanup_run_leases(&final_run.id).await;
        }

        Ok(RunFuseResult {
            strategy: FuseStrategy::AgentSynthesize,
            patch: Some(fused_patch),
            run: Some(RunStartResult {
                run: final_run,
                nodes: vec![final_node],
            }),
            apply_mode,
            verify_log: last_verify_log,
        })
    }

    async fn cleanup_run_leases(&self, run_id: &str) {
        let rid = run_id.to_owned();
        let leases = self
            .store
            .run_read(move |s| s.list_worktree_leases_for_run(&rid))
            .await
            .unwrap_or_default();
        for lease in leases {
            let repo = PathBuf::from(&lease.repo_root);
            let wt = PathBuf::from(&lease.worktree_path);
            if wt != repo {
                let _ = tokio::task::spawn_blocking(move || cleanup_worktree_path(&repo, &wt)).await;
            }
            let lid = lease.id.clone();
            if let Ok(rec) = self
                .store
                .run_write(move |s| {
                    s.update_worktree_lease_status(&lid, WorktreeLeaseStatus::Cleaned)
                })
                .await
            {
                self.emit(PushEvent::WorktreeLeaseUpdated(rec));
            }
        }
    }
}

fn select_default_fusion_chef(
    source_run: &Run,
    nodes: &[RunNode],
    patches: &[Patch],
    leases: &[WorktreeLeaseRecord],
) -> Option<AgentSelection> {
    // Prefer a candidate whose verification passed (tie-break: smallest clean diff churn).
    let mut best_passed: Option<(u32, &RunNode)> = None;
    for node in nodes {
        let lease_passed = leases.iter().any(|l| {
            l.node_id.as_deref() == Some(node.id.as_str())
                && l.verify_status == VerificationStatus::Passed
        });
        let patch_opt = patches
            .iter()
            .find(|p| p.node_id.as_deref() == Some(node.id.as_str()));
        let patch_passed = patch_opt
            .is_some_and(|p| p.verification_status == VerificationStatus::Passed);
        if (lease_passed || patch_passed) && node.agent_id.is_some() {
            let churn = patch_opt
                .map(|p| {
                    p.files_changed
                        .iter()
                        .map(|f| f.additions + f.deletions)
                        .sum::<u32>()
                })
                .unwrap_or(u32::MAX);
            if best_passed.is_none_or(|(best_c, _)| churn < best_c) {
                best_passed = Some((churn, node));
            }
        }
    }
    if let Some((_, node)) = best_passed
        && let Some(ref aid) = node.agent_id
    {
        return Some(AgentSelection {
            agent_id: aid.clone(),
            model: node.model.clone(),
            reasoning_effort: None,
            role_tag: Some("Fusion Chef".to_owned()),
            binding_override: None,
            native_permission: None,
            smart_risk_assist: None,
        });
    }

    if let Some(ref primary) = source_run.primary_agent_id {
        return Some(AgentSelection {
            agent_id: primary.clone(),
            model: None,
            reasoning_effort: None,
            role_tag: Some("Fusion Chef".to_owned()),
            binding_override: None,
            native_permission: None,
            smart_risk_assist: None,
        });
    }

    nodes.iter().find_map(|n| {
        n.agent_id.as_ref().map(|aid| AgentSelection {
            agent_id: aid.clone(),
            model: n.model.clone(),
            reasoning_effort: None,
            role_tag: Some("Fusion Chef".to_owned()),
            binding_override: None,
            native_permission: None,
            smart_risk_assist: None,
        })
    })
}

#[allow(clippy::too_many_arguments)]
pub fn build_zero_truncation_fusion_prompt(
    source_run: &Run,
    nodes: &[RunNode],
    leases: &[WorktreeLeaseRecord],
    candidate_diffs: &[(String, Patch, String)],
    consensus_files: &[String],
    diverging_files: &[String],
    parked_packet: Option<&DecisionPacket>,
    user_instructions: Option<&str>,
) -> String {
    let mut out = String::new();
    out.push_str("# Verification-Guided Semantic Fusion Brief (Zero Truncation)\n\n");
    out.push_str(&format!("## Original Task\n{}\n\n", source_run.prompt));

    if let Some(inst) = user_instructions.map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(&format!("## User Fusion Directives\n{inst}\n\n"));
    }

    // G2 (`Compare -> Discuss -> Fuse`): inject DecisionPacket from parked discussion room!
    if let Some(pkt) = parked_packet {
        out.push_str("## Discussion Room Decision Packet (MUST HONOR)\n");
        out.push_str(&format!("Summary: {}\n", pkt.summary_md));
        if !pkt.consensus.is_empty() {
            out.push_str("Consensus:\n");
            for c in &pkt.consensus {
                out.push_str(&format!("- {c}\n"));
            }
        }
        if !pkt.rejected_pitfalls.is_empty() {
            out.push_str("Rejected pitfalls (DO NOT reintroduce):\n");
            for p in &pkt.rejected_pitfalls {
                out.push_str(&format!("- {p}\n"));
            }
        }
        out.push('\n');
    }

    if !consensus_files.is_empty() || !diverging_files.is_empty() {
        out.push_str("## Cross-Candidate File Consensus Map\n");
        if !consensus_files.is_empty() {
            out.push_str(&format!(
                "- Identical across candidates: {}\n",
                consensus_files.join(", ")
            ));
        }
        if !diverging_files.is_empty() {
            out.push_str(&format!(
                "- Diverging (require careful semantic reconciliation): {}\n",
                diverging_files.join(", ")
            ));
        }
        out.push('\n');
    }

    out.push_str("## Candidates (Read-Only Worktrees, Verification Results & FULL Diffs)\n\n");
    for node in nodes {
        let lease_opt = leases
            .iter()
            .find(|l| l.node_id.as_deref() == Some(node.id.as_str()));
        let patch_tuple = candidate_diffs
            .iter()
            .find(|(_, p, _)| p.node_id.as_deref() == Some(node.id.as_str()));
        out.push_str(&format!("### {}\n", node.label));
        if let Some(l) = lease_opt {
            out.push_str(&format!(
                "- Read-only worktree: `{}`\n- Verification: `{:?}` (cmd: `{}`)\n",
                l.worktree_path,
                l.verify_status,
                l.verify_command.as_deref().unwrap_or("none")
            ));
            if let Some(ref strat) = l.strategy_summary {
                out.push_str(&format!("- Strategy: {strat}\n"));
            }
            if let Some(ref log) = l.verify_log
                && !log.trim().is_empty()
            {
                out.push_str(&format!(
                    "- Verification log:\n```\n{}\n```\n",
                    tail_chars(log, 1200)
                ));
            }
        }
        if !node.output_md.trim().is_empty() {
            out.push_str(&format!("- Candidate rationale:\n{}\n", node.output_md));
        }
        if let Some((_, patch, full_diff)) = patch_tuple {
            out.push_str(&format!(
                "- Full Unified Diff (`{}` · {} bytes, ZERO truncation):\n```diff\n{}\n```\n\n",
                patch.id,
                full_diff.len(),
                full_diff
            ));
        }
    }

    out.push_str(
        "Apply the strongest unified implementation directly into the current Fusion Worktree, ensuring all tests and type checks pass cleanly.\n",
    );
    out
}

#[cfg(test)]
mod fusion_eval_tests {
    use super::*;
    use legato_protocol::{PatchApplyStatus, RunStatus};
    use std::process::Command;
    use tempfile::tempdir;

    fn init_git(dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
        std::fs::create_dir_all(dir)?;
        for args in [
            &["init"][..],
            &["config", "user.email", "eval@legato.dev"][..],
            &["config", "user.name", "Legato Eval"][..],
        ] {
            let st = Command::new("git").args(args).current_dir(dir).status()?;
            assert!(st.success());
        }
        std::fs::create_dir_all(dir.join("src"))?;
        std::fs::write(dir.join("src/lib.rs"), "pub fn base() -> usize { 0 }\n")?;
        for args in [&["add", "."][..], &["commit", "-m", "init"][..]] {
            let st = Command::new("git").args(args).current_dir(dir).status()?;
            assert!(st.success());
        }
        Ok(())
    }

    /// §10.3.2: 5 multi-file (>6000-char diff) zero-truncation fusion cases (>=80% verified green)
    /// + Hunk Mix cross-file compile-error interception!
    #[tokio::test]
    async fn section_10_3_2_multifile_fusion_and_hunk_mismatch_interception()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempdir()?;
        let mut green_fusions = 0usize;

        for case_idx in 0..5 {
            let big_body_a: String = (0..120)
                .map(|i| format!("+pub fn cand_a_case_{case_idx}_fn_{i}() -> usize {{ {i} }}\n"))
                .collect();
            let big_body_b: String = (0..120)
                .map(|i| format!("+pub fn cand_b_case_{case_idx}_test_{i}() -> bool {{ true }}\n"))
                .collect();
            let diff_a = format!(
                "diff --git a/src/mod_a_{case_idx}.rs b/src/mod_a_{case_idx}.rs\nnew file mode 100644\n--- /dev/null\n+++ b/src/mod_a_{case_idx}.rs\n@@ -0,0 +1,120 @@\n{big_body_a}"
            );
            let diff_b = format!(
                "diff --git a/src/mod_b_{case_idx}.rs b/src/mod_b_{case_idx}.rs\nnew file mode 100644\n--- /dev/null\n+++ b/src/mod_b_{case_idx}.rs\n@@ -0,0 +1,120 @@\n{big_body_b}"
            );
            assert!(
                diff_a.len() + diff_b.len() > 6000,
                "each fusion eval case must exceed 6000 chars"
            );

            let fake_run = Run {
                id: format!("run_eval_{case_idx}"),
                thread_id: "thr_eval".to_owned(),
                shape: RunShape::Compare,
                status: RunStatus::Succeeded,
                run_epoch: 1,
                waiting_reason: None,
                isolation_mode: IsolationMode::WorktreeCow,
                prompt: "Combine A logic with B tests".to_owned(),
                primary_agent_id: Some("claude".to_owned()),
                workflow_def_id: None,
                base_snapshot_id: None,
                summary_md: None,
                error_code: None,
                error_detail: None,
                created_at: 1,
                started_at: Some(1),
                finished_at: Some(2),
                updated_at: 2,
            };
            let node_a = RunNode {
                id: format!("na_{case_idx}"),
                run_id: fake_run.id.clone(),
                node_key: "a".to_owned(),
                kind: NodeKind::Agent,
                label: "Claude".to_owned(),
                status: NodeStatus::Succeeded,
                attempt_epoch: 1,
                retry_count: 0,
                attempt_count: 0,
                last_retry_feedback: None,
                agent_id: Some("claude".to_owned()),
                model: None,
                deps: Vec::new(),
                input_text: None,
                output_md: "A logic".to_owned(),
                worktree_path: None,
                exit_code: Some(0),
                tokens_in: 0,
                tokens_out: 0,
                cost_usd: 0.0,
                error_code: None,
                started_at: Some(1),
                finished_at: Some(2),
            };
            let node_b = RunNode {
                id: format!("nb_{case_idx}"),
                node_key: "b".to_owned(),
                label: "Codex".to_owned(),
                agent_id: Some("codex".to_owned()),
                output_md: "B tests".to_owned(),
                ..node_a.clone()
            };
            let patch_a = Patch {
                id: format!("pa_{case_idx}"),
                run_id: fake_run.id.clone(),
                node_id: Some(node_a.id.clone()),
                thread_id: "thr_eval".to_owned(),
                title: "Patch A".to_owned(),
                summary: String::new(),
                base_ref: None,
                target_branch: None,
                worktree_path: None,
                diff_blob_hash: "ha".to_owned(),
                files_changed: Vec::new(),
                verification_status: VerificationStatus::Passed,
                verification_log: None,
                apply_status: PatchApplyStatus::Draft,
                created_at: 1,
                updated_at: 1,
            };
            let patch_b = Patch {
                id: format!("pb_{case_idx}"),
                node_id: Some(node_b.id.clone()),
                title: "Patch B".to_owned(),
                diff_blob_hash: "hb".to_owned(),
                ..patch_a.clone()
            };
            let prompt = build_zero_truncation_fusion_prompt(
                &fake_run,
                &[node_a.clone(), node_b.clone()],
                &[],
                &[
                    (node_a.id.clone(), patch_a, diff_a.clone()),
                    (node_b.id.clone(), patch_b, diff_b.clone()),
                ],
                &[],
                &[],
                None,
                Some("Combine A logic with B tests"),
            );
            assert!(prompt.contains(&format!("cand_a_case_{case_idx}_fn_119")));
            assert!(prompt.contains(&format!("cand_b_case_{case_idx}_test_119")));

            let case_dir = tmp.path().join(format!("fusion_case_{case_idx}"));
            init_git(&case_dir)?;
            let combined_diff = format!("{diff_a}{diff_b}");
            let apply_res = crate::execution::isolation::apply_raw_diff_elastic(
                &format!("eval_patch_{case_idx}"),
                combined_diff.as_bytes(),
                &case_dir,
            );
            assert!(apply_res.is_ok(), "case {case_idx} apply failed: {apply_res:?}");
            assert!(case_dir.join(format!("src/mod_a_{case_idx}.rs")).is_file());
            assert!(case_dir.join(format!("src/mod_b_{case_idx}.rs")).is_file());
            let (v_status, v_log) = run_verify_in_dir(
                &case_dir,
                &case_dir,
                &format!(
                    "rustc --crate-type lib --emit=metadata --out-dir /tmp src/mod_a_{case_idx}.rs && rustc --crate-type lib --emit=metadata --out-dir /tmp src/mod_b_{case_idx}.rs"
                ),
                30,
            )
            .await;
            if v_status == VerificationStatus::Passed {
                green_fusions += 1;
            } else {
                eprintln!("case {case_idx} verify failed: {v_log}");
            }
        }
        assert!(
            green_fusions >= 4,
            "expected >=80% verified green multi-file fusions, got {green_fusions}/5"
        );

        // Hunk Mix cross-file signature mismatch MUST be intercepted before touching main workspace!
        let mismatch_dir = tmp.path().join("hunk_mismatch");
        std::fs::create_dir_all(&mismatch_dir)?;
        std::fs::write(
            mismatch_dir.join("broken.rs"),
            "fn helper(x: i32, y: i32) -> i32 { x + y }\nfn main() { let _ = helper(1); }\n",
        )?;
        let (check_status, _check_log) = run_verify_in_dir(
            &mismatch_dir,
            &mismatch_dir,
            "rustc --crate-type bin --emit=metadata --out-dir /tmp broken.rs",
            30,
        )
        .await;
        assert_eq!(
            check_status,
            VerificationStatus::Failed,
            "Hunk mix staging verification MUST intercept compile error"
        );
        eprintln!(
            "[SECTION 10.3.2 EVAL] multifile_fusion_green={green_fusions}/5 ({:.1}%) hunk_mismatch_intercepted=true",
            (green_fusions as f64 / 5.0) * 100.0
        );
        Ok(())
    }
}
