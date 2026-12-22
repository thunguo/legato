use super::*;
use legato_protocol::{IsolationMode, WorkspaceMode};
use std::time::{Duration, Instant};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

fn edit(file: &str, old: &str, new: &str) -> String {
    super::super::snapshot::unified_diff_file(file, old, new, "modified").0
}
fn recipe(root: &Path, command: &str) -> std::io::Result<()> {
    fs::create_dir_all(root.join(".legato"))?;
    fs::write(
        root.join(".legato/worktree.json"),
        serde_json::json!({"verify_command":command,"merge_verify_timeout_secs":1}).to_string(),
    )
}
fn fixture(root: &Path, shape: RunShape, diff: &str) -> Result<(Store, String, Patch)> {
    let store = Store::open_in_memory()?;
    let ws = store.create_workspace(
        "repo",
        &root.display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::WorktreeCow,
    )?;
    let thread = store.create_thread(&ws.id, None, "merge", WorkspaceMode::Engineering)?;
    let run = store.create_run(
        &thread.id,
        shape,
        IsolationMode::WorktreeCow,
        "edit",
        None,
        None,
    )?;
    let patch = store.create_patch(
        &run.id,
        None,
        &thread.id,
        "patch",
        "",
        None,
        None,
        None,
        diff,
        &[],
    )?;
    Ok((store, ws.id, patch))
}

#[test]
fn late_conflict_keeps_every_branch_and_shared_tree_and_cleans_stage() -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("shared");
    fs::create_dir(&root)?;
    fs::write(root.join("same"), "old\n")?;
    fs::write(root.join("other"), "other\n")?;
    let mut branches = Vec::new();
    for (key, file, old) in [
        ("z", "same", "old\n"),
        ("b", "same", "old\n"),
        ("a", "other", "other\n"),
    ] {
        let child = temp.path().join(key);
        fs::create_dir(&child)?;
        fs::write(child.join(file), format!("{key}\n"))?;
        branches.push((
            key.to_owned(),
            edit(file, old, &fs::read_to_string(child.join(file))?).into_bytes(),
        ));
    }
    let mut stage = Stage::new(&root)?;
    let path = stage.path.clone();
    let err = stage.join(&mut branches).err().ok_or("accepted overlap")?;
    drop(stage);
    assert!(
        err.detail.contains("'z'") && err.detail.contains("same"),
        "{err:?}"
    );
    assert!(!path.exists());
    assert_eq!(fs::read_to_string(root.join("same"))?, "old\n");
    assert_eq!(fs::read_to_string(root.join("other"))?, "other\n");
    for (key, file) in [("a", "other"), ("b", "same"), ("z", "same")] {
        assert_eq!(
            fs::read_to_string(temp.path().join(key).join(file))?,
            format!("{key}\n")
        );
    }
    Ok(())
}

#[test]
fn join_verifies_combined_snapshot_once_and_discards_checker_writes() -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let old = "one\ntwo\nthree\nfour\nfive\nsix\nseven\n";
    fs::write(root.join("file"), old)?;
    fs::create_dir(root.join("node_modules"))?;
    fs::write(root.join("node_modules/dep"), "clean\n")?;
    recipe(
        root,
        "grep -q ONE file && grep -q SEVEN file && grep -q clean node_modules/dep && echo touched > node_modules/dep && echo generated > file && touch generated",
    )?;
    let (store, _, patch) = fixture(root, RunShape::Dag, "")?;
    let mut branches = vec![
        (
            "z".into(),
            edit("file", old, &old.replace("one", "ONE")).into_bytes(),
        ),
        (
            "a".into(),
            edit("file", old, &old.replace("seven", "SEVEN")).into_bytes(),
        ),
    ];
    let mut stage = Stage::new(root)?;
    stage.join(&mut branches)?;
    assert_eq!(branches[0].0, "a");
    let result = stage
        .verify(&store, &patch.thread_id, &patch.run_id, None)?
        .ok_or("missing verification")?;
    assert_eq!(result.0, VerificationStatus::Passed, "{}", result.1);
    assert_eq!(fs::read_to_string(root.join("file"))?, old);
    assert_eq!(
        fs::read_to_string(root.join("node_modules/dep"))?,
        "clean\n"
    );
    stage.publish(Some((&store, &patch.thread_id, &patch.run_id)))?;
    assert_eq!(
        fs::read_to_string(root.join("file"))?,
        old.replace("one", "ONE").replace("seven", "SEVEN")
    );
    assert!(!root.join("generated").exists());
    Ok(())
}

