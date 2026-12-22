use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn dispatch_reserves_before_invocation_and_never_reports_lost_replies_as_success() -> TestResult {
    let db = Store::open_in_memory()?;
    let scope = EffectScope::Workspace("ws");
    let key = dispatch(&db, scope, Op::GitPush, |key| {
        assert_eq!(db.external_side_effect(key)?.status, Status::Pending);
        Ok(key.to_owned())
    })?;
    assert_eq!(db.external_side_effect(&key)?.status, Status::Completed);
    let mut lost = String::new();
    let result: Result<(), _> = dispatch(&db, scope, Op::GitPush, |key| {
        lost = key.to_owned();
        Err(RpcError::new(ErrorCode::Conflict, "remote disconnected"))
    });
    assert!(result.is_err());
    assert_eq!(db.external_side_effect(&lost)?.status, Status::Unknown);
    let read = dispatch(&db, scope, Op::ForgeRead, |key| Ok(key.to_owned()))?;
    assert_eq!(db.external_side_effect(&read)?.op, "forge.read");
    let mut called = false;
    let stale = EffectScope::Node {
        run_id: "missing",
        node_id: "missing",
        attempt_epoch: 2,
    };
    assert!(
        dispatch(&db, stale, Op::GitPush, |_| {
            called = true;
            Ok(())
        })
        .is_err()
    );
    assert!(!called);
    Ok(())
}

#[test]
fn explicit_git_and_forge_commands_receive_separate_keys_without_persisting_arguments() -> TestResult
{
    let db = Store::open_in_memory()?;
    let scope = EffectScope::Workspace("ws");
    for (cmd, op, header) in [
        ("git push origin main", "git.push", true),
        ("git -C repo push", "git.push", true),
        (
            "gh api /issues -f body='private; body'",
            "forge.write",
            true,
        ),
        ("glab api -X DELETE /issues/1", "forge.write", true),
        (
            "gh api /issues --method GET -f limit=1",
            "forge.read",
            false,
        ),
        ("gh pr comment 3 --body 'private'", "forge.write", false),
    ] {
        let mut line = cmd.to_owned();
        let audit = CommandEffects::reserve(&db, scope, &mut line)?;
        assert_eq!(audit.keys.len(), 1);
        let key = audit.keys[0].clone();
        assert_eq!(line.contains(&format!("Idempotency-Key: {key}")), header);
        audit.finish(&db, Some(true))?;
        let effect = db.external_side_effect(&key)?;
        assert_eq!(effect.status, Status::Completed);
        assert_eq!(effect.op, op);
        assert!(!effect.summary.contains("private"));
    }
    for cmd in [
        "echo 'git push'",
        "git push --dry-run",
        "git status",
        "echo gh api",
    ] {
        let mut line = cmd.to_owned();
        assert!(
            CommandEffects::reserve(&db, scope, &mut line)?
                .keys
                .is_empty()
        );
        assert_eq!(line, cmd);
    }
    let mut chain = "git push && gh issue close 2".to_owned();
    let audit = CommandEffects::reserve(&db, scope, &mut chain)?;
    assert_eq!(audit.keys.len(), 2);
    let keys = audit.keys.clone();
    audit.finish(&db, Some(false))?;
    for key in keys {
        assert_eq!(db.external_side_effect(&key)?.status, Status::Unknown);
    }
    Ok(())
}
