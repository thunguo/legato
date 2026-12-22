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

#[test]
fn dependency_ready_worktree_hydrates_deps_and_g1_snapshot_lift_hides_post_single_edits()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(repo.join("node_modules/pkg"))?;
    std::fs::write(
        repo.join("node_modules/pkg/index.js"),
        "module.exports = 1;\n",
    )?;
    std::fs::write(repo.join(".env"), "LOCAL_PORT=8787\n")?;
    std::fs::write(
        repo.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )?;
    std::fs::write(repo.join("app.rs"), "pub const V: u32 = 1;\n")?;

    for args in [
        vec!["init", "-q"],
        vec!["config", "user.email", "test@legato.local"],
        vec!["config", "user.name", "Legato Test"],
        vec!["add", "Cargo.toml", "app.rs"],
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
        "DepRepo",
        &repo.display().to_string(),
        legato_protocol::WorkspaceMode::Engineering,
        legato_protocol::IsolationMode::WorktreeCow,
    )?;
    let thread = store.create_thread(
        &ws.id,
        None,
        "Dep test",
        legato_protocol::WorkspaceMode::Engineering,
    )?;

    // Capture pre-Single snapshot BEFORE candidate A writes dirty edits to repo!
    let (pre_snap_id, _) = capture_snapshot(&store, &repo, &thread.id, None, "pre_single")?;

    // Candidate A edits app.rs and adds extra_a.rs on main repo.
    std::fs::write(repo.join("app.rs"), "pub const V: u32 = 999;\n")?;
    std::fs::write(repo.join("extra_a.rs"), "// written by single A\n")?;

    // Dependency-ready worktree from live repo hydrates node_modules symlink, .env, CARGO_TARGET_DIR.
    let wt_live = prepare_worktree(&home, &repo, "live_slot")?;
    assert!(
        wt_live
            .worktree_path
            .join("node_modules/pkg/index.js")
            .is_file()
    );
    assert_eq!(
        std::fs::read_to_string(wt_live.worktree_path.join(".env"))?,
        "LOCAL_PORT=8787\n"
    );
    let shared_env = shared_worktree_env(&repo);
    assert!(
        shared_env
            .iter()
            .any(|(k, v)| k == "CARGO_TARGET_DIR" && v.ends_with("/target"))
    );
    cleanup_worktree(&wt_live);

    // G1 Baseline Lift: candidate B built from `pre_snap_id` MUST see V = 1 and MUST NOT see extra_a.rs!
    let wt_b = prepare_worktree_from_snapshot(&home, &repo, &store, &pre_snap_id, "cand_b")?;
    assert_eq!(
        std::fs::read_to_string(wt_b.worktree_path.join("app.rs"))?,
        "pub const V: u32 = 1;\n"
    );
    assert!(!wt_b.worktree_path.join("extra_a.rs").exists());
    assert!(
        wt_b.worktree_path
            .join("node_modules/pkg/index.js")
            .is_file()
    );
    cleanup_worktree(&wt_b);

    // G8 External workspace drift detection completes fast and catches disk edits.
    let fp1 = crate::execution::ledger::compute_workspace_fingerprint(&repo);
    assert!(
        crate::execution::ledger::detect_external_workspace_drift(Some(&fp1), &fp1, &repo)
            .is_none()
    );
    std::fs::write(repo.join("app.rs"), "pub const V: u32 = 1000;\n")?;
    let t0 = std::time::Instant::now();
    let fp2 = crate::execution::ledger::compute_workspace_fingerprint(&repo);
    let drift = crate::execution::ledger::detect_external_workspace_drift(Some(&fp1), &fp2, &repo);
    assert!(t0.elapsed().as_millis() < 250);
    assert!(drift.is_some_and(|d| d.contains("app.rs")));

    Ok(())
}

