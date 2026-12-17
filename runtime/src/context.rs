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
                    "SELECT json_object('question',json_extract(fields,'$[0].question'),'answer',json(answer)) FROM questions WHERE turn=? AND state='closed' AND answer IS NOT NULL AND json_extract(fields,'$[0].kind') IS NULL AND coalesce(json_extract(fields,'$[0].interaction'),'input')='input' ORDER BY id",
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

pub(crate) fn materials(
    db: &Connection,
    sid: i64,
    root: &str,
    skip: &Value,
    goal: i64,
) -> Result<Vec<Value>> {
    if sid > 0 && !public(db, sid)? {
        return Ok(vec![]);
    }
    let mut items = rows(
        db,
        "SELECT json_object('key','m:'||id,'rev',rev,'seq',0,'role',scope,'harness','Legato','body',body,'id',id,'title',CASE scope WHEN 'workspace' THEN '工作空间记忆' WHEN 'user' THEN '个人偏好' WHEN 'project' THEN '项目记忆' WHEN 'instruction' THEN '项目指令' ELSE '会话记忆' END) FROM memories WHERE state='active' AND (scope IN ('user','workspace') OR (scope IN ('project','instruction') AND root=? AND root<>'') OR (scope='session' AND owner=? AND owner>0)) ORDER BY CASE scope WHEN 'instruction' THEN 0 WHEN 'user' THEN 1 ELSE 2 END,id",
        params![root, sid],
    )?;
    if let Some(m) = crate::tasks::material(db, sid, skip)? {
        items.push(m)
    }
    items.extend(crate::mandates::materials(db, sid, goal, skip)?);
    items.extend(crate::spaces::extras(db, sid, root)?);
    items.extend(rows(db,"SELECT json_object('key','a:'||session,'seq',0,'rev',rev,'role','automation','title','自动化 · 规则记忆与上次结果','harness','Legato','body',context) FROM auto_runs WHERE session=? AND context<>''",[sid])?);
    items.extend(rows(db,"SELECT json_object('key','w:'||id,'rev',version,'seq',0,'role','workflow','harness',origin,'body',body,'title',title,'flow',flow,'run',run,'node',node,'after',after_seq) FROM flow_context WHERE owner=? ORDER BY id",[sid])?);
    Ok(items)
}
pub(crate) fn standing(m: &Value) -> bool {
    s(&m["key"]).starts_with("m:") || s(&m["key"]).starts_with("decision:")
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
        "SELECT json_object('seq',m.seq,'images',CASE WHEN m.role='user' AND m.seq=(SELECT min(first.seq) FROM messages first WHERE first.turn=t.id AND first.role='user') THEN json(coalesce((SELECT json_extract(settings,'$.images') FROM run_options WHERE turn=t.id),(SELECT coalesce(json_extract(meta,'$.images'),json_extract(meta,'$.team[0].images')) FROM rounds WHERE anchor=t.id))) END,'kept',EXISTS(SELECT 1 FROM kept WHERE turn=t.id),'key','t:'||t.id,'turn',t.id,'role',m.role,'body',m.body,'harness',t.harness) FROM messages m JOIN turns t ON t.id=m.turn WHERE t.session=? AND m.seq>? AND (t.state='done' OR m.role='tool') ORDER BY m.seq",
        params![sid, cursor],
    )
}
#[cfg(test)]
pub(crate) fn seed(db: &Connection, sid: i64, exclude: &Value) -> Result<Vec<Value>> {
    let (_, _, scope) = crate::objectives::scope(db, sid, 0, exclude)?;
    seed_scoped(db, sid, &scope, crate::objectives::focus(db, sid)?.0)
}
pub(crate) fn seed_scoped(
    db: &Connection,
    sid: i64,
    exclude: &Value,
    goal: i64,
) -> Result<Vec<Value>> {
    let root: String = db.query_row("SELECT cwd FROM sessions WHERE id=?", [sid], |r| r.get(0))?;
    Ok(combine(
        history(db, sid, 0)?,
        materials(db, sid, &root, exclude, goal)?,
        exclude,
    ))
}
pub(crate) fn previous(db: &Connection, cursor: i64) -> Result<(Vec<String>, bool)> {
    if cursor == 0 {
        return Ok((vec![], false));
    }
    let old=db.query_row("SELECT selection,coalesce((SELECT excluded FROM history_scope WHERE turn=input_receipts.turn),excluded) FROM input_receipts WHERE turn=(SELECT turn FROM messages WHERE seq=?)",[cursor],|r|Ok((r.get::<_,Value>(0)?,r.get::<_,Value>(1)?))).optional()?;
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
    build(db, j, cursor, true)
}
fn build(
    db: &Connection,
    j: &crate::db::Job,
    cursor: i64,
    write: bool,
) -> Result<(Vec<Value>, bool, bool)> {
    let (goal, epoch, excluded_keys) =
        crate::objectives::scope(db, j.sid, j.id, &j.options["exclude"])?;
    let excludes = &excluded_keys;
    let mut items = if j.options["classify"] == true {
        vec![]
    } else {
        materials(db, j.sid, &j.cwd, excludes, goal)?
    };
    if j.options["classify"] != true && j.options["extract"] != true {
        items.extend(crate::resources::instructions(db, j)?);
    }
    let mut selected: BTreeSet<_> = items
        .iter()
        .filter(|m| !excluded(excludes, s(&m["key"])))
        .map(key)
        .collect();
    let mut pins = rows(
        db,
        "SELECT json_object('pin','pin:'||k.turn) FROM kept k JOIN turns t ON t.id=k.turn WHERE t.session=?",
        [j.sid],
    )?;
    pins.retain(|p| !excluded(excludes, &s(&p["pin"]).replacen("pin:", "t:", 1)));
    for pin in &pins {
        selected.insert(s(&pin["pin"]).to_owned());
    }
    if epoch > 0 || goal > 0 {
        selected.insert(format!("task:{goal}:{epoch}"));
    }
    let (old, limited) = previous(db, cursor)?;
    // Codex registers dynamic tools only on thread/start. An older binding
    // or a plain scratch chat may not have the checklist tool yet.
    let checklist = j.harness == "codex" && items.iter().any(|m| m["key"] == "tasks");
    const TASK_TOOL: &str = "tool:legato_tasks";
    let public =
        public(db, j.sid)? && j.options["classify"] != true && j.options["extract"] != true;
    let needs_registration = (checklist && !old.iter().any(|k| k == TASK_TOOL))
        || (public && !old.iter().any(|k| k == "tool:legato_mission"));
    if public {
        selected.insert("tool:legato_history".into());
        if j.options["mission"].is_null() {
            selected.insert("tool:legato_mission".into());
        }
    }

    if checklist {
        selected.insert(TASK_TOOL.into());
    }
    let newly_pinned = pins
        .iter()
        .any(|p| !old.iter().any(|key| key == s(&p["pin"])));
    // A resumed CLI thread cannot forget a revoked or temporarily excluded item.
    // Claude can retain the first turn's system permissions across SDK resume.
    // Rebuild from the same Legato transcript on changed tool boundaries.
    let previous_access = if cursor > 0 {
        db.query_row("SELECT coalesce(json_extract(o.settings,'$.access'),'read') FROM messages m LEFT JOIN run_options o ON o.turn=m.turn WHERE m.seq=?",[cursor],|r|r.get::<_,String>(0)).optional()?
    } else {
        None
    };
    let access = j.options["access"].as_str().unwrap_or("read");
    let changed = previous_access
        .is_some_and(|a| a != access && (j.harness == "claude" || a == "full" || access == "full"));
    let rebuild = cursor > 0
        && (changed
            || j.options["policy"]["continuous"] == true
            || needs_registration
            || limited
            || newly_pinned
            || !list(&j.options["exclude"]).is_empty()
            || selected
                .iter()
                .any(|k| k.starts_with("task:") && !old.contains(k))
            || old.iter().any(|k| !selected.contains(k)));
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
    let decisions: Vec<_> = items
        .iter()
        .filter(|v| v["role"] == "decision" && !excluded(excludes, s(&v["key"])))
        .filter_map(|v| v["rev"].as_i64())
        .collect();
    let extra = items
        .into_iter()
        .filter(|m| prior == 0 || !old.contains(&key(m)))
        .collect();
    let mut input = combine(regular, extra, excludes);
    if public {
        if let Some(m) = crate::objectives::material(db, j.sid, j.id, goal, excludes)? {
            input.push(m);
        }
        input.extend(crate::changes::handoff(db, j, excludes, write)?);
    }
    if let Some(details) = db
        .query_row(
            "SELECT data FROM events WHERE turn=? AND kind='released'",
            [j.id],
            |r| r.get::<_, Value>(0),
        )
        .optional()?
    {
        input.push(json!({"role":"tool","harness":"Legato","seq":0,"key":"queue-release","kept":true,"body":format!("队列由用户选择继续。前序工作未确认成功，缺少的测试结论不得视为通过。记录 {details}")}));
    }
    if j.options["mission"].is_number() {
        input.clear();
        selected.clear();
    }
    let model = s(&j.options["model"]);
    let reported:Option<usize>=db.query_row("SELECT json_extract(data,'$.window') FROM events e JOIN turns t ON e.turn=t.id LEFT JOIN run_options o ON o.turn=t.id WHERE t.session=? AND t.harness=? AND coalesce(json_extract(o.settings,'$.model'),'')=? AND e.kind='usage' AND json_extract(data,'$.window')>0 ORDER BY e.id DESC LIMIT 1",params![j.sid,j.harness,model],|r|r.get(0)).optional()?;
    let window = j.options["window"]
        .as_u64()
        .map(|n| n as usize)
        .or(reported)
        .filter(|n| (1024..=16_000_000).contains(n));
    let existing: usize = if prior > 0 {
        db.query_row("SELECT coalesce(json_extract(e.data,'$.used'),0) FROM messages m JOIN events e ON e.turn=m.turn WHERE m.seq=? AND e.kind='usage' ORDER BY e.id DESC LIMIT 1",[prior],|r|r.get(0)).optional()?.unwrap_or(0)
    } else {
        0
    };
    let budget = window.map(|w| {
        w.saturating_sub(
            existing
                + estimate(&j.prompt)
                + w / 12
                + 1024 * media_count(&input)
                + 1024 * list(&j.options["images"]).len(),
        )
    });
    let (sent, compressed) = crate::db::compact_for(input, budget);
    if write && let Some(room) = budget {
        ensure!(
            sent.iter()
                .map(|m| estimate(s(&m["body"])) + 8)
                .sum::<usize>()
                <= room
                && room > 0,
            "预计超出模型上下文容量，请换用更大模型或在检查器调整材料。固定原文未省略"
        );
    }
    if !write {
        return Ok((sent, rebuild, compressed));
    }
    crate::media::validate(
        db,
        &j.harness,
        &crate::media::all(&sent, &j.options["images"]),
    )?;
    let size: usize = sent.iter().map(|m| s(&m["body"]).len()).sum();
    ensure!(
        size + j.prompt.len() <= 4 * 1024 * 1024,
        "上下文超过 4 MiB，请从检查器减少材料后重试"
    );
    if public && j.options["mission"].is_null() {
        db.execute(
            "INSERT OR REPLACE INTO history_scope VALUES(?,?,?,?,?)",
            params![
                j.id,
                goal,
                epoch,
                json!(crate::spaces::roots(db, j.sid)?),
                json!(list(&j.options["exclude"]))
            ],
        )?;
    }
    db.execute(
        "INSERT OR REPLACE INTO input_receipts VALUES(?,?,?,?,?,?)",
        params![
            j.id,
            json!(selected),
            json!(&sent),
            json!(list(&j.options["exclude"])),
            compressed,
            prior > 0
        ],
    )?;
    db.execute("DELETE FROM mandate_inputs WHERE turn=?", [j.id])?;
    if public && j.options["mission"].is_null() {
        // Include decisions still present in a resumed native session.
        for decision in decisions {
            db.execute(
                "INSERT OR IGNORE INTO mandate_inputs VALUES(?,?)",
                params![decision, j.id],
            )?;
        }
    }
    Ok((sent, rebuild, compressed))
}
impl Store {
    pub fn receipt(&self, t: i64) -> Result<Value> {
        self.db.query_row("SELECT json_object('turn',t.id,'state',t.state,'target',t.harness,'prompt',t.prompt,'sent',json(i.sent),'excluded',json(i.excluded),'compressed',i.compressed,'resumed',i.resumed) FROM input_receipts i JOIN turns t ON i.turn=t.id WHERE i.turn=?",[t],|r|r.get(0)).context("该次派发没有可核对的输入快照")
    }
}

