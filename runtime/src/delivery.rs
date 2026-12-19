//! The UI previews one action; an agent must obtain a distinct grant for that action.
use crate::{adapter::ContextRun, db::Store, hub::s, workspace};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    io::{Read, Seek, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
pub(super) fn git(root: &Path, args: &[&str]) -> Result<String> {
    run(root, args, None)
}
fn run(root: &Path, args: &[&str], input: Option<&str>) -> Result<String> {
    let mut file = tempfile::tempfile()?;
    let mut err = tempfile::tempfile()?;
    let mut cmd = Command::new("/usr/bin/git");
    for k in [
        "GIT_INDEX_FILE",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ASKPASS",
        "GIT_CONFIG_COUNT",
    ] {
        cmd.env_remove(k);
    }
    cmd.current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("LC_ALL", "C")
        .args([
            "--no-pager",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "color.ui=false",
            "-c",
            "core.quotePath=false",
            "-c",
            "protocol.ext.allow=never",
        ])
        .args(args);
    let stdin = if let Some(t) = input {
        let mut f = tempfile::tempfile()?;
        f.write_all(t.as_bytes())?;
        f.rewind()?;
        Stdio::from(f)
    } else {
        Stdio::null()
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .stdin(stdin)
        .stdout(file.try_clone()?)
        .stderr(err.try_clone()?)
        .spawn()?;
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if start.elapsed() > Duration::from_secs(50)
            || file.metadata()?.len() > 8_388_608
            || err.metadata()?.len() > 2_097_152
        {
            #[cfg(unix)]
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            bail!("Git 超时或输出过大，请先核对仓库状态")
        }
        std::thread::sleep(Duration::from_millis(8));
    };
    if !status.success() {
        err.rewind()?;
        let mut msg = String::new();
        let _ = err.take(1600).read_to_string(&mut msg);
        ensure!(
            !msg.contains("://") && !msg.contains("Authorization"),
            "Git 远端操作未确认，请检查远端与登录"
        );
        bail!("Git 未完成 · {}", msg.trim())
    }
    ensure!(
        file.metadata()?.len() <= 8_388_608,
        "差异超过 8 MiB，请缩小范围"
    );
    file.rewind()?;
    let mut out = String::new();
    file.read_to_string(&mut out).context("仅支持 UTF-8 文本")?;
    Ok(out)
}
pub(super) fn digest(root: &Path, t: &str) -> Result<String> {
    Ok(run(root, &["hash-object", "--stdin"], Some(t))?
        .trim()
        .into())
}
fn head(root: &Path) -> String {
    git(root, &["rev-parse", "--verify", "HEAD"])
        .unwrap_or_default()
        .trim()
        .to_owned()
}
fn branch(root: &Path) -> String {
    git(root, &["symbolic-ref", "--short", "HEAD"])
        .unwrap_or_default()
        .trim()
        .to_owned()
}
fn status(root: &Path) -> Result<String> {
    git(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "-uall",
            "--ignore-submodules=all",
        ],
    )
}
fn log(root: &Path) -> Result<String> {
    git(
        root,
        &[
            "log",
            "--graph",
            "--decorate=short",
            "--oneline",
            "-60",
            "--all",
        ],
    )
}
fn diff(root: &Path, staged: bool, path: &str) -> Result<String> {
    let mut args = vec![
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--ignore-submodules=all",
    ];
    if staged {
        args.push("--cached")
    }
    args.push("--");
    if !path.is_empty() {
        args.push(path)
    }
    git(root, &args)
}
fn paths(v: &Value) -> Result<Vec<&str>> {
    let files = s(&v["paths"]).lines().collect::<Vec<_>>();
    ensure!(files.len() <= 80, "一次最多 80 个文件");
    Ok(files)
}
fn preview_file(root: &Path, path: &str, staged: bool) -> Result<String> {
    workspace::validate(root, path)?;
    let d = diff(root, staged, path)?;
    if !staged
        && d.is_empty()
        && !git(
            root,
            &["ls-files", "--others", "--exclude-standard", "--", path],
        )?
        .is_empty()
    {
        return workspace::patch(path, None, &workspace::read(root, path)?);
    }
    Ok(d)
}
fn hunks(patch: &str) -> Vec<String> {
    let mut parts = patch.split("\n@@ ");
    let header = parts.next().unwrap_or("");
    parts
        .map(|s| {
            format!(
                "{header}\n@@ {s}{}",
                if s.ends_with('\n') { "" } else { "\n" }
            )
        })
        .collect()
}
fn manifest(root: &Path) -> Result<String> {
    ensure!(
        git(root, &["rev-parse", "--show-toplevel"])?.trim_end() == root.to_string_lossy(),
        "请打开 Git 仓库根目录"
    );
    let mut m = status(root)?;
    m += &git(root, &["show-ref", "--head"]).unwrap_or_default();
    m += &branch(root);
    m += &git(root, &["ls-files", "--stage", "-z"])?;
    m += &diff(root, false, "")?;
    m += &git(root, &["remote", "-v"])?;
    digest(root, &m)
}
fn check_ref(root: &Path, r: &str) -> Result<()> {
    ensure!(
        !r.is_empty() && !r.starts_with('-') && !r.contains('@') && !r.contains(char::is_control),
        "请输入有效分支名"
    );
    git(root, &["check-ref-format", "--branch", r])?;
    Ok(())
}
fn summary(root: &Path, v: &Value) -> Result<Value> {
    let op = s(&v["action"]);
    let b = s(&v["branch"]);
    let files = paths(v)?;
    let mut detail = String::new();
    let msg = s(&v["message"]).trim();
    let current = branch(root);
    if matches!(
        op,
        "branch" | "worktree" | "push" | "force" | "delete" | "switch" | "merge"
    ) {
        check_ref(root, b)?
    }
    if matches!(op, "commit" | "commitIndex" | "amend") {
        ensure!(!msg.is_empty() && msg.len() <= 4096, "需要提交信息");
        detail = format!("{msg}\n");
    }
    match op {
        "stage" | "unstage" | "commit" => {
            ensure!(!files.is_empty(), "请指定文件");
            for path in &files {
                let f = workspace::validate(root, path)?;
                ensure!(!f.is_dir(), "请指定文件，不能整目录操作");
                let d = preview_file(root, path, op == "unstage")?;
                detail += &format!("\n{path}\n");
                if let Some(n) = v["hunk"].as_u64() {
                    ensure!(
                        files.len() == 1
                            && op != "commit"
                            && d.starts_with("diff --git ")
                            && !d.contains("\nnew file mode")
                            && !d.contains("\ndeleted file mode")
                            && !d.contains("\nold mode"),
                        "此文件须整体操作"
                    );
                    detail += hunks(&d).get(n as usize).context("变更块已失效")?;
                } else {
                    detail += &d;
                    if op == "commit" {
                        detail += &diff(root, true, path)?
                    }
                }
            }
        }
        "commitIndex" | "amend" => {
            detail += &diff(root, true, "")?;
        }
        "push" | "force" | "pull" | "fetch" => {
            let url = git(
                root,
                &[
                    "remote",
                    "get-url",
                    if matches!(op, "push" | "force") {
                        "--push"
                    } else {
                        "--all"
                    },
                    "origin",
                ],
            )?;
            ensure!(url.lines().count() == 1, "请先确定唯一的 origin");
            let clean = url.trim().rsplit_once('@').map_or(url.trim(), |(_, s)| s);
            detail = format!("origin · {clean}\n");
            if matches!(op, "push" | "force") {
                ensure!(
                    !current.is_empty() && !head(root).is_empty(),
                    "请先选择本地分支"
                );
                ensure!(
                    git(root, &["remote", "get-url", "--push", "--all", "origin"])?
                        .lines()
                        .count()
                        == 1,
                    "不支持多个推送地址"
                );
                let remote = format!("refs/remotes/origin/{b}");
                let range = if git(root, &["rev-parse", "--verify", &remote]).is_ok() {
                    format!("{remote}..HEAD")
                } else {
                    "HEAD".into()
                };
                detail += &git(root, &["log", "-50", "--oneline", &range])?;
            }
        }
        "branch" | "worktree" | "delete" | "switch" | "merge" => {
            detail = git(root, &["status", "--short"])?;
            if matches!(op, "delete" | "switch" | "merge") {
                let target = format!("refs/heads/{b}");
                detail += &git(root, &["log", "-1", "--oneline", &target, "--"])?;
                if op == "delete" {
                    detail += &git(
                        root,
                        &["log", "-30", "--oneline", &format!("HEAD..{target}"), "--"],
                    )?
                }
            }
        }

        _ => bail!("不支持的 Git 操作"),
    }
    ensure!(detail.len() <= 384 * 1024, "变更过大，请按文件拆分操作");
    let label = match op {
        "stage" => "暂存",
        "unstage" => "取消暂存",
        "commit" | "commitIndex" => "提交",
        "branch" => "创建分支",
        "worktree" => "新建工作树",
        "delete" => "删除本地分支",
        "push" => "推送到 origin",
        "force" => "强制推送（带租约）",
        "merge" => "合并分支",
        "switch" => "切换分支",
        "fetch" => "获取远端更新",
        "pull" => "拉取并快进",
        "amend" => "改写最近提交",
        _ => unreachable!(),
    };
    let stamp = digest(
        root,
        &format!(
            "{} {} {} {} {} {} {} {}",
            manifest(root)?,
            op,
            files.join("\n"),
            msg,
            b,
            detail,
            v["hunk"],
            root.display()
        ),
    )?;
    Ok(
        json!({"stamp":stamp,"title":format!("{label} · {current} {b}"),"detail":detail,"head":head(root)}),
    )
}
fn policy(db: &Store, root: &Path) -> Result<Value> {
    Ok(db
        .db
        .query_row(
            "SELECT grants FROM delivery_projects WHERE root=?",
            [root.to_str()],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(json!({})))
}
fn granted(db: &Store, root: &Path, v: &Value) -> Result<bool> {
    let op = s(&v["action"]);
    let p = policy(db, root)?;
    if !matches!(op, "stage" | "commit" | "branch" | "worktree") || p[op] != true {
        return Ok(false);
    }
    for file in paths(v)? {
        let prior = diff(root, true, file)?;
        if !prior.is_empty() {
            let owned:bool=db.db.query_row("SELECT EXISTS(SELECT 1 FROM deliveries WHERE root=?1 AND op='stage' AND owner=?2 AND head=?3 AND summary=?4 ORDER BY id DESC)",params![root.to_str(),v["owner"].as_i64(),head(root),digest(root,&prior)?],|r|r.get(0))?;
            if !owned {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
fn execute(db: &Store, root: &Path, sid: i64, v: &Value, stamp: &str) -> Result<Value> {
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(db.home.join("delivery.lock"))?;
    lock.try_lock().context("其他 Git 操作正在执行")?;
    let check = summary(root, v)?;
    ensure!(
        check["stamp"] == stamp,
        "仓库、目标或内容已变化，原确认失效，请刷新"
    );
    let op = s(&v["action"]);
    let b = s(&v["branch"]);
    let msg = s(&v["message"]).trim();
    let files = paths(v)?;
    let mut cmd = match op {
        "stage" => vec!["add", "--"],
        "unstage" => {
            if head(root).is_empty() {
                vec!["rm", "--cached", "--"]
            } else {
                vec!["restore", "--staged", "--"]
            }
        }
        "commit" => vec!["commit", "--only", "-m", msg, "--"],
        "commitIndex" => vec!["commit", "-m", msg],
        "amend" => vec!["commit", "--amend", "-m", msg],
        "switch" => vec!["switch", b],
        "branch" => vec!["branch", b],
        "delete" => vec!["branch", "-D", b],
        "merge" => vec!["merge", "--no-edit", b],
        "fetch" => vec!["fetch", "origin"],
        "pull" => vec!["pull", "--ff-only", "origin"],
        "worktree" | "push" | "force" => vec![],
        _ => bail!("无此操作"),
    };
    let result = if matches!(op, "stage" | "unstage") && v["hunk"].is_number() {
        let mut a = vec!["apply", "--cached", "--whitespace=nowarn"];
        if op == "unstage" {
            a.push("-R")
        }
        let detail = s(&check["detail"]);
        run(
            root,
            &a,
            Some(&detail[detail.find("diff --git ").context("差异不可用")?..]),
        )?
    } else if op == "worktree" {
        let trees = db.home.join("worktrees");
        crate::db::private_dir(&trees)?;
        let dest = trees.join(uuid::Uuid::new_v4().to_string());
        git(
            root,
            &[
                "worktree",
                "add",
                "-b",
                b,
                dest.to_str().context("目录无效")?,
                "HEAD",
            ],
        )?;
        dest.display().to_string()
    } else if matches!(op, "push" | "force") {
        let target = format!("{}:refs/heads/{b}", s(&check["head"]));
        let mut a = vec![
            "-c",
            "push.followTags=false",
            "push",
            "--porcelain",
            "--recurse-submodules=no",
        ];
        let lease = format!(
            "--force-with-lease=refs/heads/{b}:{}",
            git(
                root,
                &["rev-parse", "--verify", &format!("refs/remotes/origin/{b}")]
            )
            .unwrap_or_default()
            .trim()
        );
        if op == "force" {
            a.push(&lease)
        }
        a.extend(["origin", &target]);
        git(root, &a)?;
        format!("已推送 {} → origin/{b}", s(&check["head"]))
    } else {
        if matches!(op, "stage" | "unstage" | "commit") {
            cmd.extend(&files)
        }
        git(root, &cmd)?
    };
    let h = head(root);
    let note = if op == "stage" && files.len() == 1 {
        digest(root, &diff(root, true, files[0])?)?
    } else {
        format!("{} {}", s(&check["title"]), msg)
    };
    db.db.execute(
        "INSERT INTO deliveries(root,owner,op,summary,head) VALUES(?,?,?,?,?)",
        params![root.to_str(), sid, op, note, h],
    )?;
    Ok(
        json!({"message":if result.trim().is_empty(){s(&check["title"])}else{result.trim()},"head":h}),
    )
}
fn brief(root: &Path) -> Result<Value> {
    if git(root, &["rev-parse", "--show-toplevel"]).is_err() {
        return Ok(json!({"isRepo": false}));
    }
    let cur = branch(root);
    let hd = head(root);
    let dirty = !git(root, &["status", "--porcelain=v1", "-unormal"])
        .unwrap_or_default()
        .trim()
        .is_empty();
    let branches: Vec<String> = git(
        root,
        &["branch", "--sort=-committerdate", "--format=%(refname:short)"],
    )
    .unwrap_or_default()
    .lines()
    .map(str::trim)
    .filter(|l| !l.is_empty())
    .map(str::to_owned)
    .collect();
    let git_dir = git(root, &["rev-parse", "--git-dir"])
        .unwrap_or_default()
        .trim()
        .to_owned();
    let common_dir = git(root, &["rev-parse", "--git-common-dir"])
        .unwrap_or_default()
        .trim()
        .to_owned();
    let is_worktree = !git_dir.is_empty()
        && !common_dir.is_empty()
        && root.join(&git_dir).canonicalize().ok() != root.join(&common_dir).canonicalize().ok();
    let root_canon = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let wt_raw = git(root, &["worktree", "list", "--porcelain"]).unwrap_or_default();
    let mut worktrees = Vec::new();
    let mut other_wt_branches = Vec::new();
    let mut wt_path = String::new();
    let mut wt_branch = String::new();
    let push_wt = |path: &str,
                   br: &str,
                   worktrees: &mut Vec<Value>,
                   other: &mut Vec<String>| {
        if path.is_empty() {
            return;
        }
        let canon = Path::new(path)
            .canonicalize()
            .unwrap_or_else(|_| Path::new(path).to_path_buf());
        let is_cur = canon == root_canon;
        if !is_cur && !br.is_empty() {
            other.push(br.to_owned());
        }
        worktrees.push(json!({"path": canon.display().to_string(), "branch": br, "current": is_cur}));
    };
    for line in wt_raw.lines() {
        if line.trim().is_empty() {
            push_wt(&wt_path, &wt_branch, &mut worktrees, &mut other_wt_branches);
            wt_path.clear();
            wt_branch.clear();
        } else if let Some(p) = line.strip_prefix("worktree ") {
            wt_path = p.trim().to_owned();
        } else if let Some(r) = line.strip_prefix("branch ") {
            wt_branch = r.trim().strip_prefix("refs/heads/").unwrap_or(r.trim()).to_owned();
        }
    }
    push_wt(&wt_path, &wt_branch, &mut worktrees, &mut other_wt_branches);
    Ok(json!({
        "isRepo": true,
        "branch": cur,
        "head": hd,
        "dirty": dirty,
        "isWorktree": is_worktree,
        "branches": branches,
        "worktreeBranches": other_wt_branches,
        "worktrees": worktrees
    }))
}
pub fn handle(db: &Store, root: &Path, sid: i64, v: &Value) -> Result<Value> {
    let op = s(&v["action"]);
    match op {
        "brief" => brief(root),
        "quickSwitch" => {
            let b = s(&v["branch"]).trim();
            check_ref(root, b)?;
            let create = v["create"] == true;
            let lock = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(db.home.join("delivery.lock"))?;
            lock.try_lock().context("其他 Git 操作正在执行")?;
            if create {
                git(root, &["switch", "-c", b])?;
            } else {
                git(root, &["switch", b])?;
            }
            let h = head(root);
            let op_name = if create { "branch" } else { "switch" };
            let note = if create {
                format!("创建并切换分支 {b}")
            } else {
                format!("切换分支 {b}")
            };
            db.db.execute(
                "INSERT INTO deliveries(root,owner,op,summary,head) VALUES(?,?,?,?,?)",
                params![root.to_str(), sid, op_name, note, h],
            )?;
            brief(root)
        }
        "newWorktree" => {
            let raw = s(&v["branch"]).trim();
            let b = if raw.is_empty() {
                format!("wt/{}", &uuid::Uuid::new_v4().to_string()[..8])
            } else {
                raw.to_owned()
            };
            check_ref(root, &b)?;
            let lock = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(db.home.join("delivery.lock"))?;
            lock.try_lock().context("其他 Git 操作正在执行")?;
            let trees = db.home.join("worktrees");
            crate::db::private_dir(&trees)?;
            let dest = trees.join(uuid::Uuid::new_v4().to_string());
            git(
                root,
                &[
                    "worktree",
                    "add",
                    "-b",
                    &b,
                    dest.to_str().context("目录无效")?,
                    "HEAD",
                ],
            )?;
            let canon = dest.canonicalize().unwrap_or(dest);
            let h = head(&canon);
            db.db.execute(
                "INSERT INTO deliveries(root,owner,op,summary,head) VALUES(?,?,?,?,?)",
                params![root.to_str(), sid, "worktree", format!("新建工作树 {b}"), h],
            )?;
            Ok(json!({"path": canon.display().to_string(), "branch": b}))
        }
        "grants" => {
            let p = &v["policy"];
            let flags = json!({"commit":p["commit"]==true,"stage":p["stage"]==true,"branch":p["branch"]==true,"worktree":p["worktree"]==true});
            db.db.execute("INSERT INTO delivery_projects(root,grants) VALUES(?,?) ON CONFLICT(root) DO UPDATE SET grants=excluded.grants",params![root.to_str(),flags])?;
            Ok(flags)
        }
        "view" => {
            ensure!(
                git(root, &["rev-parse", "--show-toplevel"])?.trim_end() == root.to_string_lossy(),
                "请选择仓库根目录"
            );
            let st = status(root)?;
            let files: Vec<Value> = st
                .split_terminator('\0')
                .filter(|l| l.len() > 3)
                .map(|e| json!({"state":&e[..2],"path":&e[3..]}))
                .collect();
            let branches = git(root, &["branch", "--format=%(refname:short)"])?;
            let links = crate::db::rows(
                &db.db,
                "SELECT json_object('session',owner,'head',head,'title',summary) FROM deliveries WHERE root=? AND op IN ('commit','commitIndex','amend') ORDER BY id DESC LIMIT 80",
                [root.to_str()],
            )?;
            Ok(
                json!({"head":head(root),"branch":branch(root),"files":files,"branches":branches.lines().collect::<Vec<_>>(),"log":log(root)?,"trees":git(root,&["worktree","list"])?,"grants":policy(db,root)?,"links":links}),
            )
        }
        "diff" => {
            let file = s(&v["path"]);
            let d = preview_file(root, file, v["staged"] == true)?;
            let info = if matches!(
                s(&v["state"]),
                "UU" | "AA" | "DU" | "UD" | "AU" | "UA" | "DD"
            ) {
                [1, 2, 3]
                    .iter()
                    .map(|i| git(root, &["show", &format!(":{i}:{file}")]).unwrap_or_default())
                    .collect()
            } else {
                Vec::<String>::new()
            };
            Ok(json!({"patch":d,"chunks":hunks(&d),"conflict":info}))
        }
        "show" => {
            let id = s(&v["oid"]);
            ensure!(
                id.len() >= 6 && id.bytes().all(|b| b.is_ascii_hexdigit()),
                "无效提交"
            );
            Ok(json!(git(
                root,
                &[
                    "show",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--format=medium",
                    id,
                    "--"
                ]
            )?))
        }
        "range" => {
            let local = |b: &str, remote_first: bool| -> Result<String> {
                check_ref(root, b)?;
                let mut refs = [
                    format!("refs/heads/{b}"),
                    format!("refs/remotes/origin/{b}"),
                ];
                if remote_first {
                    refs.reverse()
                }
                for name in refs {
                    if let Ok(oid) = git(root, &["rev-parse", "--verify", &name]) {
                        return Ok(oid.trim().into());
                    }
                }
                bail!("找不到分支 {b}，请先获取远端更新")
            };
            let base = local(s(&v["base"]), true)?;
            let tip = local(s(&v["head"]), false)?;
            let commits = git(
                root,
                &["log", "--oneline", "-100", &format!("{base}..{tip}"), "--"],
            )?;
            let changes = git(
                root,
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    &format!("{base}...{tip}"),
                    "--",
                ],
            )?;
            ensure!(
                !changes.is_empty() && changes.len() + commits.len() <= 180000,
                "分支没有差异或内容过长，请核对提交范围"
            );
            Ok(json!(format!(
                "本地基线 {base}\n待审提交 {tip}\n{commits}\n{changes}"
            )))
        }
        "log" => Ok(json!(log(root)?)),
        "files" => Ok(json!(
            git(
                root,
                &["ls-files", "--cached", "--others", "--exclude-standard"]
            )?
            .lines()
            .filter(|p| workspace::validate(root, p).is_ok())
            .take(30000)
            .collect::<Vec<_>>()
        )),
        _ => {
            if let Some(stamp) = v["stamp"].as_str() {
                execute(db, root, sid, v, stamp)
            } else {
                summary(root, v)
            }
        }
    }
}
pub fn eligible(ctx: &ContextRun<'_>) -> bool {
    !ctx.job.plan_mode
        && crate::context::public(&ctx.db.db, ctx.job.sid).unwrap_or(false)
        && ctx
            .db
            .db
            .query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM auto_turns WHERE turn=?)",
                [ctx.job.id],
                |r| r.get(0),
            )
            .unwrap_or(false)
}
pub(crate) enum GitTask {
    Read(String),
    Change {
        request: Value,
        stamp: String,
        auto: bool,
    },
}

pub(crate) fn prepare_tool(ctx: &ContextRun<'_>, args: &Value) -> Result<(GitTask, Option<Value>)> {
    ensure!(eligible(ctx), "此任务无法执行 Git 操作");
    let root = std::path::PathBuf::from(&ctx.job.cwd);
    let op = s(&args["action"]);
    match op {
        "status" => {
            return Ok((
                GitTask::Read(git(&root, &["status", "--short", "--branch"])?),
                None,
            ));
        }
        "diff" => return Ok((GitTask::Read(diff(&root, false, "")?), None)),
        "log" => return Ok((GitTask::Read(log(&root)?), None)),
        _ => {}
    }
    ensure!(
        matches!(
            op,
            "stage"
                | "unstage"
                | "commit"
                | "branch"
                | "worktree"
                | "push"
                | "force"
                | "delete"
                | "amend"
        ),
        "未开放该操作"
    );
    ensure!(
        matches!(s(&ctx.job.options["access"]), "ask" | "auto" | "full"),
        "只读任务不能修改 Git"
    );
    let v = json!({"action":op,"paths":s(&args["paths"]),"message":s(&args["message"]),"branch":s(&args["branch"]),"owner":ctx.job.sid});
    let check = summary(&root, &v)?;
    let auto = granted(ctx.db, &root, &v)?;
    let field = if auto {
        None
    } else {
        workspace::approval(
            ctx,
            "git",
            &format!("允许 {} 吗？", s(&check["title"])),
            s(&check["detail"]),
        )?
    };
    Ok((
        GitTask::Change {
            request: v,
            stamp: s(&check["stamp"]).to_owned(),
            auto,
        },
        field,
    ))
}

impl GitTask {
    pub(crate) fn finish(self, ctx: &mut ContextRun<'_>) -> Result<(bool, String)> {
        let (v, stamp, auto) = match self {
            Self::Read(text) => return Ok((true, text)),
            Self::Change {
                request,
                stamp,
                auto,
            } => (request, stamp, auto),
        };
        let root = std::path::PathBuf::from(&ctx.job.cwd);
        crate::workflow::exclusive(ctx, "*", |ctx| {
            ensure!(!auto || granted(ctx.db, &root, &v)?, "授权已撤销");
            let res = execute(ctx.db, &root, ctx.job.sid, &v, &stamp)?;
            Ok((true, res.to_string()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn staged_hunks_split_commits_and_stale_previews() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let main = tmp.path().join("app");
        fs::create_dir(&main)?;
        let root = main.canonicalize()?;
        let r = root.as_path();
        let db = Store::open(&tmp.path().join("store"))?;
        db.create("release", Some(r))?;
        git(r, &["init", "-b", "main"])?;
        git(r, &["config", "user.name", "Test"])?;
        git(r, &["config", "user.email", "test@local.invalid"])?;
        git(r, &["config", "commit.gpgsign", "false"])?;
        for name in ["file.txt", "readme.txt", "test.txt", "mine.txt"] {
            fs::write(r.join(name), "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n")?
        }
        git(r, &["add", "."])?;
        git(r, &["commit", "-m", "start"])?;
        fs::write(r.join("mine.txt"), "local")?;
        git(r, &["add", "mine.txt"])?;
        let original = diff(r, true, "mine.txt")?;
        fs::write(r.join("file.txt"), "a\n2\n3\n4\n5\n6\n7\n8\n9\nb\n")?;
        let apply = |v: Value| -> Result<Value> {
            let plan = summary(r, &v)?;
            execute(&db, r, 1, &v, s(&plan["stamp"]))
        };
        apply(json!({"action":"stage","paths":"file.txt","hunk":0}))?;
        assert!(
            diff(r, true, "file.txt")?.contains("+a\n")
                && !diff(r, true, "file.txt")?.contains("+b\n")
        );
        apply(json!({"action":"unstage","paths":"file.txt","hunk":0}))?;
        let v = json!({"action":"commit","paths":"file.txt","message":"first"});
        let before = summary(r, &v)?;
        fs::write(r.join("readme.txt"), "more")?;
        assert!(execute(&db, r, 1, &v, s(&before["stamp"])).is_err());
        let values =
            json!({"commit":true,"stage":true,"push":true,"delete":true,"force":true,"amend":true});
        handle(&db, r, 1, &json!({"action":"grants","policy":values}))?;
        assert!(granted(&db, r, &v)?);
        assert!(!granted(
            &db,
            r,
            &json!({"action":"commit","paths":"mine.txt","owner":1})
        )?);
        assert!(!granted(&db, tmp.path(), &v)?);
        for op in ["push", "amend", "force", "delete"] {
            assert!(!granted(&db, r, &json!({"action":op}))?)
        }
        apply(v)?;
        apply(json!({"action":"commit","paths":"readme.txt","message":"docs"}))?;
        fs::write(r.join("test.txt"), "tests")?;
        apply(json!({"action":"commit","paths":"test.txt","message":"tests"}))?;
        assert_eq!(git(r, &["rev-list", "--count", "HEAD"])?.trim(), "4");
        assert_eq!(diff(r, true, "mine.txt")?, original);
        let view = handle(&db, r, 1, &json!({"action":"view"}))?;
        assert_eq!(view["links"].as_array().unwrap().len(), 3);
        apply(json!({"action":"branch","branch":"demo"}))?;
        git(r, &["branch", "base", "HEAD~3"])?;
        let comparison = handle(
            &db,
            r,
            1,
            &json!({"action":"range","base":"base","head":"demo"}),
        )?;
        assert!(s(&comparison).contains("file.txt") && !s(&comparison).contains("mine.txt"));
        let remote = tmp.path().join("mock.git");
        git(r, &["init", "--bare", remote.to_str().unwrap()])?;
        git(r, &["remote", "add", "origin", remote.to_str().unwrap()])?;
        let push = json!({"action":"push","branch":"main"});
        let approval = summary(r, &push)?;
        assert!(git(&remote, &["show-ref"]).is_err());
        apply(json!({"action":"switch","branch":"demo"}))?;
        assert!(execute(&db, r, 1, &push, s(&approval["stamp"])).is_err());
        apply(push)?;
        assert!(git(&remote, &["show-ref"])?.contains("refs/heads/main"));
        let br = handle(&db, r, 1, &json!({"action":"brief"}))?;
        assert_eq!(br["isRepo"], true);
        assert_eq!(br["branch"], "demo");
        assert_eq!(br["isWorktree"], false);
        assert!(br["branches"].as_array().unwrap().iter().any(|x| x == "main"));
        let created = handle(
            &db,
            r,
            1,
            &json!({"action":"quickSwitch","branch":"feat/dock","create":true}),
        )?;
        assert_eq!(created["branch"], "feat/dock");
        let switched = handle(
            &db,
            r,
            1,
            &json!({"action":"quickSwitch","branch":"main"}),
        )?;
        assert_eq!(switched["branch"], "main");
        let wt = handle(
            &db,
            r,
            1,
            &json!({"action":"newWorktree","branch":"wt/test-dock"}),
        )?;
        let wt_path = std::path::PathBuf::from(s(&wt["path"]));
        assert!(wt_path.is_dir());
        let wt_br = handle(&db, &wt_path, 1, &json!({"action":"brief"}))?;
        assert_eq!(wt_br["isWorktree"], true);
        assert_eq!(wt_br["branch"], "wt/test-dock");
        let non_repo = tmp.path().join("plain");
        fs::create_dir_all(&non_repo)?;
        let non_br = handle(&db, &non_repo, 1, &json!({"action":"brief"}))?;
        assert_eq!(non_br["isRepo"], false);
        Ok(())
    }
}
