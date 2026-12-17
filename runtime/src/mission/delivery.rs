//! Delivery profiles contain preferences, never grants. A mission snapshots the
//! resolved settings. Evidence stays attached to the original turn and revision.
use super::*;
use crate::{execution, outcomes, spaces};
use std::path::Path;

pub(super) fn profile(db: &Connection, root: &str) -> Result<Value> {
    Ok(db
        .query_row(
            "SELECT json_set(doc,'$.rev',rev) FROM delivery_profiles WHERE root=?",
            [root],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(json!({"rev":0})))
}
pub(super) fn project(db: &Connection, sid: i64) -> Result<String> {
    let cwd: String = db.query_row("SELECT cwd FROM sessions WHERE id=?", [sid], |r| r.get(0))?;
    ensure!(spaces::roots(db, sid)?.contains(&cwd), "请先关联项目");
    Ok(cwd)
}
pub(super) fn settings(db: &Connection, sid: i64, v: &Value) -> Result<Value> {
    let root = project(db, sid)?;
    let mut saved = profile(db, &root)?;
    if v["action"] == "saveProfile" {
        ensure!(
            v["root"] == root && v["rev"] == saved["rev"],
            "项目或规范已更改，请重新核对"
        );
        let lead = s(&v["lead"]);
        let mut input = v["policy"].clone();
        ensure!(input.is_object(), "请填写项目规范");
        input["continuous"] = json!(true);
        let p = policy(&input, lead)?;
        let mut checks = p["checks"].clone();
        for rule in checks.as_array_mut().unwrap() {
            ensure!(list(&rule["bindings"]).is_empty(), "不能保存特定任务的绑定");
            rule.as_object_mut().unwrap().remove("bindings");
        }
        let doc = json!({"lead":lead,"reviewer":p["reviewer"],"independent":p["independent"],"fixes":p["fixes"],"parallel":p["parallel"],"checks":checks,"command":p["command"]});
        db.execute("INSERT INTO delivery_profiles VALUES(?,1,?) ON CONFLICT(root) DO UPDATE SET rev=rev+1,doc=excluded.doc",params![root,doc])?;
        saved = profile(db, &root)?;
    }
    let path = Path::new(&root);
    let mut found = Vec::new();
    for (file, lines) in [
        ("Cargo.toml", vec!["cargo test", "cargo clippy"]),
        ("nsh.json", vec!["nsh check"]),
        ("pyproject.toml", vec!["python3 -m unittest"]),
        ("go.mod", vec!["go test ./..."]),
    ] {
        if path.join(file).is_file() {
            found.extend(lines.into_iter().map(str::to_owned));
        }
    }
    let manifest = path.join("package.json");
    if manifest
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() < 512000)
        && let Ok(bytes) = std::fs::read(manifest)
        && let Ok(doc) = serde_json::from_slice::<Value>(&bytes)
    {
        let pm = if path.join("pnpm-lock.yaml").exists() {
            "pnpm"
        } else if path.join("yarn.lock").exists() {
            "yarn"
        } else {
            "npm"
        };
        for key in ["test", "typecheck", "lint", "build", "check"] {
            if doc["scripts"][key].is_string() {
                found.push(format!("{pm} run {key}"));
            }
        }
    }
    Ok(json!({"root":root,"saved":saved,"found":found}))
}
pub(super) fn resolve(db: &Connection, sid: i64, input: &Value, lead: &str) -> Result<Value> {
    if input["depth"] != "deliver" {
        return policy(input, lead);
    }
    let mut merged = json!({});
    let mut rev = 0;
    if let Ok(root) = project(db, sid) {
        let mut saved = profile(db, &root)?;
        rev = n(&saved["rev"]);
        if input["profileRev"].is_number() {
            ensure!(
                input["profileRev"] == rev && input["profileRoot"] == root,
                "项目规范已变化，请重新打开运行设置"
            );
        }
        if input["inherit"] != false {
            saved.as_object_mut().unwrap().remove("lead");
            saved.as_object_mut().unwrap().remove("rev");
            if saved["reviewer"] == lead {
                saved["reviewer"] = json!("");
            }
            merged = saved;
        }
    } else {
        ensure!(s(&input["profileRoot"]).is_empty(), "项目关联已改变");
    }
    for (key, value) in input.as_object().unwrap() {
        merged[key] = value.clone();
    }
    merged["profileRev"] = json!(rev);
    merged["continuous"] = json!(true);
    if merged["access"] != "ask" {
        merged["fixes"] = json!(0);
    }
    let resolved = policy(&merged, lead)?;
    ensure!(
        resolved["independent"] != true || list(&resolved["allowed"]).iter().any(|h| h != lead),
        "请允许另一位独立审查者"
    );
    if !list(&resolved["checks"]).is_empty() {
        project(db, sid)?;
    }
    Ok(resolved)
}
pub(super) fn validate(p: &mut Value) -> Result<()> {
    ensure!(
        matches!(s(&p["depth"]), "" | "chat" | "execute" | "deliver")
            && p["parallel"].is_boolean()
            && p["checks"].is_array(),
        "执行深度或检查配置无效"
    );
    let rules = list(&p["checks"]);
    ensure!(
        rules.len() <= 12 && (!p["parallel"].as_bool().unwrap() || rules.len() <= 4),
        "最多 12 项串行或 4 项并行检查"
    );
    for r in rules {
        ensure!(
            r.is_object() && s(&r["line"]).len() <= 512 && s(&r["title"]).len() <= 500,
            "检查配置过长"
        );
        execution::argv(s(&r["line"]))?;
        let dir = s(&r["dir"]);
        ensure!(
            dir.len() < 512
                && (dir.is_empty()
                    || dir == "."
                    || dir.split('/').all(|f| !matches!(f, "" | ".." | ".")
                        && !f.contains(['\\', ':'])
                        && !f.contains(char::is_control))),
            "检查目录须在项目内"
        );
        ensure!(
            matches!(
                s(&r["env"]),
                "" | "CI=true" | "NODE_ENV=test" | "RUST_BACKTRACE=1"
            ),
            "不支持的检查环境"
        );
        ensure!(list(&r["bindings"]).len() <= 80, "关联标准过多");
    }
    if let Some(first) = rules.first() {
        p["command"] = first["line"].clone();
    }
    Ok(())
}
pub(super) fn criteria(db: &Connection, sid: i64, goal: i64) -> Result<Vec<Value>> {
    if sid == 0 {
        return Ok(vec![]);
    }
    rows(
        db,
        "SELECT json_object('anchor',o.anchor,'item',json_extract(i.value,'$.id'),'revision',json_extract(i.value,'$.rev'),'title',json_extract(i.value,'$.title')) FROM outcomes o LEFT JOIN goal_turn g ON g.turn=o.anchor JOIN sessions s ON s.id=o.owner,json_each(o.doc,'$.items') i WHERE o.owner=? AND coalesce(g.goal,0)=? AND o.root=s.cwd ORDER BY o.anchor DESC",
        params![sid, goal],
    )
}
// Goal zero means unassigned, not a shared task. Only include the original
// turn and outcomes the user explicitly selected in the check editor.
pub(super) fn scoped(db: &Connection, m: &Value) -> Result<Vec<Value>> {
    let goal = n(&m["goal"]);
    let mut items = criteria(db, n(&m["session"]), goal)?;
    if goal == 0 {
        items.retain(|i| {
            i["anchor"] == m["origin"]
                || i["anchor"] == m["outcomeAnchor"]
                || list(&m["policy"]["checks"]).iter().any(|r| {
                    list(&r["bindings"])
                        .iter()
                        .any(|b| b["anchor"] == i["anchor"])
                })
        });
    }
    Ok(items)
}
pub(super) fn bind(db: &Connection, m: &mut Value) -> Result<()> {
    let sid = n(&m["session"]);
    let mut current = scoped(db, m)?;
    let mut used = std::collections::HashSet::new();
    let origin = if m["origin"].is_number() {
        m["origin"].clone()
    } else {
        m["outcomeAnchor"].clone()
    };
    for rule in m["policy"]["checks"].as_array_mut().into_iter().flatten() {
        if list(&rule["bindings"]).is_empty() && !s(&rule["title"]).trim().is_empty() {
            let title = s(&rule["title"]).trim();
            let matches: Vec<_> = current.iter().filter(|i| i["title"] == title).collect();
            ensure!(matches.len() < 2, "有多条同名标准，请明确选择");
            let mut link = if let Some(found) = matches.first() {
                (*found).clone()
            } else {
                let anchor = origin
                    .as_i64()
                    .or_else(|| current.first().map(|i| n(&i["anchor"])))
                    .context("请先在任务中建立该工作流的验收标准")?;
                let mut d = outcomes::load(db, sid, anchor)?;
                outcomes::mutate(&mut d, &json!({"action":"add","title":title}))?;
                outcomes::save(db, &mut d)?;
                let link = json!({"anchor":anchor,"item":list(&d["items"]).last().unwrap()["id"],"revision":1,"title":title});
                current.push(link.clone());
                link
            };
            link["case"] = rule["case"].clone();
            rule["bindings"] = json!([link]);
        }
        for link in list(&rule["bindings"]) {
            ensure!(
                current.iter().any(|i| i["anchor"] == link["anchor"]
                    && i["item"] == link["item"]
                    && i["revision"] == link["revision"])
                    && used.insert((n(&link["anchor"]), s(&link["item"]).to_owned())),
                "标准已改变、重复或不属于本任务"
            );
        }
    }
    m["criteria"] = json!(scoped(db, m)?);
    Ok(())
}
pub(super) fn task(db: &Connection, j: &Job, v: &Value) -> Result<Value> {
    let title = s(&v["title"]).trim();
    ensure!(
        !title.is_empty()
            && title.chars().count() <= 100
            && !title.contains(char::is_control)
            && j.options["mission"].is_null()
            && j.options["terminal"].is_null()
            && j.options["resumeFrom"].is_null()
            && j.options["viaOutcome"] != true,
        "无法自动归入任务"
    );
    if let Some(g) = db
        .query_row(
            "SELECT goal FROM delivery_plans WHERE turn=?",
            [j.id],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
    {
        return Ok(json!({"goal":g}));
    }
    let (active, epoch) = objectives::focus(db, j.sid)?;
    ensure!(active == objectives::assigned(db, j.id)?, "当前任务已切换");
    ensure!(
        !j.options["route"].is_object() && j.options["staged"] != true,
        "请手动关联排队或路由请求"
    );
    ensure!(!db.query_row("SELECT EXISTS(SELECT 1 FROM auto_turns WHERE turn=?1) OR EXISTS(SELECT 1 FROM history_scope WHERE turn=?1 AND epoch!=?2) OR EXISTS(SELECT 1 FROM goal_suggestions WHERE turn=?1 AND dismissed=1)",params![j.id,epoch],|r|r.get::<_,bool>(0))?,"请手动关联任务");
    let g = if active > 0 {
        active
    } else {
        db.execute(
            "INSERT INTO goals(owner,title) VALUES(?,?)",
            params![j.sid, title],
        )?;
        let id = db.last_insert_rowid();
        objectives::assign(db, j.id, id)?;
        db.execute(
            "INSERT OR REPLACE INTO goal_focus VALUES(?,?,?)",
            params![j.sid, id, epoch + 1],
        )?;
        db.execute(
            "UPDATE history_scope SET goal=?,epoch=? WHERE turn=?",
            params![id, epoch + 1, j.id],
        )?;
        db.execute(
            "UPDATE mandates SET goal=? WHERE source=? AND root=''",
            params![id, j.id],
        )?;
        db.execute(
            "UPDATE missions SET goal=? WHERE origin=?",
            params![id, j.id],
        )?;
        id
    };
    let plan = json!({"title":title,"steps":s(&v["steps"]).chars().take(1800).collect::<String>(),"criteria":s(&v["criteria"]).chars().take(1200).collect::<String>(),"created":active==0});
    db.execute(
        "INSERT INTO delivery_plans VALUES(?,?,?)",
        params![j.id, g, plan],
    )?;
    Ok(json!({"goal":g,"plan":plan}))
}

use crate::workspace;
use std::{path::PathBuf, process::Command, thread, time::Duration};
fn prepare(root: &Path, r: &Value) -> Result<(PathBuf, Command, String)> {
    let dir = match s(&r["dir"]) {
        "" | "." => root.to_owned(),
        rel => workspace::validate(root, rel)?,
    };
    ensure!(dir.is_dir() && dir.canonicalize()? == dir, "检查目录不可用");
    let line = s(&r["line"]);
    let mut cmd = execution::program(line, &execution::argv(line)?)?;
    if let Some((k, v)) = s(&r["env"]).split_once('=') {
        cmd.env(k, v);
    }
    let digest = execution::digest(root, &dir, &cmd)?;
    Ok((dir, cmd, digest))
}
fn remembered(
    db: &Connection,
    j: &Job,
    r: &Value,
    dir: &Path,
    digest: &str,
) -> Result<Option<i64>> {
    if !s(&r["env"]).is_empty() {
        return Ok(None);
    }
    execution::grant(
        db,
        &j.cwd,
        dir.to_str().context("工作目录无效")?,
        j.sid,
        &json!(execution::argv(s(&r["line"]))?).to_string(),
        digest,
    )
}
pub(crate) fn batch(ctx: &mut ContextRun<'_>) -> Result<String> {
    let j = ctx.job;
    let m = load(&ctx.db.db, n(&j.options["mission"]))?;
    ensure!(m["turn"] == j.id && m["phase"] == "check", "检查步骤已失效");
    let rules = list(&m["policy"]["checks"]);
    let root = Path::new(&j.cwd);
    let mut plans = vec![];
    let mut receipts = m["receipts"].as_array().cloned().unwrap_or_default();
    receipts.resize(rules.len(), Value::Null);
    let parallel = m["policy"]["parallel"] == true;
    for (i, r) in rules.iter().enumerate() {
        if receipts[i]["skipped"] == true {
            receipts[i] = Value::Null;
        }
        if receipts[i]["ok"] == true && receipts[i]["empty"] != true {
            continue;
        }
        let (dir, _, hash) = prepare(root, r)?;
        let grant = remembered(&ctx.db.db, j, r, &dir, &hash)?;
        if grant.is_none() {
            let line = s(&r["line"]);
            let field = json!({"kind":"command","id":"decision","question":format!("是否运行 {line}？"),"cwd":dir,"argv":execution::argv(line)?,"patch":format!("{}检查 {}/{} · {}。脚本可能写入文件或使用网络。",if parallel{"并行"}else{"串行"},i+1,rules.len(),s(&r["env"])),"options":[{"label":"批准"},{"label":"拒绝"}],"free":false,"multi":false});
            let q = ctx
                .db
                .ask(j.id, &format!("delivery-{}-{i}", j.id), &[field])?;
            loop {
                ctx.check()?;
                if let Some(a) = ctx.db.submission(q)? {
                    ctx.db.forwarded(j.id, q)?;
                    if a["decision"][0] != "批准" {
                        receipts[i] =
                            json!({"ok":false,"skipped":true,"body":"未获批准","line":line});
                    }
                    break;
                }
                thread::sleep(Duration::from_millis(90));
            }
            if receipts[i]["skipped"] == true {
                continue;
            }
        }
        plans.push((i, r, hash, grant));
    }
    workflow::exclusive(ctx, "*", |ctx| {
        super::schedule::current(&ctx.db.db, &m)?;
        crate::timeline::before(&ctx.db.db, j.sid, Some(j.id))?;
        for chunk in plans.chunks(if parallel { 4 } else { 1 }) {
            ctx.check()?;
            guard(&ctx.db.db, j.id)?;
            let mut commands = vec![];
            for (i, r, hash, grant) in chunk {
                let (dir, cmd, stamp) = prepare(root, r)?;
                ensure!(
                    &stamp == hash
                        && (grant.is_none()
                            || remembered(&ctx.db.db, j, r, &dir, &stamp)? == *grant),
                    "检查脚本或授权已更改，请重新核对"
                );
                commands.push((*i, dir, cmd));
            }
            let cancel = std::sync::atomic::AtomicBool::new(false);
            use std::sync::atomic::Ordering;
            let flag = &cancel;
            thread::scope(|scope| -> Result<()> {
                let mut workers = vec![];
                for (i, dir, cmd) in commands {
                    workers.push((
                        i,
                        scope.spawn(move || {
                            workspace::run(&dir, cmd, || {
                                ensure!(!flag.load(Ordering::Acquire), "检查已停止");
                                Ok(())
                            })
                        }),
                    ));
                }
                while workers.iter().any(|(_, h)| !h.is_finished()) {
                    if let Err(e) = ctx.check() {
                        cancel.store(true, Ordering::Release);
                        return Err(e);
                    }
                    thread::sleep(Duration::from_millis(65));
                }
                for (i, h) in workers {
                    let line = s(&rules[i]["line"]);
                    let (ok, output) = h.join().map_err(|_| anyhow::anyhow!("检查线程中断"))??;
                    let empty = ok && empty(line, &output);
                    receipts[i] = json!({"ok":ok&&!empty,"body":output,"line":line,"empty":empty,"turn":j.id});
                    ctx.event("tool", &json!({"label":line,"body":output,"ok":ok&&!empty}))?;
                }
                Ok(())
            })?;
        }
        Ok(())
    })?;
    ctx.check()?;
    let body = receipts
        .iter()
        .map(|r| {
            format!(
                "{} · {}\n{}",
                s(&r["line"]),
                if r["empty"] == true {
                    "未发现用例"
                } else if r["ok"] == true {
                    "通过"
                } else {
                    "未通过"
                },
                s(&r["body"]).chars().take(3000).collect::<String>()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    ctx.event("check",&json!({"label":"交付检查","ok":receipts.iter().all(|r|r["ok"]==true),"empty":receipts.iter().any(|r|r["empty"]==true),"skipped":receipts.iter().any(|r|r["skipped"]==true),"results":receipts,"body":body}))?;
    Ok(body)
}
fn empty(line: &str, out: &str) -> bool {
    outcomes::empty_suite(line, out)
        || outcomes::empty_suite("python3 -m unittest", out)
        || outcomes::empty_suite("cargo test", out)
        || outcomes::empty_suite("npm test", out)
        || out.contains("No tests found")
        || out.contains("no tests ran")
}
// A named case requires an exact test identifier and a recognized status.
// A successful command alone never covers an unbound criterion.
fn named(body: &str, case: &str) -> Option<bool> {
    let mut results = body.lines().filter_map(|line| {
        let (id, value) = line
            .trim()
            .strip_prefix("test ")
            .unwrap_or(line.trim())
            .rsplit_once(" ... ")?;
        if id != case && id.split_once(" (").map(|i| i.0) != Some(case) {
            return None;
        }
        match value {
            "ok" | "PASS" => Some(true),
            "FAILED" | "FAIL" | "ERROR" => Some(false),
            _ => None,
        }
    });
    let first = results.next()?;
    results.next().is_none().then_some(first)
}
pub(super) fn record(db: &Connection, m: &mut Value, t: i64) -> Result<()> {
    let results = m["check"]["results"].clone();
    let mut missing = false;
    for (rule, r) in list(&m["policy"]["checks"]).iter().zip(list(&results)) {
        if r["turn"] != t || r["skipped"] == true {
            continue;
        }
        for b in list(&rule["bindings"]) {
            let mut receipt = r.clone();
            let case = s(&b["case"]);
            if !case.is_empty() {
                let verdict = named(s(&r["body"]), case);
                missing |= verdict.is_none();
                receipt["ok"] = json!(verdict);
            }
            let meta = json!({"item":b["item"],"revision":b["revision"],"command":rule["line"],"case":case,"mission":m["id"]});
            db.execute(
                "INSERT OR IGNORE INTO delivery_results VALUES(?,?,?,?,?,?)",
                params![t, b["anchor"], b["item"], m["point"], meta, receipt],
            )?;
        }
    }
    m["receipts"] = results;
    if missing {
        m["check"]["unmatched"] = json!(true);
    }
    Ok(())
}
pub(super) fn unmet(db: &Connection, m: &Value) -> Result<Vec<String>> {
    let mut gaps = vec![];
    let mut seen = std::collections::HashSet::new();
    for item in scoped(db, m)? {
        let anchor = n(&item["anchor"]);
        if seen.insert(anchor) {
            let doc = outcomes::load(db, n(&m["session"]), anchor)?;
            let report = outcomes::describe(db, &doc)?;
            for i in list(&report["items"]) {
                if !matches!(s(&i["status"]), "passed" | "manual") {
                    gaps.push(s(&i["title"]).to_owned());
                }
            }
        }
    }
    Ok(gaps)
}
