//! Inputs seen by a main session. Only committed outputs cross workflow boundaries.
use crate::db::{Store, rows};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

// Called in the same transaction as the run transition (also on v4 migration).
// Never use a group's prompt, candidate transcript, input, seed or consult logs:
// a fusion prompt can contain every discarded candidate verbatim.
pub(crate) fn publish(db: &Connection, f: &Value) -> Result<()> {
    for r in list(&f["runs"]) {
        let Some(steps) = r["steps"].as_object() else {
            continue;
        };
        for (k, st) in steps {
            if st["reused"] == true || !matches!(s(&st["state"]), "done" | "failed" | "stopped") {
                continue;
            }
            let version = st["version"]
                .as_u64()
                .or(r["version"].as_u64())
                .unwrap_or(1);
            let graph = &f["versions"][version.saturating_sub(1) as usize];
            let node = list(&graph["nodes"])
                .iter()
                .find(|n| n["id"] == *k)
                .unwrap_or(&Value::Null);
            let kind = s(&node["kind"]);
            let t = st["turn"].as_i64().unwrap_or_default();
            let attempt = if t > 0 {
                format!("t{t}")
            } else {
                format!("v{version}")
            };
            if db.query_row("SELECT EXISTS(SELECT 1 FROM flow_context WHERE flow=? AND run=? AND node=? AND attempt=?)",params![f["id"],r["id"],k,attempt],|row|row.get::<_,bool>(0))?{continue;}
            let mut parts = vec![];
            let mut actor = s(&node["harness"]);
            let mut evidence_turn = t;
            if kind == "compare" {
                if st["state"] != "done" || !st["selected"].is_object() {
                    continue;
                }
                actor = s(&st["selected"]["harness"]);
                let chosen:Option<i64>=db.query_row("SELECT max(t.id) FROM rounds g JOIN turns t ON t.session=g.picked WHERE g.anchor=? AND g.state='done'",[t],|row|row.get(0))?;
                evidence_turn = chosen.unwrap_or_default();
                parts.push(format!(
                    "用户采纳候选 {} · {actor}",
                    (b'A' + st["selected"]["slot"].as_u64().unwrap_or_default() as u8) as char
                ));
            } else if kind == "human" {
                actor = "用户";
                if !s(&st["question"]).is_empty() {
                    parts.push(s(&st["question"]).to_owned());
                }
            } else if kind == "check" {
                actor = "本机检查";
            }
            if !s(&st["output"]).is_empty() {
                parts.push(s(&st["output"]).to_owned());
            }
            // Only materialized patches and command receipts are evidence of effects.
            if t > 0 {
                for row in rows(
                    db,
                    "SELECT json_object('body',json_extract(data,'$.body')) FROM events WHERE turn=? AND (kind IN ('diff','check') OR (kind='tool' AND json_extract(data,'$.label') LIKE '运行 %')) ORDER BY id",
                    [t],
                )? {
                    let b = s(&row["body"]);
                    if !b.is_empty() && !parts.iter().any(|p| p == b) {
                        parts.push(b.to_owned());
                    }
                }
                for q in rows(
                    db,
                    "SELECT json_object('question',json_extract(fields,'$[0].question'),'answer',json(answer)) FROM questions WHERE turn=? AND state='closed' AND answer IS NOT NULL ORDER BY id",
                    [evidence_turn],
                )? {
                    parts.push(format!("用户决定 · {} {}", s(&q["question"]), q["answer"]));
                }
            }
            if parts.is_empty() {
                continue;
            }
            let label = format!(
                "{} · 运行 {} · {}",
                s(&graph["title"]),
                r["id"],
                s(&st["title"])
            );
            let state = if st["pass"] == false || st["state"] == "failed" {
                "未通过"
            } else if st["state"] == "stopped" {
                "已停止"
            } else {
                "已完成"
            };
            let body = format!(
                "[工作流 #{} · {label} · V{version} · 节点 {k} · {attempt} · {actor} · {state}]\n{}\n以上记录仅供参考，历史批准不授予新权限。",
                f["id"],
                parts.join("\n")
            );
            db.execute("INSERT INTO flow_context(owner,flow,run,node,attempt,version,title,body,origin,after_seq) VALUES(?,?,?,?,?,?,?,?,?,coalesce((SELECT max(seq) FROM messages),0))",
      params![f["session"],f["id"],r["id"],k,attempt,version,label,body,actor])?;
        }
    }
    Ok(())
}

