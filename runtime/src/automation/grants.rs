use super::*;
use crate::adapter::ContextRun;
use std::process::Command;

// Resolve through the database, including workflow children and parallel
// members. A prompt, tool argument or client-provided option cannot mint a grant.
pub(crate) fn granted(db: &Connection, turn: i64, kind: &str, target: &str) -> Result<bool> {
    let info:Option<Value>=db.query_row("SELECT json_object('spec',json(a.spec),
        'writable',EXISTS(SELECT 1 FROM run_options o JOIN turns t ON t.id=o.turn WHERE o.turn=a.turn AND t.plan_mode=0 AND json_extract(o.settings,'$.access')='ask'),
        'current',
        a.rev=r.rev AND a.ended IS NULL AND r.removed=0 AND coalesce(a.graph_version,1)=1 AND settings.paused=0
        AND coalesce(a.member,'original')='original')
        FROM auto_turns a JOIN auto_rules r ON r.id=a.rule CROSS JOIN auto_settings settings WHERE a.turn=?",[turn],|r|r.get(0)).optional()?;
    let Some(v) = info else {
        return crate::review::granted(db, turn, kind, target);
    };
    let spec = &v["spec"];
    ensure!(spec["access"] != "read", "自动化仅允许只读分析");
    if v["current"] != 1 || spec["access"] != "scope" {
        return Ok(false);
    }
    match kind {
        "write" => {
            if v["writable"] != 1 {
                return Ok(false);
            }
            let root = Path::new(s(&spec["cwd"]));
            workspace::validate(root, target)?;
            Ok(arr(&spec["dirs"]).iter().any(|dir| {
                Path::new(target)
                    .parent()
                    .is_some_and(|p| p.starts_with(s(dir)))
            }))
        }
        "command" => {
            Ok(cfg!(target_os = "macos") && arr(&spec["commands"]).iter().any(|c| c == target))
        }
        _ => Ok(false),
    }
}

pub(crate) fn validate(ctx: &ContextRun<'_>, kind: &str, target: &str) -> Result<()> {
    ensure!(
        granted(&ctx.db.db, ctx.job.id, kind, target)?,
        "排队期间授权发生变化，操作已停止，请重新申请"
    );
    ctx.event("preauthorized", &json!({"kind":kind,"target":target}))
}
pub(crate) fn record(ctx: &ContextRun<'_>, path: &str) -> Result<()> {
    record_path(&ctx.db.db, ctx.job.id, &ctx.job.cwd, path)
}
pub(crate) fn record_path(db: &Connection, turn: i64, cwd: &str, path: &str) -> Result<()> {
    db.execute("INSERT OR REPLACE INTO auto_changes SELECT ?,?,? WHERE EXISTS(SELECT 1 FROM auto_turns WHERE turn=?)",
        params![cwd,path,triggers::stamp(&Path::new(cwd).join(path)),turn])?;
    Ok(())
}
// Noninteractive command grants never allow writes to the worktree. Scripts
// requiring write access must be run under a separate explicit approval.
pub(crate) fn command(
    ctx: &mut ContextRun<'_>,
    line: &str,
    program: Command,
) -> Result<(bool, String)> {
    validate(ctx, "command", line)?;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    let mut cmd = workspace::candidate_command(&dir, program)?;
    cmd.env("PYTHONDONTWRITEBYTECODE", "1")
        .env("CARGO_TARGET_DIR", dir.join("target"));
    workspace::run(Path::new(&ctx.job.cwd), cmd, || ctx.check())
}