#[test]
fn adoption_failure_requires_exact_force_or_repair_and_never_bypasses_policy() -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::write(root.join("file"), "old\n")?;
    recipe(root, "echo broken >&2; echo polluted > file; exit 4")?;
    let (store, _, patch) = fixture(root, RunShape::Compare, &edit("file", "old\n", "new\n"))?;
    let err = apply_candidate(&store, &patch.id, root, &[], true, None)
        .err()
        .ok_or("ignored verification")?;
    let failed = store.get_patch(&patch.id)?;
    assert_eq!(failed.verification_status, VerificationStatus::Failed);
    assert_eq!(failed.apply_status, PatchApplyStatus::Draft);
    assert_eq!(
        failed.verification_log.as_deref(),
        Some(err.detail.as_str())
    );
    assert!(err.detail.contains("broken"));
    let token = err
        .detail
        .lines()
        .next()
        .and_then(|s| s.split_once("token="))
        .ok_or("missing force token")?
        .1;
    assert_eq!(token.len(), 64);
    let seed = repair_seed(&store, failed.clone(), root, &[], token)?;
    assert!(String::from_utf8_lossy(&seed).contains("+new"));
    assert!(apply_candidate(&store, &patch.id, root, &[], true, Some("wrong")).is_err());
    fs::write(root.join("unrelated"), "drift\n")?;
    assert!(apply_candidate(&store, &patch.id, root, &[], true, Some(token)).is_err());
    fs::remove_file(root.join("unrelated"))?;
    let mut rule = legato_protocol::PolicyUpsertParams {
        id: None,
        name: "Protected file".into(),
        effect: PolicyEffect::Deny,
        scope: legato_protocol::PolicyScope::Session {
            thread_id: patch.thread_id.clone(),
        },
        origin: legato_protocol::PolicyOrigin::UserConfigured,
        target: legato_protocol::PolicyTarget::PatchPath {
            path_glob: "file".into(),
        },
        enabled: true,
        reason: None,
    };
    let guard = store.upsert_policy_rule(&rule)?;
    let blocked = apply_candidate(&store, &patch.id, root, &[], true, Some(token))
        .err()
        .ok_or("force bypassed guardrail")?;
    assert_eq!(blocked.code, ErrorCode::Unauthorized);
    rule.id = Some(guard.id);
    rule.enabled = false;
    store.upsert_policy_rule(&rule)?;
    fs::write(root.join("file"), "other\n")?;
    assert!(repair_seed(&store, failed, root, &[], token).is_err());
    fs::write(root.join("file"), "old\n")?;
    assert_eq!(
        apply_candidate(&store, &patch.id, root, &[], true, Some(token))?
            .0
            .apply_status,
        PatchApplyStatus::Applied
    );
    assert_eq!(fs::read_to_string(root.join("file"))?, "new\n");
    assert!(apply_candidate(&store, &patch.id, root, &[], true, Some(token)).is_err());
    Ok(())
}

#[test]
fn timeout_and_workspace_opt_out() -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::write(root.join("file"), "old\n")?;
    recipe(root, "echo start; while :; do :; done")?;
    let (store, ws, patch) = fixture(root, RunShape::Compare, &edit("file", "old\n", "new\n"))?;
    let start = Instant::now();
    let err = apply_candidate(&store, &patch.id, root, &[], false, None)
        .err()
        .ok_or("timeout ignored")?;
    assert!(err.detail.contains("timed out after 1s"), "{err:?}");
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(fs::read_to_string(root.join("file"))?, "old\n");
    assert_eq!(store.merge_verify_override(&ws)?, None);
    store.set_merge_verify_override(&ws, false)?;
    assert_eq!(store.merge_verify_override(&ws)?, Some(false));
    apply_candidate(&store, &patch.id, root, &[], false, None)?;
    assert_eq!(fs::read_to_string(root.join("file"))?, "new\n");
    Ok(())
}