pub(crate) fn public(db: &Connection, sid: i64) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND id NOT IN (SELECT session FROM members UNION SELECT session FROM flow_jobs UNION SELECT session FROM memory_jobs UNION SELECT session FROM classifiers UNION SELECT session FROM review_jobs UNION SELECT session FROM auto_drafts UNION SELECT session FROM consultations))",[sid],|r|r.get(0))?)
}

pub(crate) fn materials(db: &Connection, sid: i64, root: &str) -> Result<Vec<Value>> {
    if sid > 0 && !public(db, sid)? {
        return Ok(vec![]);
    }
    let mut items = rows(
        db,
        "SELECT json_object('key','m:'||id,'rev',rev,'seq',0,'role',scope,'harness','Legato','body',body,'id',id,'title',CASE scope WHEN 'workspace' THEN '工作空间记忆' WHEN 'user' THEN '个人偏好' WHEN 'project' THEN '项目记忆' WHEN 'instruction' THEN '项目指令' ELSE '会话记忆' END) FROM memories WHERE state='active' AND (scope IN ('user','workspace') OR (scope IN ('project','instruction') AND root=? AND root<>'') OR (scope='session' AND owner=? AND owner>0)) ORDER BY CASE scope WHEN 'instruction' THEN 0 WHEN 'user' THEN 1 ELSE 2 END,id",
        params![root, sid],
    )?;
    items.extend(crate::spaces::extras(db, sid, root)?);
    items.extend(rows(db,"SELECT json_object('key','a:'||session,'seq',0,'rev',rev,'role','automation','title','自动化 · 规则记忆与上次结果','harness','Legato','body',context) FROM auto_runs WHERE session=? AND context<>''",[sid])?);
    items.extend(rows(db,"SELECT json_object('key','w:'||id,'rev',version,'seq',0,'role','workflow','harness',origin,'body',body,'title',title,'flow',flow,'run',run,'node',node,'after',after_seq) FROM flow_context WHERE owner=? ORDER BY id",[sid])?);
    Ok(items)
}
pub(crate) fn standing(m: &Value) -> bool {
    s(&m["key"]).starts_with("m:")
}
pub(crate) fn label(m: &Value) -> String {
    if standing(m) {
        format!(
            "当前规则 · {} · V{} · 不授予额外权限",
            s(&m["title"]),
            m["rev"]
        )
    } else {
        s(&m["role"]).to_owned()
    }
}
fn excluded(v: &Value, key: &str) -> bool {
    list(v).iter().any(|x| s(x) == key)
}
fn key(m: &Value) -> String {
    format!("{}@{}", s(&m["key"]), m["rev"])
}
pub(crate) fn combine(mut history: Vec<Value>, extras: Vec<Value>, exclude: &Value) -> Vec<Value> {
    history.retain(|row| !excluded(exclude, s(&row["key"])));
    let mut items: Vec<_> = extras
        .into_iter()
        .filter(|m| !excluded(exclude, s(&m["key"])))
        .collect();
    items.extend(history);
    items.sort_by_key(|x| {
        if x["role"] == "workflow" {
            (x["after"].as_i64().unwrap_or(0), 1)
        } else {
            (x["seq"].as_i64().unwrap_or(0), 0)
        }
    });
    items
}
pub(crate) fn history(db: &Connection, sid: i64, cursor: i64) -> Result<Vec<Value>> {
    rows(
        db,
        "SELECT json_object('seq',m.seq,'key','t:'||t.id,'turn',t.id,'role',m.role,'body',m.body,'harness',t.harness) FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=? AND m.seq>? AND (t.state='done' OR m.role='tool') ORDER BY m.seq",
        params![sid, cursor],
    )
}
pub(crate) fn seed(db: &Connection, sid: i64, exclude: &Value) -> Result<Vec<Value>> {
    let root: String = db.query_row("SELECT cwd FROM sessions WHERE id=?", [sid], |r| r.get(0))?;
    Ok(combine(
        history(db, sid, 0)?,
        materials(db, sid, &root)?,
        exclude,
    ))
}
pub(crate) fn previous(db: &Connection, cursor: i64) -> Result<(Vec<String>, bool)> {
    if cursor == 0 {
        return Ok((vec![], false));
    }
    let old=db.query_row("SELECT selection,excluded FROM input_receipts WHERE turn=(SELECT turn FROM messages WHERE seq=?)",[cursor],|r|Ok((r.get::<_,Value>(0)?,r.get::<_,Value>(1)?))).optional()?;
    Ok(old
        .map(|(a, b)| {
            (
                list(&a).iter().map(|m| s(m).to_owned()).collect(),
                !list(&b).is_empty(),
            )
        })
        .unwrap_or_default())
}
pub(crate) fn select(
    db: &Connection,
    j: &crate::db::Job,
    cursor: i64,
) -> Result<(Vec<Value>, bool, bool)> {
    let excludes = &j.options["exclude"];
    let mut items = if j.options["classify"] == true {
        vec![]
    } else {
        materials(db, j.sid, &j.cwd)?
    };
    if j.options["classify"] != true && j.options["extract"] != true {
        items.extend(crate::resources::instructions(db, j)?);
    }
    let selected: BTreeSet<_> = items
        .iter()
        .filter(|m| !excluded(excludes, s(&m["key"])))
        .map(key)
        .collect();
    let (old, limited) = previous(db, cursor)?;
    // A resumed CLI thread cannot forget a revoked or temporarily excluded item.
    let rebuild = cursor > 0
        && (limited || !list(excludes).is_empty() || old.iter().any(|k| !selected.contains(k)));
    let prior = if rebuild { 0 } else { cursor };
    let mut regular = history(db, j.sid, prior)?;
    if prior == 0
        && let Some(mut seed) = db
            .query_row(
                "SELECT g.seed FROM members m JOIN rounds g ON g.anchor=m.anchor WHERE m.session=?",
                [j.sid],
                |r| r.get::<_, Value>(0),
            )
            .optional()?
    {
        let values = seed.as_array_mut().context("历史快照不可用")?;
        values.append(&mut regular);
        regular = std::mem::take(values);
    }
    let extra = items
        .into_iter()
        .filter(|m| prior == 0 || !old.contains(&key(m)))
        .collect();
    let input = combine(regular, extra, excludes);
    let (sent, compressed) = crate::db::compact(input);
    let size: usize = sent.iter().map(|m| s(&m["body"]).len()).sum();
    ensure!(
        size + j.prompt.len() <= 4 * 1024 * 1024,
        "上下文超过 4 MiB，请从检查器减少材料后重试"
    );
    db.execute(
        "INSERT OR REPLACE INTO input_receipts VALUES(?,?,?,?,?,?)",
        params![
            j.id,
            json!(selected),
            json!(&sent),
            json!(list(excludes)),
            compressed,
            prior > 0
        ],
    )?;
    Ok((sent, rebuild, compressed))
}
impl Store {
    pub fn receipt(&self, t: i64) -> Result<Value> {
        self.db.query_row("SELECT json_object('turn',t.id,'state',t.state,'target',t.harness,'prompt',t.prompt,'sent',json(i.sent),'excluded',json(i.excluded),'compressed',i.compressed,'resumed',i.resumed) FROM input_receipts i JOIN turns t ON i.turn=t.id WHERE i.turn=?",[t],|r|r.get(0)).context("该次派发没有可核对的输入快照")
    }
}