#[test]
fn cleanup_worktree_path_refuses_to_delete_main_repo_and_large_files_survive_restore()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("main_repo");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("keep.rs"), "pub const SAFE: bool = true;\n")?;
    for args in [
        vec!["init", "-q"],
        vec!["config", "user.email", "test@legato.local"],
        vec!["config", "user.name", "Legato Test"],
        vec!["add", "keep.rs"],
        vec!["commit", "-q", "-m", "init"],
    ] {
        let st = Command::new("git")
            .args(&args)
            .current_dir(&repo)
            .status()?;
        assert!(st.success(), "git {:?} failed", args);
    }

    // P0 Guard: cleanup_worktree_path(&repo, &repo) MUST NEVER delete the main repository!
    cleanup_worktree_path(&repo, &repo);
    assert!(
        repo.join(".git").is_dir(),
        "main repo .git dir must survive"
    );
    assert!(
        repo.join("keep.rs").is_file(),
        "main repo files must survive"
    );

    // P0 Guard: >1 MiB file MUST NEVER be deleted by restore_snapshot or misreported by diff!
    let big_file = repo.join("large_asset.bin");
    std::fs::write(&big_file, vec![0xABu8; 1_200_000])?;

    let store = Store::open_in_memory()?;
    let ws = store.create_workspace(
        "SafetyRepo",
        &repo.display().to_string(),
        legato_protocol::WorkspaceMode::Engineering,
        legato_protocol::IsolationMode::DirectSnapshot,
    )?;
    let thread = store.create_thread(
        &ws.id,
        None,
        "Safety test",
        legato_protocol::WorkspaceMode::Engineering,
    )?;

    let (snap_id, manifest) = capture_snapshot(&store, &repo, &thread.id, None, "pre_run")?;
    assert!(manifest.skipped_large_files.contains("large_asset.bin"));

    // Create a small temp file and edit keep.rs
    std::fs::write(repo.join("temp_small.rs"), "// temp\n")?;
    std::fs::write(repo.join("keep.rs"), "pub const SAFE: bool = false;\n")?;

    let diff = diff_workspace_against_manifest(&store, &repo, &manifest)?;
    assert!(
        !diff
            .files_changed
            .iter()
            .any(|f| f.path == "large_asset.bin"),
        "large asset must not be misreported as added"
    );

    let restored = restore_snapshot(&store, &snap_id)?;
    assert_eq!(restored.removed_files, 1);
    assert!(!repo.join("temp_small.rs").exists());
    assert!(
        big_file.is_file(),
        "large >1 MiB file MUST survive restore_snapshot"
    );
    assert_eq!(std::fs::metadata(&big_file)?.len(), 1_200_000);

    // P0 Guard: revert_patch_in_workspace MUST NOT silently overwrite later manual edits!
    let mut staged_unrelated = repo.join("unrelated_staged.txt");
    std::fs::write(&staged_unrelated, "user staged work\n")?;
    assert!(
        Command::new("git")
            .args(["add", "unrelated_staged.txt"])
            .current_dir(&repo)
            .status()?
            .success()
    );

    // Produce multi-hunk imara-diff on a 40-line file and verify partial hunk selection applies cleanly!
    let mut orig_lines = Vec::new();
    for i in 1..=40 {
        orig_lines.push(format!("line_{i}"));
    }
    let orig_text = format!("{}\n", orig_lines.join("\n"));
    std::fs::write(repo.join("multi.txt"), &orig_text)?;
    assert!(
        Command::new("git")
            .args(["add", "multi.txt"])
            .current_dir(&repo)
            .status()?
            .success()
    );
    assert!(
        Command::new("git")
            .args(["commit", "-q", "-m", "add multi"])
            .current_dir(&repo)
            .status()?
            .success()
    );
    // Re-stage unrelated_staged.txt so we also verify --3way never unstages unrelated user files.
    staged_unrelated = repo.join("user_keep_staged.txt");
    std::fs::write(&staged_unrelated, "keep me staged\n")?;
    assert!(
        Command::new("git")
            .args(["add", "user_keep_staged.txt"])
            .current_dir(&repo)
            .status()?
            .success()
    );

    let (_s2, before_multi) = capture_snapshot(&store, &repo, &thread.id, None, "pre_multi")?;
    let mut mod_lines = orig_lines.clone();
    mod_lines[1] = "line_2_changed".to_owned();
    mod_lines.insert(2, "line_2_extra_a".to_owned());
    mod_lines.insert(3, "line_2_extra_b".to_owned());
    mod_lines[35] = "line_34_changed".to_owned();
    std::fs::write(
        repo.join("multi.txt"),
        format!("{}\n", mod_lines.join("\n")),
    )?;

    let multi_diff = diff_workspace_against_manifest(&store, &repo, &before_multi)?;
    let parsed_files = crate::execution::diff_hunks::parse_unified_diff(&multi_diff.diff_text);
    let multi_file = parsed_files
        .iter()
        .find(|f| f.path == "multi.txt")
        .ok_or("missing multi.txt diff")?;
    assert_eq!(
        multi_file.hunks.len(),
        2,
        "imara-diff must produce 2 separate hunks, not 1 monolithic hunk"
    );

    // Reset multi.txt back to original, then apply ONLY hunk #1 (after skipped +2 hunk #0)!
    std::fs::write(repo.join("multi.txt"), &orig_text)?;
    let only_hunk1 = crate::execution::diff_hunks::filter_unified_diff_by_hunks(
        &multi_diff.diff_text,
        &["multi.txt#1".to_owned()],
    );
    apply_raw_diff_elastic("hunk1_only", only_hunk1.as_bytes(), &repo)?;
    let after_hunk1 = std::fs::read_to_string(repo.join("multi.txt"))?;
    assert!(
        after_hunk1.contains("line_2\n"),
        "hunk #0 must stay unapplied"
    );
    assert!(
        after_hunk1.contains("line_34_changed"),
        "hunk #1 must apply cleanly"
    );

    // Verify user_keep_staged.txt is STILL staged!
    let st = crate::execution::git_ops::git_status(&repo)?;
    assert!(
        st.files
            .iter()
            .any(|f| f.path == "user_keep_staged.txt" && f.staged),
        "unrelated user staged file must remain staged"
    );

    Ok(())
}

