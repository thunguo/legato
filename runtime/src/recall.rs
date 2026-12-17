//! Local read-only history for a public turn. No caller-provided project, path,
//! session or task is used to choose the search scope.
use crate::{
    adapter::ContextRun,
    context,
    db::{Job, rows},
    hub::{list, s},
    objectives::{self, n},
    outcomes, spaces,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Value, json};

pub(crate) fn lookup(db: &Connection, j: &Job, args: &Value) -> Result<Value> {
    let kind = s(&args["kind"]);
    let id = s(&args["id"]);
    let q = s(&args["query"]).trim();
    ensure!(
        matches!(
            kind,
            "message"
                | "decisions"
                | "changes"
                | "reviews"
                | "tests"
                | "search"
                | "workflow"
                | "suggest"
        ),
        "未知的历史查询类型"
    );

    ensure!(
        q.len() <= 2048 && id.len() <= 128 && context::public(db, j.sid)?,
        "查询不可用"
    );
    let scope:Value=db.query_row("SELECT json_object('goal',h.goal,'epoch',h.epoch,'roots',json(h.roots),'exclude',json(h.excluded)) FROM history_scope h JOIN turns t ON t.id=h.turn WHERE t.session=? AND t.id=? AND t.cancel=0 AND t.state IN ('running','waiting')",params![j.sid,j.id],|r|r.get(0))?;
    let goal = n(&scope["goal"]);
    ensure!(
        objectives::focus(db, j.sid)?.1 == n(&scope["epoch"])
            && objectives::assigned(db, j.id)? == goal
            && scope["roots"] == json!(spaces::roots(db, j.sid)?)
            && !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM archived WHERE session=?)",
                [j.sid],
                |r| r.get::<_, bool>(0)
            )?,
        "授权范围已改变"
    );
    if kind == "suggest" {
        ensure!(
            !q.is_empty() && q.chars().count() <= 100 && !q.contains(char::is_control),
            "请提供短标题"
        );
        db.execute(
            "INSERT OR IGNORE INTO goal_suggestions(turn,title) VALUES(?,?)",
            params![j.id, q],
        )?;
        return Ok(json!({"suggested":true,"created":false}));
    }
    let (_, _, skip) = objectives::scope(db, j.sid, j.id, &scope["exclude"])?;
    let excluded = |key: &str| list(&skip).iter().any(|x| x == key);
    let mut prompts = Vec::new();
    let mut hits = vec![];
    let mut size = 0;
    let mut push = |tag: &str, key: String, source: Value, body: &str| {
        if hits.len() >= 20
            || size >= 40000
            || (kind != "search" && kind != tag)
            || (!id.is_empty() && id != key)
        {
            return;
        }
        let Some(pos) = body.find(q) else { return };
        let excerpt = if id.is_empty() {
            let boundary = |mut i: usize| {
                while !body.is_char_boundary(i) {
                    i -= 1
                }
                i
            };
            let start = boundary(pos.saturating_sub(80));
            &body[start..boundary((pos + 460.max(q.len())).min(body.len()))]
        } else {
            body
        };
        if excerpt.len() > 256 * 1024 {
            return;
        }
        size += excerpt.len();
        hits.push(json!({"kind":tag,"id":key,"source":source,"body":excerpt,"excerpt":excerpt.len()!=body.len()}));
    };
    if matches!(kind, "search" | "decisions") {
        for m in crate::mandates::materials(db, j.sid, goal, &skip)? {
            push(
                "decisions",
                s(&m["key"]).to_owned(),
                json!({"revision":m["rev"],"state":"active"}),
                s(&m["body"]),
            );
        }
    }
    if matches!(
        kind,
        "search" | "message" | "decisions" | "changes" | "tests"
    ) {
        let records = rows(
            db,
            "SELECT json_object('turn',t.id,'harness',t.harness,'seq',m.seq,'created',t.created,'role',m.role,'body',m.body) FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=? AND t.state='done' AND t.id!=? ORDER BY m.seq DESC",
            params![j.sid, j.id],
        )?;
        for row in records {
            if excluded(&format!("t:{}", row["turn"])) {
                continue;
            }
            let src = json!({"created":row["created"],"turn":row["turn"],"seq":row["seq"],"role":row["role"],"harness":row["harness"]});
            let key = format!("msg:{}", row["seq"]);
            let body = s(&row["body"]);
            push("message", key.clone(), src.clone(), body);
            if kind == "decisions" && row["role"] == "user" {
                prompts.push((key, src, row))
            }
        }
        for row in rows(
            db,
            "SELECT json_object('id',e.id,'turn',e.turn,'kind',e.kind,'version',e.id,'ok',json_extract(data,'$.ok'),'text',json_extract(data,'$.body'),'path',json_extract(data,'$.path')) FROM events e JOIN turns t ON t.id=e.turn WHERE t.session=? AND t.state='done' AND e.kind IN ('diff','check') ORDER BY e.id DESC",
            [j.sid],
        )? {
            if !excluded(&format!("t:{}", row["turn"])) {
                push(
                    if row["kind"] == "diff" {
                        "changes"
                    } else {
                        "tests"
                    },
                    format!("event:{}", row["id"]),
                    json!({"turn":row["turn"],"path":row["path"],"event":row["version"],"ok":row["ok"],"historical":true}),
                    s(&row["text"]),
                );
            }
        }
        for row in rows(
            db,
            "SELECT json_object('id',q.id,'turn',q.turn,'question',json_extract(fields,'$[0].question'),'answer',json(answer)) FROM questions q JOIN turns t ON t.id=q.turn WHERE t.session=? AND q.state='closed' AND q.answer IS NOT NULL AND json_extract(fields,'$[0].kind') IS NULL AND coalesce(json_extract(fields,'$[0].interaction'),'input')='input'",
            [j.sid],
        )? {
            if !excluded(&format!("t:{}", row["turn"])) {
                push(
                    "decisions",
                    format!("decision:{}", row["id"]),
                    json!({"turn":row["turn"]}),
                    &row.to_string(),
                );
            }
        }
    }
    if matches!(kind, "search" | "workflow") {
        for row in rows(
            db,
            "SELECT json_object('id',id,'flow',flow,'node',node,'run',run,'version',version,'body',body) FROM flow_context WHERE owner=? ORDER BY id DESC",
            [j.sid],
        )? {
            if !excluded(&format!("w:{}", row["id"])) {
                push(
                    "workflow",
                    format!("flow:{}", row["id"]),
                    json!({"published":true,"flow":row["flow"],"node":row["node"],"run":row["run"],"version":row["version"]}),
                    s(&row["body"]),
                );
            }
        }
    }
    if matches!(kind, "search" | "reviews" | "tests" | "decisions") {
        for d in objectives::documents(db, j.sid, goal)? {
            if !objectives::allowed(&d, &skip) {
                continue;
            }
            let a = n(&d["anchor"]);
            push(
                "decisions",
                format!("requirements:{a}"),
                json!({"anchor":a,"revision":d["rev"]}),
                &json!({"criteria":d["items"],"flags":d["flags"]}).to_string(),
            );
            for (index, j) in outcomes::job_data(db, &d)?.into_iter().enumerate() {
                let src = json!({"anchor":a,"harness":j["harness"],"point":j["point"],"stale":j["stale"]==true||j["oldSpec"]==true,"version":d["rev"]});
                for issue in list(&j["issues"]) {
                    push(
                        "reviews",
                        format!("issue:{}", s(&issue["id"])),
                        src.clone(),
                        &issue.to_string(),
                    );
                }
                if j["kind"] == "check" || j["kind"] == "sign" {
                    push("tests",format!("evidence:{a}:{}:{index}",d["rev"]),src,&json!({"status":j["state"],"check":j["test"],"note":j["note"],"empty":j["empty"]}).to_string());
                }
            }
        }
    }
    // Ordinary user prompts are fallback evidence, after decisions and explicit criteria.
    for (key, src, row) in prompts {
        push("decisions", key, src, s(&row["body"]));
    }
    ensure!(
        id.is_empty() || !hits.is_empty(),
        "材料未找到或不在本轮范围"
    );
    Ok(json!({"results":hits,"historical":true}))
}
pub(crate) fn query(ctx: &mut ContextRun<'_>, args: &Value) -> Result<Value> {
    ctx.check()?;
    let tx = ctx
        .db
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = lookup(&tx, ctx.job, args);
    let (ok, text, ids) = match result {
        Ok(v) => (
            true,
            v.to_string(),
            list(&v["results"])
                .iter()
                .map(|x| s(&x["id"]).to_owned())
                .collect::<Vec<_>>(),
        ),
        Err(_) => (
            false,
            "历史材料不可用或权限已变化。请用户重新选择引用。".into(),
            vec![],
        ),
    };
    let label = if args["kind"] == "suggest" {
        "建议建立任务"
    } else {
        "查阅历史"
    };
    let data = json!({"label":label,"ok":ok,"body":if ok{format!("{} · {}",s(&args["kind"]),ids.join("、"))}else{text.clone()},"history":true,"sources":ids});
    tx.execute(
        "INSERT INTO events(turn,kind,data) VALUES(?,'tool',?)",
        params![ctx.job.id, data],
    )?;
    tx.commit()?;
    Ok(json!({"ok":ok,"text":text}))
}