// A preview uses the same filters and compactor without writing an input receipt.
pub(crate) fn meter(store: &Store, v: &Value) -> Result<Value> {
    let db = &store.db;
    let sid = v["session"].as_i64().context("缺少会话")?;
    let cwd = if sid > 0 {
        ensure!(public(db, sid)?, "请选择主会话");
        db.query_row("SELECT cwd FROM sessions WHERE id=?", [sid], |r| {
            r.get::<_, String>(0)
        })?
    } else {
        s(&v["cwd"]).to_owned()
    };
    crate::objectives::check_focus(db, sid, v)?;
    let prompt = crate::citations::render(db, s(&v["prompt"]), &v["refs"])?;
    let (_, _, skip) = crate::objectives::scope(db, sid, 0, &v["exclude"])?;
    let input_tokens = estimate(&prompt);
    let mut result = vec![];
    for p in list(&v["targets"]).iter().take(4) {
        let h = s(&p["harness"]);
        let cursor = if v["multi"] == true || !crate::hub::native(h) {
            0
        } else {
            db.query_row(
                "SELECT cursor FROM bindings WHERE session=? AND harness=?",
                params![sid, h],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0)
        };
        let j = crate::db::Job {
            id: 0,
            sid,
            cwd: cwd.clone(),
            plan_mode: false,
            prompt: prompt.clone(),
            harness: h.into(),
            options: json!({"exclude":v["exclude"],"profile":p["profile"],"access":p["access"],"window":p["window"],"images":v["images"],"model":p["model"]}),
        };
        let (items, rebuild, compressed) = build(db, &j, cursor, false)?;
        let resume = cursor > 0 && !rebuild;
        // The binding follows the thread across model changes. A usage report
        // from another turn (including a failed turn) is not its baseline.
        let used = if resume {
            db.query_row("SELECT json_extract(e.data,'$.used') FROM messages m JOIN events e ON e.turn=m.turn WHERE m.seq=? AND e.kind='usage' ORDER BY e.id DESC LIMIT 1",[cursor],|r|r.get::<_,Option<u64>>(0)).optional()?.flatten()
        } else {
            None
        };
        let mut counts = [0usize; 4];
        if resume && used.is_none() {
            counts[0] = history(db, sid, 0)?
                .iter()
                .filter(|m| {
                    !excluded(&skip, s(&m["key"]))
                        && m["seq"].as_i64().unwrap_or_default() <= cursor
                })
                .map(|m| estimate(s(&m["body"])))
                .sum();
        }
        let records = items
            .iter()
            .filter(|m| m["seq"].as_i64().unwrap_or_default() > 0)
            .count();
        let mut until = 0;
        for item in &items {
            let role = s(&item["role"]);
            if role == "excerpt" {
                until = item["seq"].as_i64().unwrap_or(0);
            }
            let i = if standing(item)
                || matches!(role, "instruction" | "automation" | "workflow" | "profile")
            {
                1
            } else if role == "tool" {
                2
            } else {
                0
            };
            let body = s(&item["body"]);
            let split = body.find("\n\n[Legato 附件 · ").unwrap_or(body.len());
            counts[i] += estimate(&body[..split]);
            counts[3] += estimate(&body[split..]);
        }
        let shortened = if compressed {
            rows(db,"SELECT json_object('turn',t.id) FROM turns t JOIN messages m ON m.turn=t.id WHERE t.session=?1 AND m.seq>?2 AND m.seq<=?3 AND m.role='assistant' AND t.id NOT IN (SELECT turn FROM kept) ORDER BY t.id",params![sid,if rebuild{0}else{cursor},until])?.into_iter().filter(|r|!excluded(&skip,&format!("t:{}",r["turn"])) && !items.iter().any(|m|m["turn"]==r["turn"]&&m["role"]=="assistant")).map(|r|r["turn"].clone()).collect::<Vec<Value>>()
        } else {
            vec![]
        };
        result.push(json!({"counts":counts,"inputTokens":input_tokens,"compressed":compressed,"earlier":shortened,"resume":resume,"used":used,"records":records,"images":media_count(&items),"target":h}));
    }
    Ok(json!(result))
}
fn media_count(items: &[Value]) -> usize {
    items.iter().map(|v| list(&v["images"]).len()).sum()
}
// Deliberately labelled estimates, never used as an authorization or quota.
pub(crate) fn estimate(s: &str) -> usize {
    let non = s.chars().filter(|c| !c.is_ascii()).count();
    non + s.bytes().filter(u8::is_ascii).count().div_ceil(4)
}