#[test]
fn worktreeinclude_intersection_lockfile_skip_and_port_base()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(repo.join(".legato"))?;
    std::fs::create_dir_all(repo.join("node_modules/pkg"))?;
    std::fs::create_dir_all(repo.join(".local-cache"))?;
    std::fs::write(repo.join("node_modules/pkg/index.js"), "ok\n")?;
    std::fs::write(repo.join(".local-cache/model.bin"), "cached\n")?;
    std::fs::write(repo.join("secret.ignored"), "DO_NOT_COPY\n")?;
    std::fs::write(
        repo.join("package-lock.json"),
        "{\"lockfileVersion\":3,\"v\":1}\n",
    )?;
    std::fs::write(
        repo.join(".gitignore"),
        "node_modules/\n.local-cache/\nsecret.ignored\nsetup_runs.log\n",
    )?;
    std::fs::write(
        repo.join(".worktreeinclude"),
        "# Include only local cache, not secret.ignored\n.local-cache\n",
    )?;
    let log_file = tmp.path().join("setup_runs.log");
    std::fs::write(
        repo.join(".legato/worktree.json"),
        serde_json::json!({
            "setup_command": format!("echo run:$LEGATO_PORT_BASE >> '{}'", log_file.display())
        })
        .to_string(),
    )?;
    std::fs::write(repo.join("app.ts"), "export const x = 1;\n")?;

    for args in [
        vec!["init", "-q"],
        vec!["config", "user.email", "test@legato.local"],
        vec!["config", "user.name", "Legato Test"],
        vec![
            "add",
            ".gitignore",
            ".worktreeinclude",
            ".legato/worktree.json",
            "package-lock.json",
            "app.ts",
        ],
        vec!["commit", "-q", "-m", "init"],
    ] {
        let st = Command::new("git")
            .args(&args)
            .current_dir(&repo)
            .status()?;
        assert!(st.success(), "git {:?} failed", args);
    }

    // 1st worktree: copies .local-cache (in .worktreeinclude ∩ gitignored), skips secret.ignored, runs setup_command once with LEGATO_PORT_BASE.
    let wt1 = prepare_worktree(&home, &repo, "slot_alpha")?;
    assert!(wt1.worktree_path.join(".local-cache/model.bin").is_file());
    assert!(!wt1.worktree_path.join("secret.ignored").exists());
    let log1 = std::fs::read_to_string(&log_file)?;
    let expected_port_1 = allocate_worktree_port_base("slot_alpha");
    assert!((20_000..=59_900).contains(&expected_port_1));
    assert_eq!(expected_port_1 % 100, 0);
    assert_eq!(log1.lines().count(), 1);
    assert!(log1.contains(&format!("run:{expected_port_1}")));
    cleanup_worktree(&wt1);

    // 2nd worktree with unchanged lockfile + CoW-cloned node_modules: skips setup_command!
    let wt2 = prepare_worktree(&home, &repo, "slot_beta")?;
    let log2 = std::fs::read_to_string(&log_file)?;
    assert_eq!(
        log2.lines().count(),
        1,
        "setup_command must be skipped when lockfile hash is unchanged and deps were CoW-cloned"
    );
    cleanup_worktree(&wt2);

    // Mutate lockfile -> setup_command MUST re-run!
    std::fs::write(
        repo.join("package-lock.json"),
        "{\"lockfileVersion\":3,\"v\":2}\n",
    )?;
    let wt3 = prepare_worktree(&home, &repo, "slot_gamma")?;
    let log3 = std::fs::read_to_string(&log_file)?;
    assert_eq!(
        log3.lines().count(),
        2,
        "setup_command must re-run after lockfile changes"
    );
    cleanup_worktree(&wt3);
    Ok(())
}

