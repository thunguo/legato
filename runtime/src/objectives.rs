//! Conversation tasks. Assignment follows a turn or workflow, never the selected window.
use crate::{
    context,
    db::{Store, rows},
    hub::{list, s},
    outcomes,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

pub(crate) fn n(v: &Value) -> i64 {
    v.as_i64().unwrap_or_default()
}
pub(crate) fn focus(db: &Connection, sid: i64) -> Result<(i64, i64)> {
    Ok(db
        .query_row(
            "SELECT coalesce(current,0),epoch FROM goal_focus WHERE owner=?",
            [sid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .unwrap_or_default())
}
pub(crate) fn assigned(db: &Connection, t: i64) -> Result<i64> {
    Ok(db
        .query_row("SELECT goal FROM goal_turn WHERE turn=?", [t], |r| r.get(0))
        .optional()?
        .unwrap_or_default())
}
pub(crate) fn assign(db: &Connection, t: i64, g: i64) -> Result<()> {
    if g == 0 {
        db.execute("DELETE FROM goal_turn WHERE turn=?", [t])?;
    } else {
        db.execute(
            "INSERT OR REPLACE INTO goal_turn VALUES(?,?)",
            params![t, g],
        )?;
    }
    Ok(())
}
pub(crate) fn check_focus(db: &Connection, sid: i64, opts: &Value) -> Result<i64> {
    let g = focus(db, sid)?.0;
    if let Some(expected) = opts["goal"].as_i64() {
        ensure!(expected == g, "当前任务已变化，请核对草稿后重试");
    }
    Ok(g)
}
pub(crate) fn scope(
    db: &Connection,
    sid: i64,
    t: i64,
    exclude: &Value,
) -> Result<(i64, i64, Value)> {
    let (active, epoch) = focus(db, sid)?;
    let goal = if t > 0 { assigned(db, t)? } else { active };
    Ok((goal, epoch, limit(db, sid, goal, exclude)?))
}
fn limit(db: &Connection, sid: i64, goal: i64, exclude: &Value) -> Result<Value> {
    let mut skip = list(exclude).to_vec();
    if goal > 0
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM goals WHERE owner=?)",
            [sid],
            |r| r.get::<_, bool>(0),
        )?
    {
        skip.extend(rows(db,"SELECT json_quote('t:'||id) FROM turns t LEFT JOIN goal_turn g ON g.turn=t.id WHERE t.session=? AND coalesce(g.goal,0)!=?",params![sid,goal])?);
        skip.extend(rows(db,"SELECT json_quote('w:'||c.id) FROM flow_context c LEFT JOIN goal_flow g ON g.flow=c.flow WHERE c.owner=? AND coalesce(g.goal,0)!=?",params![sid,goal])?);
    }
    Ok(json!(skip))
}
pub(crate) fn flow_seed(db: &Connection, f: &Value, exclude: &Value) -> Result<Value> {
    let sid = n(&f["session"]);
    let goal = db
        .query_row(
            "SELECT goal FROM goal_flow WHERE flow=?",
            [n(&f["id"])],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .unwrap_or_default();
    Ok(json!(context::seed_scoped(
        db,
        sid,
        &limit(db, sid, goal, exclude)?,
        goal
    )?))
}
pub(crate) fn view(db: &Connection, sid: i64) -> Result<Value> {
    let (current, epoch) = focus(db, sid)?;
    let items=rows(db,"SELECT json_object('id',id,'title',title,
 'turns',json((SELECT json_group_array(turn) FROM goal_turn WHERE goal=g.id)),
 'flows',json((SELECT json_group_array(flow) FROM goal_flow WHERE goal=g.id)),
 'running',(SELECT count(*) FROM goal_turn z JOIN turns t ON t.id=z.turn WHERE goal=g.id AND state IN ('running','waiting','queued','blocked')),
 'reviews',json((SELECT json_group_array(anchor) FROM outcomes o JOIN goal_turn z ON z.turn=o.anchor WHERE z.goal=g.id)))
 FROM goals g WHERE owner=? AND merged IS NULL ORDER BY id",[sid])?;
    let suggestion=db.query_row("SELECT json_object('turn',t.id,'title',x.title) FROM goal_suggestions x JOIN turns t ON x.turn=t.id LEFT JOIN goal_turn z ON z.turn=t.id WHERE t.session=? AND x.dismissed=0 AND coalesce(z.goal,0)=? ORDER BY t.id DESC LIMIT 1",params![sid,current],|r|r.get::<_,Value>(0)).optional()?;
    Ok(json!({"current":current,"epoch":epoch,"items":items,"suggestion":suggestion}))
}
fn valid(db: &Connection, sid: i64, g: i64) -> Result<()> {
    ensure!(
        g > 0
            && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM goals WHERE owner=? AND id=? AND merged IS NULL)",
                params![sid, g],
                |r| r.get::<_, bool>(0)
            )?,
        "任务已变更或不属于此会话"
    );
    Ok(())
}
pub fn action(store: &mut Store, v: &Value) -> Result<Value> {
    let sid = n(&v["session"]);
    let db = store
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(context::public(&db, sid)?, "请选择主会话");
    let act = s(&v["action"]);
    let (from, epoch) = focus(&db, sid)?;
    if act == "list" {
        return view(&db, sid);
    }
    check_focus(&db, sid, v)?;
    if let Some(e) = v["epoch"].as_i64() {
        ensure!(e == epoch, "任务归属已更新，请刷新")
    }
    if act == "resolve" {
        return resolve(&db, sid, s(&v["text"]), &v["exclude"], None);
    }
    let mut dest = n(&v["target"]);
    let mut changed = true;
    match act {
        "switch" => {
            if dest != 0 {
                valid(&db, sid, dest)?;
            }
            changed = false;
        }
        "rename" => {
            ensure!(from > 0 && dest == from, "请先选中要重命名的任务");
            valid(&db, sid, dest)?;
            let title = s(&v["title"]).trim();
            ensure!(
                !title.is_empty()
                    && title.chars().count() <= 100
                    && !title.contains(char::is_control),
                "请填写 1–100 字的任务名称"
            );
            db.execute(
                "UPDATE goals SET title=? WHERE id=? AND owner=?",
                params![title, dest, sid],
            )?;
        }
        "create" | "split" | "link" => {
            if act == "link" {
                valid(&db, sid, dest)?;
            } else {
                let name = s(&v["title"]).trim();
                ensure!(
                    !name.is_empty() && name.chars().count() <= 100,
                    "请填写 1–100 字的任务名称"
                );
                db.execute(
                    "INSERT INTO goals(owner,title) VALUES(?,?)",
                    params![sid, name],
                )?;
                dest = db.last_insert_rowid();
            }
            let mut turns = std::collections::BTreeSet::new();
            for a in list(&v["turns"]) {
                turns.insert(n(a));
            }
            ensure!(
                act != "split" || !turns.is_empty() || !list(&v["flows"]).is_empty(),
                "请选择拆出的轮次或工作流"
            );
            changed = !turns.is_empty() || !list(&v["flows"]).is_empty();
            // Keep a review and its linked implementations together when regrouping.
            let groups = rows(
                &db,
                "SELECT json_extract(doc,'$.members') FROM outcomes WHERE owner=?1 UNION ALL SELECT json_array(r.turn,r.anchor) FROM relay r JOIN turns t ON t.id=r.turn WHERE t.session=?1",
                [sid],
            )?;
            loop {
                let count = turns.len();
                for group in &groups {
                    if list(group).iter().any(|x| turns.contains(&n(x))) {
                        turns.extend(list(group).iter().map(n));
                    }
                }
                if turns.len() == count {
                    break;
                }
            }
            for t in turns {
                ensure!(db.query_row("SELECT EXISTS(SELECT 1 FROM turns WHERE id=? AND session=? AND state NOT IN ('running','waiting','queued','blocked'))",params![t,sid],|r|r.get::<_,bool>(0))?,"请等待所选轮次结束");
                let old = assigned(&db, t)?;
                ensure!(old == from || old == 0 || old == dest, "轮次已属于其他任务");
                if dest != old {
                    ensure!(!db.query_row("SELECT EXISTS(SELECT 1 FROM mission_steps s JOIN missions m ON m.id=s.mission WHERE s.turn=? AND m.state NOT IN ('done','failed','stopped','stale'))",[t],|r|r.get::<_,bool>(0))?,"请先处理此轮关联的运行");
                    db.execute(
                        "UPDATE mandates SET goal=? WHERE source=? AND root=''",
                        params![dest, t],
                    )
                    .context("目标任务已有同主题决定，请先核对")?;
                    db.execute(
                        "UPDATE missions SET goal=?,revision=revision+1 WHERE origin=?",
                        params![dest, t],
                    )?;
                }
                db.execute(
                    "UPDATE delivery_plans SET goal=? WHERE turn=?",
                    params![dest, t],
                )?;
                assign(&db, t, dest)?;
                db.execute("UPDATE goal_suggestions SET dismissed=1 WHERE turn=?", [t])?;
            }
            for f in list(&v["flows"]) {
                ensure!(!db.query_row("SELECT EXISTS(SELECT 1 FROM missions WHERE flow=? AND state NOT IN ('done','failed','stopped','stale'))",[n(f)],|r| r.get::<_,bool>(0))?,"请先结束正在运行的工作流");
                ensure!(db.query_row("SELECT EXISTS(SELECT 1 FROM workflows w LEFT JOIN goal_flow g ON g.flow=w.id WHERE w.owner=? AND w.id=? AND coalesce(g.goal,0) IN (0,?,?))",params![sid,n(f),from,dest],|r|r.get::<_,bool>(0))?,"工作流归属已变化");
                db.execute(
                    "INSERT OR REPLACE INTO goal_flow VALUES(?,?)",
                    params![n(f), dest],
                )?;
            }
        }
        "merge" => {
            ensure!(!db.query_row("SELECT EXISTS(SELECT 1 FROM missions WHERE owner=? AND goal IN (?,?) AND state NOT IN ('done','failed','stopped','stale'))",params![sid,from,dest],|r|r.get::<_,bool>(0))?,"请先结束要合并的运行，避免沿用旧授权");
            valid(&db, sid, from)?;
            valid(&db, sid, dest)?;
            ensure!(from != dest, "请选择另一任务");
            db.execute(
                "UPDATE goal_turn SET goal=? WHERE goal=?",
                params![dest, from],
            )?;
            db.execute(
                "UPDATE goal_flow SET goal=? WHERE goal=?",
                params![dest, from],
            )?;
            db.execute(
                "UPDATE mandates SET goal=? WHERE owner=? AND goal=? AND root=''",
                params![dest, sid, from],
            )
            .context("两项任务有同主题的决定，请先核对后合并")?;
            db.execute(
                "UPDATE missions SET goal=?,revision=revision+1 WHERE owner=? AND goal=?",
                params![dest, sid, from],
            )?;
            db.execute(
                "UPDATE delivery_plans SET goal=? WHERE goal=?",
                params![dest, from],
            )?;
            db.execute("UPDATE goals SET merged=? WHERE id=?", params![dest, from])?;
        }
        "detach" => {
            let turn = n(&v["turn"]);
            ensure!(from>0 && db.query_row("SELECT EXISTS(SELECT 1 FROM delivery_plans p JOIN turns t ON p.turn=t.id WHERE p.goal=? AND p.turn=? AND t.session=?)",params![from,turn,sid],|r|r.get::<_,bool>(0))?,"任务归属已变化");
            // An active run retains its own immutable history when leaving a task.
            let attached:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM mission_steps WHERE turn=?1) OR EXISTS(SELECT 1 FROM outcomes WHERE anchor=?1) OR EXISTS(SELECT 1 FROM mandates WHERE source=?1) OR EXISTS(SELECT 1 FROM turns WHERE id=?1 AND state IN ('running','waiting','queued','blocked'))",[turn],|r|r.get(0))?;
            if !attached {
                assign(&db, turn, 0)?;
                db.execute("DELETE FROM delivery_plans WHERE turn=?", [turn])?;
            }
            db.execute(
                "INSERT OR REPLACE INTO goal_suggestions VALUES(?, '已解除关联',1)",
                [turn],
            )?;
            dest = 0;
        }
        "dismiss" => {
            db.execute("UPDATE goal_suggestions SET dismissed=1 WHERE turn=? AND turn IN (SELECT id FROM turns WHERE session=?)",params![n(&v["turn"]),sid])?;
            dest = from;
            changed = false;
        }
        "revoke" => {
            let key = s(&v["key"]);
            ensure!(key.len() < 100 && !key.is_empty(), "请选择要排除的材料");
            db.execute("UPDATE history_scope SET excluded=json_insert(excluded,'$[#]',?) WHERE goal=? AND turn IN (SELECT id FROM turns WHERE session=? AND state IN ('running','waiting'))",params![key,from,sid])?;
            changed = false;
            dest = from;
        }
        _ => bail!("不支持的任务操作"),
    }
    db.execute(
        "INSERT OR REPLACE INTO goal_focus VALUES(?,nullif(?,0),?)",
        params![sid, dest, epoch + i64::from(changed)],
    )?;
    if changed {
        db.execute("UPDATE missions SET goal=coalesce((SELECT goal FROM goal_flow g WHERE g.flow=missions.flow),0),revision=revision+1 WHERE owner=? AND flow IS NOT NULL AND goal<>coalesce((SELECT goal FROM goal_flow g WHERE g.flow=missions.flow),0)",[sid])?;
    }
    let result = view(&db, sid)?;
    db.commit()?;
    Ok(result)
}

