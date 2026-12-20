use std::process::Command;

use legato_db::Store;
use legato_protocol::{PatchApplyStatus, VerificationStatus};
use tempfile::tempdir;

use super::*;

#[test]
fn direct_snapshot_diff_and_lossless_rollback_including_github_dotfile()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let store = Store::open_in_memory()?;
    let ws = store.create_workspace(
        "Repo",
        &tmp.path().display().to_string(),
        legato_protocol::WorkspaceMode::Engineering,
        legato_protocol::IsolationMode::DirectSnapshot,
    )?;
    let thread = store.create_thread(
        &ws.id,
        None,
        "Snapshot test",
        legato_protocol::WorkspaceMode::Engineering,
    )?;

    // Seed files including `.github/workflows/ci.yml` and blocked `.env`
    std::fs::create_dir_all(tmp.path().join(".github/workflows"))?;
    std::fs::write(
        tmp.path().join("src.rs"),
        "fn main() {\n    println!(\"v1\");\n}\n",
    )?;
    std::fs::write(tmp.path().join(".github/workflows/ci.yml"), "name: CI\n")?;
    std::fs::write(tmp.path().join(".env"), "SECRET=do_not_capture\n")?;

    let (snap_id, manifest) = capture_snapshot(&store, tmp.path(), &thread.id, None, "pre_run")?;
    assert!(manifest.files.contains_key("src.rs"));
    assert!(manifest.files.contains_key(".github/workflows/ci.yml"));
    assert!(
        !manifest.files.contains_key(".env"),
        ".env must never be snapshotted"
    );

    // Mutate existing file, update `.github/workflows/ci.yml`, and create a new file
    std::fs::write(
        tmp.path().join("src.rs"),
        "fn main() {\n    println!(\"v2\");\n}\n",
    )?;
    std::fs::write(tmp.path().join(".github/workflows/ci.yml"), "name: CI v2\n")?;
    std::fs::write(tmp.path().join("extra.rs"), "pub const X: i32 = 1;\n")?;

    let computed = diff_workspace_against_manifest(&store, tmp.path(), &manifest)?;
    assert_eq!(computed.files_changed.len(), 3);
    assert!(computed.diff_text.contains("-    println!(\"v1\");"));
    assert!(computed.diff_text.contains("+    println!(\"v2\");"));
    assert!(computed.diff_text.contains(".github/workflows/ci.yml"));

    // Lossless atomic rollback restores v1 and deletes extra.rs, leaving .env untouched
    let restored = restore_snapshot(&store, &snap_id)?;
    assert_eq!(restored.restored_files, 2);
    assert_eq!(restored.removed_files, 1);
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("src.rs"))?,
        "fn main() {\n    println!(\"v1\");\n}\n"
    );
    assert!(!tmp.path().join("extra.rs").exists());
    assert_eq!(
        std::fs::read_to_string(tmp.path().join(".env"))?,
        "SECRET=do_not_capture\n"
    );
    Ok(())
}

#[test]
fn worktree_isolation_and_patch_apply_revert_cycle() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("lib.rs"), "pub fn answer() -> i32 { 41 }\n")?;

    // Initialize a real temporary git repo
    for args in [
        vec!["init", "-q"],
        vec!["config", "user.email", "test@legato.local"],
        vec!["config", "user.name", "Legato Test"],
        vec!["add", "lib.rs"],
        vec!["commit", "-q", "-m", "initial"],
    ] {
        let st = Command::new("git")
            .args(&args)
            .current_dir(&repo)
            .status()?;
        assert!(st.success(), "git {:?} failed", args);
    }

    let store = Store::open_in_memory()?;
    let ws = store.create_workspace(
        "GitRepo",
        &repo.display().to_string(),
        legato_protocol::WorkspaceMode::Engineering,
        legato_protocol::IsolationMode::WorktreeCow,
    )?;
    let thread = store.create_thread(
        &ws.id,
        None,
        "Worktree test",
        legato_protocol::WorkspaceMode::Engineering,
    )?;
    let run = store.create_run(
        &thread.id,
        legato_protocol::RunShape::Single,
        legato_protocol::IsolationMode::WorktreeCow,
        "fix answer",
        Some("claude"),
        None,
    )?;

    let lease = prepare_worktree(&home, &repo, &run.id)?;
    assert!(lease.worktree_path.is_dir());

    let (_snap_id, before) = capture_snapshot(
        &store,
        &lease.worktree_path,
        &thread.id,
        Some(&run.id),
        "pre_run",
    )?;

    // Agent edits ONLY inside the isolated worktree
    std::fs::write(
        lease.worktree_path.join("lib.rs"),
        "pub fn answer() -> i32 { 42 }\n",
    )?;
    // Main repo is still untouched!
    assert!(std::fs::read_to_string(repo.join("lib.rs"))?.contains("41"));

    let computed = diff_workspace_against_manifest(&store, &lease.worktree_path, &before)?;
    let patch = store.create_patch(
        &run.id,
        None,
        &thread.id,
        "Return 42",
        "Updated answer() to return 42",
        lease.base_ref.as_deref(),
        None,
        Some(&lease.worktree_path.display().to_string()),
        &computed.diff_text,
        &computed.files_changed,
    )?;

    // Verify inside worktree
    let verified = verify_patch_command(&store, &patch.id, &repo, "grep -q '42' lib.rs")?;
    assert_eq!(verified.verification_status, VerificationStatus::Passed);

    // Apply patch cleanly to main repo
    let applied = apply_patch_to_workspace(&store, &patch.id, &repo)?;
    assert_eq!(applied.apply_status, PatchApplyStatus::Applied);
    assert!(std::fs::read_to_string(repo.join("lib.rs"))?.contains("42"));

    // Revert patch cleanly
    let reverted = revert_patch_in_workspace(&store, &patch.id, &repo)?;
    assert_eq!(reverted.apply_status, PatchApplyStatus::Reverted);
    assert!(std::fs::read_to_string(repo.join("lib.rs"))?.contains("41"));

    cleanup_worktree(&lease);
    Ok(())
}