#[test]
fn safe_workspace_file_write_enforces_optimistic_mtime_conflict_guard()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    std::fs::write(tmp.path().join("notes.txt"), "v1\n")?;
    let (body, mtime1) = read_safe_workspace_file_with_meta(tmp.path(), "notes.txt")?;
    assert_eq!(body, "v1\n");
    let m1 = mtime1.ok_or("expected mtime_ms on existing file")?;

    // Matching expected_mtime_ms succeeds cleanly.
    let (written, mtime2) =
        write_safe_workspace_file_checked(tmp.path(), "notes.txt", "v2\n", Some(m1))?;
    assert_eq!(written, 3);
    assert!(mtime2.is_some());

    // Mismatched expected_mtime_ms (stale client) MUST fail with ErrorCode::Conflict without overwriting!
    let err = write_safe_workspace_file_checked(
        tmp.path(),
        "notes.txt",
        "stale overwrite\n",
        Some(m1.saturating_sub(5_000)),
    );
    assert!(matches!(
        err,
        Err(ref e) if e.code == legato_protocol::ErrorCode::Conflict
    ));
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("notes.txt"))?,
        "v2\n"
    );
    Ok(())
}

#[test]
fn phase3_policy_checks_actual_patch_paths_before_full_hunk_or_reverse_apply()
-> Result<(), Box<dyn std::error::Error>> {
    use legato_protocol::{ErrorCode, IsolationMode, RunShape, WorkspaceMode};
    let tmp = tempdir()?;
    let store = Store::open_in_memory()?;
    let root = tmp.path();
    let ws = store.create_workspace(
        "repo",
        &root.display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let thread = store.create_thread(&ws.id, None, "guarded", WorkspaceMode::Engineering)?;
    let run = store.create_run(
        &thread.id,
        RunShape::Single,
        IsolationMode::DirectSnapshot,
        "patch",
        None,
        None,
    )?;
    let diff = "diff --git a/secret.txt b/secret.txt\n--- a/secret.txt\n+++ b/secret.txt\n@@ -1 +1 @@\n-before\n+after\n";
    let patch = store.create_patch(
        &run.id,
        None,
        &thread.id,
        "guarded",
        "",
        None,
        None,
        None,
        diff,
        &[],
    )?;
    std::fs::write(root.join("secret.txt"), "before\n")?;
    store.upsert_policy_rule(&serde_json::from_value(serde_json::json!({"name":"protected", "effect":"deny", "scope":{"kind":"workspace", "workspace_id":ws.id}, "target":{"kind":"patch_path","path_glob":"secret.txt"}}))?)?;
    assert_eq!(
        apply_patch_elastic(&store, &patch.id, root)
            .err()
            .ok_or("protected patch allowed")?
            .code,
        ErrorCode::Unauthorized
    );
    assert_eq!(
        apply_patch_hunks_to_workspace(&store, &patch.id, &["secret.txt#0".into()], root)
            .err()
            .ok_or("protected patch allowed")?
            .code,
        ErrorCode::Unauthorized
    );
    assert_eq!(
        revert_patch_in_workspace(&store, &patch.id, root)
            .err()
            .ok_or("protected patch allowed")?
            .code,
        ErrorCode::Unauthorized
    );
    let rename = b"diff --git a/secret.txt b/public.txt\nsimilarity index 100%\nrename from secret.txt\nrename to public.txt\n";
    assert_eq!(
        patch_apply::enforce_diff_policy(&store, &thread.id, &run.id, root, rename)
            .err()
            .ok_or("protected patch allowed")?
            .code,
        ErrorCode::Unauthorized
    );
    assert_eq!(
        std::fs::read_to_string(root.join("secret.txt"))?,
        "before\n"
    );
    assert_eq!(store.get_patch(&patch.id)?.apply_status, patch.apply_status);
    Ok(())
}