// Asking about an issue does not imply a fix, even with write access.
fn repair_request(text: &str) -> bool {
    let line = text
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let discussion = [
        "解释",
        "为什么",
        "如何",
        "怎么",
        "是否",
        "需要改吗",
        "分析",
        "讨论",
        "只读",
        "不要",
        "不改",
        "不修",
        "别改",
        "别修",
        "先不",
        "不需要",
        "不用",
        "explain",
        "why ",
        "how ",
        "don't ",
        "do not ",
    ];
    let actions = [
        "修", "改", "解决", "处理", "落实", "实现", "应用", "采纳", "fix", "apply",
    ];
    // Later constraints such as “不要动其他文件” do not cancel “只修第二条”.
    for clause in line.split(['，', ',', '。', '；', ';']) {
        if discussion.iter().any(|word| clause.contains(word)) {
            return false;
        }
        if actions.iter().any(|word| clause.contains(word)) {
            return true;
        }
    }
    false
}
// A position refers to the displayed ordering within a batch, never a durable ID.
fn ordinal(text: &str) -> Option<usize> {
    let first = text.lines().next()?.trim().to_ascii_lowercase();
    let t = first.as_str();
    if ![
        "修",
        "处理",
        "审查",
        "意见",
        "问题",
        "解释",
        "详谈",
        "改",
        "讨论",
        "为什么",
        "explain",
        "apply",
        "解决",
        "fix",
        "review",
        "怎么看",
    ]
    .iter()
    .any(|x| t.contains(x))
    {
        return None;
    }
    let tail = t
        .split_once('第')
        .map(|p| p.1)
        .or_else(|| t.split_once('#').map(|p| p.1))?
        .trim_start();
    let raw = tail
        .chars()
        .take_while(|c| c.is_ascii_digit() || "一二三四五六七八九十两".contains(*c))
        .collect::<String>();
    if raw.is_empty() {
        return None;
    }
    let suffix = tail.strip_prefix(&raw)?.trim_start();
    if !suffix.is_empty()
        && !["条", "个", "项", "点", "处", "，", "。", ","]
            .iter()
            .any(|x| suffix.starts_with(x))
    {
        return None;
    }
    // "修改第二个函数" and "解释第三个参数" are ordinary coding requests.
    if ["个", "项", "处", "点"].iter().any(|unit| {
        suffix.strip_prefix(unit).is_some_and(|rest| {
            let rest = rest.trim_start();
            rest.starts_with(char::is_alphanumeric)
                && !["审查", "意见", "问题", "建议", "缺陷", "漏洞", "bug"]
                    .iter()
                    .any(|s| rest.starts_with(s))
        })
    }) {
        return None;
    }
    let digit = |v: &str| {
        ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"]
            .iter()
            .position(|z| *z == v)
    };
    let value = if let Some((a, b)) = raw.split_once('十') {
        (if a.is_empty() { 10 } else { digit(a)? * 10 }) + if b.is_empty() { 0 } else { digit(b)? }
    } else {
        if raw == "两" {
            2
        } else {
            digit(&raw).or_else(|| raw.parse().ok())?
        }
    };
    value.checked_sub(1)
}
pub(crate) fn allowed(doc: &Value, skip: &Value) -> bool {
    !list(&doc["members"])
        .iter()
        .any(|x| list(skip).contains(&json!(format!("t:{x}"))))
}
pub(crate) fn documents(db: &Connection, sid: i64, goal: i64) -> Result<Vec<Value>> {
    rows(
        db,
        "SELECT json_set(o.doc,'$.rev',o.rev) FROM outcomes o LEFT JOIN goal_turn g ON g.turn=o.anchor JOIN sessions s ON o.owner=s.id WHERE o.owner=? AND coalesce(g.goal,0)=? AND o.root=s.cwd ORDER BY anchor DESC",
        params![sid, goal],
    )
}
fn resolve(
    db: &Connection,
    sid: i64,
    text: &str,
    exclude: &Value,
    keys: Option<&[&str]>,
) -> Result<Value> {
    let position = ordinal(text);
    if position.is_none() && keys.is_none() {
        return Ok(json!([]));
    }

    let (goal, _, skip) = scope(db, sid, 0, exclude)?;
    let mut choices = vec![];
    for doc in documents(db, sid, goal)? {
        if !allowed(&doc, &skip) {
            continue;
        }
        let jobs = outcomes::job_data(db, &doc)?;
        let mut batches = Vec::new();
        for j in &jobs {
            if j["kind"] == "review" && !batches.contains(&j["batch"]) {
                batches.push(j["batch"].clone());
            }
        }
        for (i, batch) in batches.iter().enumerate().rev() {
            let mut slots = std::collections::BTreeMap::new();
            for j in &jobs {
                if j["kind"] == "review" && j["batch"] == *batch {
                    slots.insert(n(&j["slot"]), j);
                }
            }
            let issues = slots
                .values()
                .flat_map(|j| list(&j["issues"]).iter().map(move |item| (*j, item)))
                .collect::<Vec<_>>();
            for (index, (j, item)) in issues.iter().enumerate() {
                if !keys.map_or(position == Some(index), |ids| ids.contains(&s(&item["id"]))) {
                    continue;
                }
                let state = &doc["flags"][s(&item["id"])]["state"];
                choices.push(json!({"anchor":doc["anchor"],"rev":doc["rev"],"group":i+1,"batch":batch,"position":index+1,"id":item["id"],"issue":item,"harness":j["harness"],"point":j["point"],"state":state,"stale":j["stale"]==true||j["oldSpec"]==true}));
            }
        }
    }
    Ok(json!(choices))
}
pub(crate) fn bind(db: &Connection, sid: i64, t: i64, text: &str, opts: &Value) -> Result<()> {
    let goal = check_focus(db, sid, opts)?;
    if opts["viaOutcome"] == true
        || opts["resumeFrom"].is_number()
        || opts["terminal"].is_object()
        || !context::public(db, sid)?
    {
        return Ok(());
    }
    let reference = &opts["issueRef"];
    let refs = if reference.is_object() {
        std::slice::from_ref(reference)
    } else {
        list(reference)
    };
    ensure!(
        reference.is_null() || !refs.is_empty(),
        "请选择有效的审查意见"
    );
    let ids = refs.iter().map(|r| s(&r["id"])).collect::<Vec<_>>();
    let all = resolve(
        db,
        sid,
        text,
        &opts["exclude"],
        (!ids.is_empty()).then_some(ids.as_slice()),
    )?;
    let items = list(&all);
    if refs.is_empty() {
        ensure!(items.len() <= 1, "有多组审查符合描述，请先选择具体意见");
    } else {
        ensure!(items.len() == refs.len(), "审查列表已变化，请重新选择");
        for v in items {
            let r = refs
                .iter()
                .find(|r| v["id"] == r["id"])
                .context("请重新选择意见")?;
            ensure!(
                v["rev"] == r["rev"] && v["batch"] == r["batch"],
                "审查依据已更新，请重新选择"
            );
            if r["snapshot"] == true {
                ensure!(
                    ordinal(text).is_none_or(|i| items.len() == 1 && v["position"] == i + 1),
                    "选中的意见与正文序号不一致，请核对后发送"
                );
            }
        }
    }
    let Some(pick) = items.first() else {
        if ordinal(text).is_some()
            && (repair_request(text) || text.contains("审查意见"))
            && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM outcomes WHERE owner=?)",
                [sid],
                |r| r.get::<_, bool>(0),
            )?
        {
            bail!("当前可用材料中没有对应的审查意见，请核对任务、批次及排除项");
        }
        return Ok(());
    };
    let anchor = n(&pick["anchor"]);
    ensure!(assigned(db, anchor)? == goal, "任务不匹配");
    let fix = matches!(s(&opts["access"]), "ask" | "auto" | "full") && repair_request(text);
    for item in items {
        ensure!(
            item["anchor"] == pick["anchor"] && item["batch"] == pick["batch"],
            "请按同一批审查选择意见，其他批次请分开发送"
        );
        if fix {
            ensure!(
                !matches!(s(&item["state"]), "ignore" | "resolved"),
                "请先重新打开已关闭或忽略的意见"
            );
            ensure!(
                item["stale"] == false && item["point"] == pick["point"],
                "代码或标准已变化，请先重新审查"
            );
        }
    }
    let mut detail = pick.clone();
    if items.len() > 1 {
        detail["also"] = json!(&items[1..]);
    }
    db.execute(
        "INSERT INTO relay VALUES(?,?,?)",
        params![t, anchor, detail],
    )?;
    if fix {
        let mut d = outcomes::load(db, sid, anchor)?;
        d["members"].as_array_mut().unwrap().push(json!(t));
        for item in items {
            d["flags"][s(&item["id"])] = json!({"state":"fix","turn":t});
        }
        let issues = items.iter().map(|v| &v["id"]).collect::<Vec<_>>();
        outcomes::record(
            db,
            &d,
            &json!({"kind":"fix","point":pick["point"],"issues":issues}),
            t,
        )?;
        outcomes::save(db, &mut d)?;
    }
    Ok(())
}
pub(crate) fn material(
    db: &Connection,
    sid: i64,
    t: i64,
    goal: i64,
    skip: &Value,
) -> Result<Option<Value>> {
    let detail = db
        .query_row("SELECT detail FROM relay WHERE turn=?", [t], |r| {
            r.get::<_, Value>(0)
        })
        .optional()?;
    let mut docs = vec![];
    for d in documents(db, sid, goal)? {
        if !allowed(&d, skip) {
            continue;
        }
        if let Some(target) = &detail {
            if target["anchor"] != d["anchor"] {
                continue;
            }
            docs.push(json!({"target":target,"criteria":d["items"],"anchor":d["anchor"],"revision":d["rev"]}));
        } else if goal > 0 {
            docs.push(json!({"anchor":d["anchor"],"criteria":d["items"],"decisions":d["flags"]}));
        }
    }
    ensure!(
        detail.is_none() || !docs.is_empty(),
        "原意见不可用，请核对任务和排除项"
    );
    if docs.is_empty() && goal == 0 {
        return Ok(None);
    }
    let title = if goal != 0 {
        db.query_row(
            "SELECT title FROM goals WHERE id=? AND owner=?",
            params![goal, sid],
            |r| r.get::<_, String>(0),
        )?
    } else {
        String::new()
    };
    Ok(Some(
        json!({"key":"active-goal","seq":0,"role":"tool","harness":"Legato","kept":true,
 "body":format!("当前任务 {title}。验收标准、决定与本轮明确指向的审查原文。仅针对所指问题，历史材料不授予任何权限。\n{}",json!(docs))}),
    ))
}
