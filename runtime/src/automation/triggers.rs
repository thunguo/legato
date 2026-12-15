use super::*;
use std::{collections::BTreeSet, fs, process::Command};

pub(super) fn queue(
    db: &Connection,
    rid: i64,
    event: &str,
    detail: &Value,
    due: i64,
    batch: &str,
) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO auto_queue(rule,event,detail,due,batch) VALUES(?,?,?,?,?)",
        params![rid, event, detail, due, batch],
    )?;
    Ok(())
}
fn next(db: &Connection, d: &Value, at: i64) -> Result<Option<i64>> {
    match s(&d["trigger"]) {
        "interval" => Ok(Some(at + 60 * n(&d["minutes"]))),
        "daily" | "weekly" => {
            // Compute the next local calendar date, not a fixed 86400 second delta.
            let day = if d["trigger"] == "daily" {
                -1
            } else {
                n(&d["day"])
            };
            Ok(Some(db.query_row("WITH RECURSIVE seq(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM seq WHERE i<8), days(d) AS (SELECT date(?1,'unixepoch','localtime','+'||i||' days') FROM seq)
            SELECT min(unixepoch(d||' '||?2,'utc')) FROM days WHERE (?3=-1 OR CAST(strftime('%w',d) AS INTEGER)=?3) AND unixepoch(d||' '||?2,'utc')>?1",params![at,s(&d["time"]),day],|r|r.get(0))?))
        }
        _ => Ok(None),
    }
}
fn git_command(root: &Path) -> Command {
    let mut cmd = Command::new("/usr/bin/git");
    cmd.current_dir(root)
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "--no-pager",
            "--literal-pathspecs",
            "--no-replace-objects",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ]);
    cmd
}
fn git(root: &Path, args: &[&str]) -> Result<String> {
    let out = git_command(root).args(args).output()?;
    ensure!(
        out.status.success(),
        "无法读取 Git 历史，请检查目录、提交和分支"
    );
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}
// Opt in separately from the trigger. Both queries address the same immutable
// commit. Never pass an empty path list to git show (it means all files).
fn commit_patch(root: &Path, hash: &str) -> Result<String> {
    use std::{io::Read, process::Stdio};
    const LIMIT: usize = 48 * 1024;
    let mut show = git_command(root);
    show.args([
        "show",
        "--format=",
        "--no-color",
        "--relative",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--diff-merges=first-parent",
        "--submodule=short",
    ]);
    let raw = show.args(["--raw", "-z", hash, "--", "."]).output()?;
    ensure!(raw.status.success(), "无法读取提交文件列表");
    let mut entries = raw.stdout.split(|&x| x == 0);
    let mut paths = vec![];
    let mut skipped = 0;
    while let Some(header) = entries.next().filter(|v| !v.is_empty()) {
        let mut modes = std::str::from_utf8(header)?
            .trim_start_matches(':')
            .split_whitespace();
        let name = std::str::from_utf8(entries.next().context("提交路径缺失")?)?;
        let regular = (0..2).all(|_| matches!(modes.next(), Some("000000" | "100644" | "100755")));
        if !regular || paths.len() >= 25 || workspace::validate(root, name).is_err() {
            skipped += 1;
            continue;
        }
        paths.push(name);
    }
    let mut result = String::new();
    if skipped > 0 {
        result.push_str(&format!("[有 {skipped} 个受限或超量文件未附补丁]\n"));
    }
    if paths.is_empty() {
        return Ok(result);
    }
    let mut child = git_command(root)
        .args([
            "show",
            "--format=",
            "--no-color",
            "--relative",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--diff-merges=first-parent",
            "--submodule=short",
            "--patch",
            hash,
            "--",
        ])
        .args(paths)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .context("缺少 Git 输出")?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes);
    let truncated = bytes.len() > LIMIT;
    if truncated || read.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    read?;
    ensure!(truncated || status.success(), "提交补丁不可用");
    bytes.truncate(LIMIT);
    result.push_str(&String::from_utf8_lossy(&bytes));
    if truncated {
        result.push_str("\n[补丁超出 48 KiB，已截断]");
    }
    Ok(result)
}
pub(super) fn stamp(p: &Path) -> String {
    fs::symlink_metadata(p)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| format!("{}:{:?}", m.len(), m.modified().ok()))
        .unwrap_or_default()
}
fn walk(root: &Path, dir: &Path, files: &mut Value, remaining: &mut usize) -> Result<()> {
    for child in fs::read_dir(dir)? {
        ensure!(*remaining > 0, "监听范围超过 20000 项，请缩小目录");
        *remaining -= 1;
        let child = child?;
        let path = child.path();
        let ty = child.file_type()?;
        let Some(rel) = path.strip_prefix(root)?.to_str() else {
            continue;
        };
        if ty.is_symlink() || workspace::validate(root, rel).is_err() {
            continue;
        }
        if ty.is_dir() {
            walk(root, &path, files, remaining)?
        } else if ty.is_file() {
            files[rel] = json!(stamp(&path))
        }
    }
    Ok(())
}
fn observe(d: &Value) -> Result<Value> {
    let p = Path::new(s(&d["cwd"]));
    match s(&d["trigger"]) {
        "git" => {
            ensure!(p.canonicalize()? == p, "项目位置已改变");
            git(p, &["rev-parse", "--show-toplevel"])?;
            let head = git(p, &["rev-parse", "--verify", "HEAD"]).or_else(|e| {
                if git(p, &["rev-list", "--all", "--max-count=1"])?.is_empty() {
                    Ok(String::new())
                } else {
                    Err(e)
                }
            })?;
            Ok(json!({"head":head}))
        }
        "files" => {
            let mut obj = json!({});
            let dir = if s(&d["watch"]).is_empty() {
                p.canonicalize()?
            } else {
                workspace::validate(p, s(&d["watch"]))?
            };
            ensure!(p.canonicalize()? == p, "原项目路径已改变");
            walk(p, &dir, &mut obj, &mut 20000)?;
            Ok(obj)
        }
        _ => Ok(json!({})),
    }
}
pub(super) fn reset(db: &Connection, id: i64, d: &Value, at: i64) -> Result<()> {
    let seen = observe(d)?;
    db.execute(
        "UPDATE auto_rules SET baseline=?,next=?,problem=NULL WHERE id=?",
        params![seen, next(db, d, at)?, id],
    )?;
    Ok(())
}
fn batch(db: &Connection, id: i64, kind: &str, merge: bool) -> Result<String> {
    if merge&&let Some(key)=db.query_row("SELECT batch FROM auto_queue WHERE rule=? AND session IS NULL AND skipped=0 AND json_extract(detail,'$.kind')=? ORDER BY id DESC LIMIT 1",params![id,kind],|r|r.get::<_,String>(0)).optional()?{
        return Ok(key)
    }
    Ok(Uuid::new_v4().to_string())
}
fn scan(db: &mut Connection, old: &Value, at: i64) -> Result<()> {
    let id = n(&old["id"]);
    let d = &old["spec"];
    let kind = s(&d["trigger"]);
    let policy = s(&d["policy"]);
    let before = &old["baseline"];
    let after = observe(d)?;
    let mut items = Vec::new();
    let mut due = old["next"].as_i64();
    let mut paths = vec![];
    let changed = before != &after;
    let mut dirty = changed || old["problem"].is_string();
    match kind {
        "git" if changed => {
            let head = s(&after["head"]);
            ensure!(!head.is_empty(), "提交历史已改变，请重新核对监听分支");
            let base = s(&before["head"]);
            let range = if base.is_empty() {
                head.to_owned()
            } else {
                format!("{base}..{head}")
            };
            let root = Path::new(s(&d["cwd"]));
            let hashes = git(
                root,
                &["rev-list", "--reverse", "--topo-order", &range, "--"],
            )?;
            for hash in hashes.lines() {
                ensure!(
                    hash.len() >= 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
                    "提交标识无效"
                );
                let stat = git(
                    root,
                    &[
                        "show",
                        "--format=",
                        "--stat=80,50,25",
                        "--relative",
                        "--diff-merges=first-parent",
                        "--no-ext-diff",
                        "--no-textconv",
                        hash,
                        "--",
                        ".",
                    ],
                )?;
                let mut event = json!({"kind":"git","commit":hash,"stat":stat,"at":at});
                if d["includePatch"] == true {
                    event["patch"] = json!(commit_patch(root, hash).unwrap_or_else(|_| {
                        "[未能读取该提交的补丁，请核对原始提交]".to_string()
                    }));
                }
                items.push((format!("git-{hash}"), event));
            }
        }
        "files" if changed => {
            let names = before
                .as_object()
                .unwrap()
                .keys()
                .chain(after.as_object().unwrap().keys())
                .collect::<BTreeSet<_>>();
            for k in names {
                if before[k] != after[k] {
                    paths.push(k)
                }
            }
        }
        "daily" | "weekly" | "interval" => {
            let mut start = None;
            let mut last = 0;
            let mut count = 0;
            while let Some(t) = due.filter(|&t| t <= at) {
                dirty = true;
                if policy != "skip" || at - t < 60 {
                    start.get_or_insert(t);
                    last = t;
                    count += 1;
                    if policy == "each" {
                        items.push((format!("clock-{t}"), json!({"kind":"time","at":t})))
                    }
                }
                if kind == "interval" && policy == "merge" {
                    let step = n(&d["minutes"]) * 60;
                    let rest = (at - t) / step;
                    last = t + rest * step;
                    count += rest;
                    due = Some(last + step);
                } else if kind == "interval" && policy == "skip" && at - t >= 60 {
                    let step = n(&d["minutes"]) * 60;
                    due = Some(t + ((at - t) / step).max(1) * step);
                } else {
                    due = next(db, d, t)?
                }
                if items.len() >= 1024 {
                    break;
                }
            }
            if policy != "each"
                && let Some(t) = start
            {
                items.push((
                    format!("clock-{t}"),
                    json!({"kind":"time","at":t,"through":last,"count":count}),
                ))
            }
        }
        _ => {}
    }
    if !dirty {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !tx.query_row("SELECT EXISTS(SELECT 1 FROM auto_rules,auto_settings a WHERE auto_rules.id=? AND rev=? AND enabled=1 AND a.paused=0 AND baseline=? AND next IS ?)",params![id,n(&old["rev"]),before,old["next"].as_i64()],|r|r.get::<_,bool>(0))?{return Ok(())}
    let mut files = vec![];
    for k in paths {
        let own = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM auto_changes WHERE root=? AND path=? AND stamp=?)",
            params![s(&d["cwd"]), k, s(&after[k])],
            |r| r.get::<_, bool>(0),
        )?;
        if !own {
            files.push(k)
        }
    }
    if !files.is_empty() {
        items.push((
            Uuid::new_v4().to_string(),
            json!({"kind":"files","at":at,"paths":files}),
        ));
    }
    for (key, detail) in items {
        if policy=="skip" && tx.query_row("SELECT EXISTS(SELECT 1 FROM auto_runs WHERE rule=?1 AND ended IS NULL UNION ALL SELECT 1 FROM auto_queue WHERE rule=?1 AND session IS NULL AND skipped=0)",[id],|r|r.get::<_,bool>(0))?{continue}
        let b = batch(&tx, id, s(&detail["kind"]), policy == "merge")?;
        let when = if kind == "files" && policy == "merge" {
            at + 3
        } else {
            at
        };
        if when > at {
            tx.execute(
                "UPDATE auto_queue SET due=? WHERE rule=? AND batch=? AND session IS NULL",
                params![when, id, b],
            )?;
        }
        queue(&tx, id, &key, &detail, when, &b)?;
    }
    tx.execute(
        "UPDATE auto_rules SET next=?,baseline=?,problem=NULL WHERE id=?",
        params![due, after, id],
    )?;
    tx.commit()?;
    Ok(())
}
pub(super) fn collect(db: &mut Connection, at: i64) -> Result<()> {
    let ids = rows(
        db,
        "SELECT json_object('id',id) FROM auto_rules WHERE enabled=1 AND removed=0 AND (next<=? OR json_extract(doc,'$.trigger') IN ('git','files'))",
        [at],
    )?;
    for v in ids {
        let id = n(&v["id"]);
        let Ok(r) = rule(db, id) else { continue };
        if let Err(e) = scan(db, &r, at) {
            let problem = e.to_string();
            if db.execute(
                "UPDATE auto_rules SET problem=?1 WHERE id=?2 AND rev=?3 AND problem IS NOT ?1",
                params![problem, id, n(&r["rev"])],
            )? == 1
            {
                notice(
                    db,
                    &format!("watch-{id}-{at}"),
                    s(&r["spec"]["name"]),
                    &problem,
                    None,
                    id,
                )?;
            }
        }
    }
    Ok(())
}