#[test]
fn late_disk_change_blocks_every_file() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::write(root.join("a"), "old\n")?;
    fs::write(root.join("b"), "old\n")?;
    let mut stage = Stage::new(root)?;
    stage.patch(
        format!(
            "{}{}",
            edit("a", "old\n", "new\n"),
            edit("b", "old\n", "new\n")
        )
        .as_bytes(),
        None,
    )?;
    fs::write(root.join("b"), "manual\n")?;
    assert!(stage.publish(None).is_err());
    assert_eq!(fs::read_to_string(root.join("a"))?, "old\n");
    assert_eq!(fs::read_to_string(root.join("b"))?, "manual\n");
    Ok(())
}

#[test]
fn drift_merge_checks_dirty_result_and_preserves_users_index() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let base = "a\nb\nc\nd\ne\nf\n";
    fs::write(root.join("file"), base)?;
    recipe(
        root,
        "grep -q manual file && grep -q agent file && echo verified",
    )?;
    // Build the fixture only in a temporary directory. Its index deliberately
    // holds a third version of the same file, distinct from HEAD and disk.
    output(git(root).args(["init", "-q"]))?;
    output(git(root).args(["add", "file"]))?;
    let tree = oid(git(root).arg("write-tree"))?;
    let head = oid(git(root).args([
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.org",
        "commit-tree",
        &tree,
        "-m",
        "fixture",
    ]))?;
    output(git(root).args(["update-ref", "HEAD", &head]))?;
    fs::write(root.join("file"), "staged\n")?;
    output(git(root).args(["add", "file"]))?;
    let index = fs::read(root.join(".git/index"))?;
    fs::write(root.join("file"), base.replace("b\n", "manual\n"))?;
    let (store, _, patch) = fixture(
        root,
        RunShape::Single,
        &edit("file", base, &base.replace("d\n", "agent\n")),
    )?;
    let (applied, mode) = apply_candidate(&store, &patch.id, root, &[], false, None)?;
    assert_eq!(mode, PatchApplyMode::ThreeWay);
    assert_eq!(applied.verification_status, VerificationStatus::Passed);
    assert_eq!(
        fs::read_to_string(root.join("file"))?,
        "a\nmanual\nc\nagent\ne\nf\n"
    );
    assert_eq!(fs::read(root.join(".git/index"))?, index);
    Ok(())
}

#[test]
fn partial_merge_decision_cannot_authorize_a_different_selection() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::write(root.join("a"), "old\n")?;
    fs::write(root.join("b"), "old\n")?;
    recipe(root, "exit 0")?;
    let diff = format!(
        "{}{}",
        edit("a", "old\n", "first\n"),
        edit("b", "old\n", "second\n")
    );
    let (store, _, patch) = fixture(root, RunShape::Compare, &diff)?;
    let selected = ["a#0".to_owned()];
    let err = apply_candidate_with_command(
        &store,
        &patch.id,
        root,
        &selected,
        true,
        None,
        Some("grep -q first a && grep -q old b && echo selected; exit 1"),
    )
    .err()
    .ok_or("ignored explicit check")?;
    assert!(err.detail.lines().any(|s| s == "selected"), "{err:?}");
    let token = err
        .detail
        .lines()
        .next()
        .and_then(|s| s.split_once("token="))
        .ok_or("missing token")?
        .1;
    for ids in [vec![], vec!["b#0".into()]] {
        assert!(apply_candidate(&store, &patch.id, root, &ids, false, Some(token)).is_err());
    }
    assert_eq!(fs::read_to_string(root.join("a"))?, "old\n");
    apply_candidate(&store, &patch.id, root, &selected, false, Some(token))?;
    assert_eq!(fs::read_to_string(root.join("a"))?, "first\n");
    assert_eq!(fs::read_to_string(root.join("b"))?, "old\n");
    Ok(())
}
