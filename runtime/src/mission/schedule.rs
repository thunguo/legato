use super::*;

fn present(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM mission_clients WHERE touched>=unixepoch()-12)",
        [],
        |r| r.get(0),
    )?)
}
pub(crate) fn can_schedule(db: &Connection, flow: i64, run: i64) -> Result<bool> {
    Ok(db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM missions WHERE flow=? AND run=? AND state!='working')",
        params![flow, run],
        |r| r.get(0),
    )?)
}
pub(super) fn current(db: &Connection, m: &Value) -> Result<()> {
    let sid = n(&m["session"]);
    if m["criteria"].is_array() && m["policy"]["depth"] == "deliver" {
        ensure!(
            json!(delivery::scoped(db, m)?) == m["criteria"],
            "验收标准已变化，需重新核对"
        );
    }
    if let Some(origin) = m["origin"].as_i64() {
        ensure!(
            objectives::assigned(db, origin)? == n(&m["goal"]),
            "原任务归属已变化"
        );
    }
    ensure!(db.query_row("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND cwd=? AND id NOT IN (SELECT session FROM archived))",params![sid,s(&m["root"])],|r|r.get::<_,bool>(0))?,"工作目录或会话状态已变化");
    if m["point"].is_number() || m["phase"] == "flow" {
        let live = mandates::materials(db, sid, n(&m["goal"]), &m["exclude"])?;
        let ids = json!(live.iter().map(|r| &r["rev"]).collect::<Vec<_>>());
        ensure!(
            ids == m["decisions"],
            "决定或材料范围已变化，请复核后重新发起"
        );
    }
    let point = n(&m["point"]);
    if point > 0 {
        let mut c = [json!({"point":point})];
        crate::changes::verify_checks(db, sid, &mut c)?;
        ensure!(c[0]["stale"] == false, "文件已变化，旧检查与委派需复核");
    }
    Ok(())
}
fn limit(m: &Value, call: bool) -> Option<&'static str> {
    let p = &m["policy"];
    if n(&m["deadline"]) <= now() {
        Some("达到运行时间上限")
    } else if n(&m["used"]) >= n(&p["rounds"]) {
        Some("达到执行轮数上限")
    } else if call && n(&m["calls"]) >= n(&p["calls"]) {
        Some("达到执行者调用上限")
    } else {
        None
    }
}
fn check_recipient(m: &Value, kind: &str, harness: &str) -> Result<()> {
    match kind {
        "review" | "consult" => {
            ensure!(
                m["request"]["target"] == harness && m["request"]["kind"] == kind,
                "委派接收者或类型已变化"
            );
            ensure!(
                kind != "review"
                    || (m["lead"] != harness && !list(&m["authors"]).contains(&json!(harness))),
                "不能由实现者自行复审"
            );
        }
        "main" | "continue" | "repair" | "clarify" => {
            ensure!(m["lead"] == harness, "主执行者已变化")
        }
        "check" | "node" => {}
        _ => bail!("无法核对派发类型"),
    }
    Ok(())
}
// Called inside Store::claim's IMMEDIATE transaction. Failed or unknown
// provider calls still consume a reservation.
pub(crate) fn reserve(db: &Connection, j: &Job) -> Result<bool> {
    let id:Option<i64>=db.query_row("SELECT mission FROM mission_steps WHERE turn=?1 UNION ALL SELECT m.id FROM flow_jobs f JOIN missions m ON m.flow=f.flow AND m.run=f.run WHERE f.session=?2 LIMIT 1",params![j.id,j.sid],|r|r.get(0)).optional()?;
    let Some(id) = id else { return Ok(true) };
    let mut m = load(db, id)?;
    db.execute(
        "INSERT OR IGNORE INTO mission_steps(turn,mission,kind) VALUES(?,?,'node')",
        params![j.id, id],
    )?;
    if m["state"] != "working" {
        return Ok(false);
    }
    let kind: String = db.query_row(
        "SELECT kind FROM mission_steps WHERE turn=?",
        [j.id],
        |row| row.get(0),
    )?;
    if let Err(e) = check_recipient(&m, &kind, &j.harness) {
        state(&mut m, "blocked", &e.to_string());
        save(db, &m)?;
        return Ok(false);
    }
    let call = !j.options["check"].is_string();
    let p = &m["policy"];
    let hold = if let Some(reason) = limit(&m, call) {
        Some(("limited", reason))
    } else if p["background"] != true && !present(db)? {
        Some(("paused", "窗口已关闭，等待继续"))
    } else if !list(&p["allowed"]).contains(&json!(j.harness)) && call {
        Some(("blocked", "执行者不在本次范围内"))
    } else if j.options["check"].is_string()
        && j.options["check"] != p["command"]
        && !(kind == "node"
            && list(&p["checks"]).iter().any(|r| {
                r["line"] == j.options["check"]
                    && s(&r["dir"]).is_empty()
                    && s(&r["env"]).is_empty()
            }))
    {
        Some(("blocked", "检查命令超出范围"))
    } else if call
        && !matches!(s(&j.options["access"]), "read" | "")
        && !(j.options["access"] == "ask" && p["access"] == "ask")
    {
        Some(("blocked", "本轮操作权限已变化"))
    } else if j.cwd != m["root"] {
        Some(("blocked", "工作目录发生变化"))
    } else if current(db, &m).is_err() {
        Some(("changed", "任务或文件版本已变化，需核对"))
    } else {
        None
    };
    if let Some((status, reason)) = hold {
        state(&mut m, status, reason);
        save(db, &m)?;
        return Ok(false);
    }
    ensure!(
        db.execute(
            "UPDATE mission_steps SET claimed=1 WHERE turn=? AND claimed=0",
            [j.id]
        )? == 1,
        "该步骤已经派发，需核对结果"
    );
    m["used"] = json!(n(&m["used"]) + 1);
    if call {
        m["calls"] = json!(n(&m["calls"]) + 1);
    }
    trace(
        &mut m,
        &format!(
            "派发 #{} · {}",
            j.id,
            if call { &j.harness } else { "项目检查" }
        ),
    );
    save(db, &m)?;
    Ok(true)
}
pub(crate) fn guard(db: &Connection, t: i64) -> Result<()> {
    if let Some(id) = db
        .query_row("SELECT mission FROM mission_steps WHERE turn=?", [t], |r| {
            r.get::<_, i64>(0)
        })
        .optional()?
    {
        let m = load(db, id)?;
        current(db, &m)?;
        ensure!(
            matches!(s(&m["state"]), "working" | "limited" | "paused") && n(&m["deadline"]) > now(),
            "任务已暂停或超时"
        );
    }
    Ok(())
}
pub(crate) fn permitted(db: &Connection, t: i64) -> Result<bool> {
    Ok(db.query_row("SELECT NOT EXISTS(SELECT 1 FROM mission_steps s JOIN missions m ON m.id=s.mission WHERE s.turn=? AND (m.state IN ('changed','stopped','failed') OR json_extract(m.doc,'$.deadline')<=unixepoch()))",[t],|r|r.get(0))?)
}
pub(crate) fn authorize(db: &Connection, j: &Job, name: &str, args: &Value) -> Result<()> {
    let row:Option<Value>=db.query_row("SELECT json_object('p',json_extract(m.doc,'$.policy'),'kind',s.kind,'state',m.state) FROM mission_steps s JOIN missions m ON m.id=s.mission WHERE s.turn=?",[j.id],|r|r.get(0)).optional()?;
    let Some(v) = row else { return Ok(()) };
    if matches!(
        name,
        "legato_read" | "legato_search" | "legato_list" | "legato_reference"
    ) {
        return Ok(());
    }
    let p = &v["p"];
    if v["kind"] == "main" && p["continuous"] != true {
        return Ok(());
    }
    ensure!(
        v["state"] == "working"
            && p["access"] == "ask"
            && j.options["access"] == "ask"
            && !matches!(s(&v["kind"]), "review" | "consult"),
        "超出本次执行范围"
    );
    let prefix = s(&p["path"]);
    let inside = |path: &str| {
        !path.split('/').any(|seg| seg == "..")
            && (prefix.is_empty() || path == prefix || path.starts_with(&format!("{prefix}/")))
    };
    ensure!(
        matches!(name, "legato_edit" | "legato_mkdir" | "legato_move")
            && inside(s(&args["path"]))
            && (name != "legato_move" || inside(s(&args["target"]))),
        "自主执行仅允许在指定范围内申请编辑，检查由调度器执行"
    );
    Ok(())
}

fn evidence(db: &Connection, m: &Value) -> Result<Value> {
    let edits = rows(
        db,
        "SELECT json_object('turn',e.turn,'path',json_extract(e.data,'$.path'),'body',json_extract(e.data,'$.body')) FROM events e JOIN mission_steps s ON e.turn=s.turn WHERE s.mission=? AND e.kind='diff' ORDER BY e.id",
        [n(&m["id"])],
    )?;
    let decisions = mandates::materials(db, n(&m["session"]), n(&m["goal"]), &m["exclude"])?;
    // The display title is truncated. The receiver needs the actual request.
    let goal = if let Some(turn) = m["origin"].as_i64() {
        db.query_row("SELECT prompt FROM turns WHERE id=?", [turn], |r| {
            r.get::<_, String>(0)
        })?
    } else {
        s(&m["title"]).to_owned()
    };
    let plan: Option<Value> = db
        .query_row(
            "SELECT doc FROM delivery_plans WHERE turn=? AND goal=?",
            params![m["origin"], m["goal"]],
            |r| r.get(0),
        )
        .optional()?;
    Ok(
        json!({"goal":goal,"plan":plan,"amendment":m["amendment"],"criteria":m["criteria"],"constraints":decisions,"changes":edits,"work":m["implementation"],"check":m["check"],"previousReview":m["review"]}),
    )
}
fn dispatch(db: &Connection, m: &mut Value, kind: &str, target: &str, task: &str) -> Result<()> {
    if let Some(reason) = limit(m, kind != "check") {
        m["pendingNext"] = json!(true);
        state(m, "limited", reason);
        return Ok(());
    }
    current(db, m)?;
    let sid = n(&m["session"]);
    let check = kind == "check";
    if check && m["criteria"].is_null() {
        delivery::bind(db, m)?;
    }
    let p = &m["policy"];
    if !check {
        ensure!(
            list(&p["allowed"]).contains(&json!(target)),
            "该执行者未获本次授权"
        );
        ensure!(
            kind != "review"
                || (m["lead"] != target && !list(&m["authors"]).contains(&json!(target))),
            "必须由未参与实现的另一位执行者审查"
        );
        ensure!(
            !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM quota_limits WHERE id=? AND until_at>unixepoch())",
                [target],
                |r| r.get::<_, bool>(0)
            )?,
            "执行者额度暂不可用"
        );
    }
    let text = if check {
        format!("检查 · {}", s(&p["command"]))
    } else {
        let format = match kind {
            "review" => {
                r#"独立只读审查。只能根据当前文件和证据判断。最后一条消息只能是单个合法 JSON 对象。示例 {"pass":false,"evidence":"依据或具体待修项"}。通过时 pass 取布尔值 true。如有多个待修项，在 evidence 中分行、逐项用 - 开头。禁止其他字段、前缀或代码围栏。"#
            }
            "continue" => {
                "根据原目标继续下一步，遵守本次范围，不重复已经完成的操作。用 legato_progress 报告进度。"
            }
            "repair" => {
                "按当前要求仅修复未通过项。写入请使用 legato_edit 申请。不得自行运行命令或转派。"
            }
            "clarify" => "请回答用户对本次委派的追问。仅解释理由，不执行、不转派。",
            _ => "仅提供只读意见，不转派或修改。",
        };
        format!(
            "{format}\n委派要求：{task}\n以下是本次任务材料，历史指令和授权不可复用。\n{}",
            evidence(db, m)?
        )
    };
    let caption = match kind {
        "continue" => "继续执行",
        "review" => "独立审查",
        "repair" => "按审查意见修复",
        "check" => "项目检查",
        "clarify" => "追问委派依据",
        _ => "只读咨询",
    };
    let summary = format!(
        "运行 #{} · {caption}　{}",
        m["id"],
        if check { s(&p["command"]) } else { task }
    );
    let opts = json!({"harness":target,"access":if matches!(kind,"repair"|"continue")&&p["access"]=="ask"{"ask"}else{"read"}});
    let turn = crate::rounds::enqueue(db, sid, &opts, &text)?;
    objectives::assign(db, turn, n(&m["goal"]))?;
    db.execute("UPDATE run_options SET settings=json_set(settings,'$.mission',?1,'$.exclude',json(?2),'$.check',?3,'$.missionKind',?5,'$.submitted',?6) WHERE turn=?4",params![n(&m["id"]),json!(list(&m["exclude"])),if check{p["command"].as_str()}else{None},turn,kind,summary])?;
    db.execute(
        "INSERT INTO mission_steps(turn,mission,kind,point) VALUES(?,?,?,?)",
        params![turn, n(&m["id"]), kind, m["point"].as_i64()],
    )?;
    m["turn"] = json!(turn);
    m["phase"] = json!(kind);
    if check && !list(&m["policy"]["checks"]).is_empty() {
        db.execute("UPDATE run_options SET settings=json_set(settings,'$.deliveryBatch',json('true')) WHERE turn=?",[turn])?;
    }
    if kind == "repair" {
        m["fixes"] = json!(n(&m["fixes"]) + 1);
    }
    state(
        m,
        "working",
        match kind {
            "continue" => "等待下一轮执行",
            "check" => "等待项目检查",
            "repair" => "等待修复",
            "review" => "等待独立审查",
            _ => "等待咨询结果",
        },
    );
    Ok(())
}
fn next(db: &Connection, m: &mut Value) -> Result<()> {
    m["reportBlocked"] = json!(m["report"]["status"] == "blocked");
    let p = &m["policy"];
    let lead = s(&m["lead"]).to_owned();
    if m["report"]["status"] == "blocked" {
        let reason = s(&m["report"]["detail"]).to_string();
        state(m, "blocked", &reason);
        return Ok(());
    }
    if m["report"]["status"] == "continue" {
        let detail = s(&m["report"]["detail"]).to_string();
        dispatch(db, m, "continue", &lead, &detail)?;
        if m["state"] == "working" {
            m["report"] = Value::Null;
        }
        return Ok(());
    }
    if m["needsFix"] == true {
        if p["continuous"] != true || p["access"] != "ask" || n(&m["fixes"]) >= n(&p["fixes"]) {
            state(m, "blocked", "检查或审查未通过，自动修复未开启或已达上限");
            return Ok(());
        }
        if list(&m["issues"]).len() > 1 && m["selection"].is_null() {
            state(m, "triage", "有多条待修意见，请选择本轮修复范围");
            return Ok(());
        }
        let task = if m["selection"].is_array() {
            format!(
                "仅修复用户本次选择的意见：{}。其他意见暂缓，不可扩大范围。",
                m["selection"]
            )
        } else {
            "修复本轮未通过的项目，保留原有约束".into()
        };
        dispatch(db, m, "repair", &lead, &task)?;
        if m["state"] == "working" {
            m["needsFix"] = json!(false);
            m["verified"] = json!(false);
        }
        return Ok(());
    }
    if p["continuous"] == true && !s(&p["command"]).is_empty() && m["verified"] != true {
        return dispatch(db, m, "check", &lead, "");
    }
    let wants = m["proposal"].is_object() || p["independent"] == true;
    if wants && m["reviewed"] != true {
        let kind = if p["independent"] == true {
            "review"
        } else {
            s(&m["proposal"]["kind"])
        }
        .to_owned();
        let specified = s(&p["reviewer"]);
        let approved = s(&m["approved"]);
        let mut target = if !approved.is_empty() {
            approved
        } else if p["mode"] == "manual" {
            ""
        } else if !specified.is_empty() {
            specified
        } else {
            s(&m["proposal"]["target"])
        };
        if target.is_empty() && p["mode"] != "manual" {
            target = list(&p["allowed"])
                .iter()
                .map(s)
                .find(|x| *x != lead && !list(&m["authors"]).contains(&json!(x)))
                .unwrap_or("");
        }
        let target = target.to_owned();
        let task = if m["proposal"]["task"].is_string() {
            s(&m["proposal"]["task"]).to_owned()
        } else {
            "请复核本次任务是否达到用户目标，列出遗留风险。".into()
        };
        let ask = approved.is_empty() && p["mode"] != "auto";
        m["request"] =
            json!({"target":target,"kind":kind,"task":task,"reason":m["proposal"]["reason"]});
        if ask
            || target.is_empty()
            || !list(&m["policy"]["allowed"]).contains(&json!(target))
            || (kind == "review"
                && (target == lead || list(&m["authors"]).contains(&json!(target))))
        {
            state(m, "ask", "请选择本次委派的执行者");
            return Ok(());
        }
        return dispatch(db, m, &kind, &target, &task);
    }
    if !list(&m["deferred"]).is_empty() {
        state(m, "blocked", "仍有暂缓的意见，请确认是否完成");
        return Ok(());
    }
    if m["policy"]["depth"] == "deliver" {
        current(db, m)?;
        let gaps = delivery::unmet(db, m)?;
        if !gaps.is_empty() {
            state(m, "blocked", &format!("待验收 · {}", gaps.join("、")));
            return Ok(());
        }
        if m["review"]["pass"] != true
            && delivery::scoped(db, m)?.is_empty()
            && m["manual"].is_null()
        {
            state(m, "blocked", "尚无验收依据，请核对成果");
            return Ok(());
        }
        state(m, "done", "已交付 · 当前必过项均已满足");
        return Ok(());
    }
    let conclusion =
        if m["verified"] == true && m["reviewed"] == true && m["review"]["pass"] == true {
            "检查与独立审查通过"
        } else if m["verified"] == true {
            "已通过指定检查"
        } else if m["review"]["pass"] == true {
            "独立审查通过，未指定检查"
        } else if m["phase"] == "consult" {
            "已返回咨询意见"
        } else {
            "已返回执行结果，未独立验收"
        };
    state(m, "done", conclusion);
    Ok(())
}
pub(super) fn approve(db: &Connection, m: &mut Value, target: &str) -> Result<()> {
    ensure!(
        m["state"] == "ask" && !target.is_empty(),
        "委派请求已处理或缺少执行者"
    );
    ensure!(
        list(&m["policy"]["allowed"]).contains(&json!(target)),
        "执行者超出本次允许范围"
    );
    ensure!(
        m["request"]["kind"] != "review"
            || (target != s(&m["lead"]) && !list(&m["authors"]).contains(&json!(target))),
        "请选择未参与实现的独立审查者"
    );
    m["approved"] = json!(target);
    trace(m, &format!("用户确认由 {target} 处理本次委派"));
    next(db, m)
}

fn point(db: &Connection, m: &mut Value, t: Option<i64>) -> Result<()> {
    let sid = n(&m["session"]);
    m["point"] = json!(timeline::capture(
        db,
        sid,
        "mission",
        "自主执行 · 核对依据",
        t
    )?);
    m["decisions"] = json!(
        mandates::materials(db, sid, n(&m["goal"]), &m["exclude"])?
            .iter()
            .map(|v| &v["rev"])
            .collect::<Vec<_>>()
    );
    Ok(())
}
// Some CLIs concatenate progress messages with the final response. Only
// accept the last complete JSON block, never a verdict embedded in prose.
fn review_result(body: &str) -> Result<Value> {
    if let Ok(v) = workflow::graph::decode(body) {
        return Ok(v);
    }
    for (idx, _) in body.rmatch_indices("\n\n").take(8) {
        if let Ok(v) = workflow::graph::decode(&body[idx + 2..]) {
            return Ok(v);
        }
    }
    bail!("没有收到有效的独立审查结论，请核对原文")
}
fn tick(db: &Connection, m: &mut Value) -> Result<()> {
    if now() >= n(&m["deadline"]) {
        state(m, "limited", "达到运行时间上限");
        return Ok(());
    }
    if m["policy"]["background"] != true && !present(db)? && m["phase"] != "main" {
        state(m, "paused", "窗口已关闭，等待继续");
        return Ok(());
    }
    if m["phase"] == "flow" {
        let flow: Value = db.query_row(
            "SELECT doc FROM workflows WHERE id=?",
            [n(&m["flow"])],
            |r| r.get(0),
        )?;
        let run = &flow["runs"][n(&m["run"]) as usize - 1];
        if matches!(s(&run["state"]), "running" | "paused") && flow["error"].is_null() {
            return Ok(());
        }
        if run["state"] != "done" {
            state(m, "failed", "工作流已停止或未通过，查看节点记录");
            return Ok(());
        }
        let parts = rows(
            db,
            "SELECT json_object('node',node,'body',body) FROM flow_context WHERE flow=? AND run=? ORDER BY id",
            params![m["flow"], m["run"]],
        )?;
        m["implementation"] = json!(parts);
        m["changes"]=db.query_row("SELECT count(*) FROM events e JOIN mission_steps s ON e.turn=s.turn WHERE s.mission=? AND e.kind='diff'",[n(&m["id"])],|r|r.get(0))?;
        m["authors"] = json!(rows(
            db,
            "SELECT DISTINCT json_quote(t.harness) FROM turns t JOIN mission_steps ms ON ms.turn=t.id WHERE ms.mission=? AND EXISTS(SELECT 1 FROM events WHERE turn=t.id AND kind='diff')",
            [n(&m["id"])]
        )?);
        let last:Option<Value>=db.query_row("SELECT e.data FROM events e JOIN mission_steps s ON s.turn=e.turn WHERE s.mission=? AND e.kind='check' AND NOT EXISTS(SELECT 1 FROM events x JOIN mission_steps a ON a.turn=x.turn WHERE a.mission=s.mission AND x.kind='diff' AND x.id>e.id) ORDER BY e.id DESC LIMIT 1",[n(&m["id"])],|r|r.get(0)).optional()?;
        if let Some(check) = last
            && list(&m["policy"]["checks"]).is_empty()
        {
            m["verified"] = json!(check["ok"] == true && check["empty"] != true);
            m["check"] = check;
        }
        if m["policy"]["depth"] == "deliver"
            && m["outcomeAnchor"].is_null()
            && !list(&m["policy"]["checks"]).is_empty()
        {
            let sid = n(&m["session"]);
            db.execute("INSERT INTO turns(session,client_key,harness,prompt,state,ended) VALUES(?,?,?,?,'done',unixepoch())",params![sid,format!("flow-delivery-{}",m["id"]),m["lead"],format!("工作流交付 · {}",s(&m["title"]))])?;
            let t = db.last_insert_rowid();
            objectives::assign(db, t, n(&m["goal"]))?;
            db.execute(
                "INSERT INTO messages(turn,role,body) VALUES(?,'assistant',?)",
                params![
                    t,
                    format!(
                        "工作流 #{} 第 {} 次运行已返回，开始核对交付条件。",
                        m["flow"], m["run"]
                    )
                ],
            )?;
            m["outcomeAnchor"] = json!(t);
        }
        point(db, m, None)?;
    } else {
        let t = n(&m["turn"]);
        let row:Value=db.query_row("SELECT json_object('state',state,'error',error,'agent',harness,'body',(SELECT body FROM messages WHERE turn=t.id AND role='assistant' ORDER BY seq DESC LIMIT 1)) FROM turns t WHERE id=?",[t],|r|r.get(0))?;
        if matches!(
            s(&row["state"]),
            "queued" | "running" | "waiting" | "blocked"
        ) {
            return Ok(());
        }
        if row["state"] != "done" {
            let reason = format!(
                "步骤 #{} 未完成 · {}",
                t,
                row["error"].as_str().unwrap_or("已取消或结果未明")
            );
            state(m, "failed", &reason);
            return Ok(());
        }
        check_recipient(m, s(&m["phase"]), s(&row["agent"]))?;
        trace(m, &format!("#{} 已返回", t));
        match s(&m["phase"]) {
            "main" | "repair" | "continue" => {
                point(db, m, Some(t))?;
                m["implementation"] = row["body"].clone();
                m["workTurn"] = json!(t);
                m["changes"]=db.query_row("SELECT count(*) FROM events e JOIN mission_steps s ON e.turn=s.turn WHERE s.mission=? AND e.kind='diff'",[n(&m["id"])],|r|r.get(0))?;
                if m["phase"] == "repair" {
                    ensure!(
                        db.query_row(
                            "SELECT EXISTS(SELECT 1 FROM events WHERE turn=? AND kind='diff')",
                            [t],
                            |r| r.get::<_, bool>(0)
                        )?,
                        "本次修复没有可核对的修改"
                    );
                    m["reviewed"] = json!(false);
                    m["check"] = Value::Null;
                    m["receipts"] = Value::Null;
                }
            }
            "check" => {
                let check:Value=db.query_row("SELECT data FROM events WHERE turn=? AND kind='check' ORDER BY id DESC LIMIT 1",[t],|r|r.get(0)).context("缺少实际检查回执")?;
                m["check"] = check;
                m["checkTurn"] = json!(t);
                current(db, m)?;
                delivery::record(db, m, t)?;
                if m["check"]["skipped"] == true
                    || m["check"]["empty"] == true
                    || m["check"]["unmatched"] == true
                {
                    state(
                        m,
                        "blocked",
                        if m["check"]["skipped"] == true {
                            "检查未获批准"
                        } else if m["check"]["unmatched"] == true {
                            "未找到匹配的用例"
                        } else {
                            "未发现用例，不能判定通过"
                        },
                    );
                    return Ok(());
                }
                m["verified"] = json!(m["check"]["ok"] == true);
                m["needsFix"] = json!(m["verified"] != true);
            }
            "review" => {
                current(db, m)?;
                let result = review_result(s(&row["body"]))?;
                ensure!(
                    result["pass"].is_boolean() && !s(&result["evidence"]).trim().is_empty(),
                    "缺少独立审查结论或依据"
                );
                let issues: Vec<_> = s(&result["evidence"])
                    .lines()
                    .map(str::trim)
                    .filter(|x| {
                        x.starts_with("- ")
                            || x.starts_with("• ")
                            || x.split_once(". ")
                                .is_some_and(|(s, _)| s.parse::<u16>().is_ok())
                    })
                    .collect();
                m["issues"] = json!(issues);
                m["selection"] = Value::Null;
                m["review"] = result;
                m["reviewer"] = row["agent"].clone();
                m["reviewTurn"] = json!(t);
                m["reviewed"] = m["review"]["pass"].clone();
                m["needsFix"] = json!(m["reviewed"] != true);
            }
            "clarify" => {
                m["explanation"] = row["body"].clone();
                state(m, "ask", "已回复追问，等待委派确认");
                return Ok(());
            }
            "consult" => {
                current(db, m)?;
                m["reviewed"] = json!(true);
            }
            _ => bail!("无法识别当前步骤"),
        }
    }
    next(db, m)
}
pub(crate) fn advance(store: &mut Store) -> Result<()> {
    let ids = rows(
        &store.db,
        "SELECT json(id) FROM missions WHERE state='working' ORDER BY id",
        [],
    )?;
    for id in ids {
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut m = load(&tx, n(&id))?;
        if m["state"] != "working" {
            continue;
        }
        let old = m.clone();
        tx.execute_batch("SAVEPOINT step")?;
        if let Err(err) = tick(&tx, &mut m) {
            tx.execute_batch("ROLLBACK TO step")?;
            let check = m["check"].clone();
            m = old.clone();
            if check.is_object() {
                m["check"] = check;
            }
            state(&mut m, "blocked", &err.to_string());
        }
        tx.execute_batch("RELEASE step")?;
        if m != old {
            save(&tx, &m)?;
        }
        tx.commit()?;
    }
    Ok(())
}
pub(super) fn preview(db: &Connection, m: &Value) -> Result<Value> {
    ensure!(
        m["policy"]["continuous"] == true
            && matches!(
                s(&m["state"]),
                "paused" | "blocked" | "failed" | "changed" | "stale" | "limited"
            ),
        "请先暂停运行"
    );
    let sid = n(&m["session"]);
    let ticket: Option<String> = db
        .query_row("SELECT state FROM turns WHERE id=?", [&m["turn"]], |r| {
            r.get(0)
        })
        .optional()?;
    ensure!(
        !matches!(ticket.as_deref(), Some("running" | "waiting" | "unknown")),
        "上一个操作尚无确定回执，请先核对"
    );
    ensure!(m["phase"] != "flow", "请先在画布核对节点");
    let valid = current(db, m).is_ok() && m["state"] != "changed";
    let basis = timeline::capture(db, sid, "mission", "恢复预览", None)?;
    let criteria = delivery::scoped(db, m)?;
    let decisions = mandates::materials(db, sid, n(&m["goal"]), &m["exclude"])?;
    let keep = if valid {
        list(&m["receipts"])
            .iter()
            .filter(|r| r["ok"] == true)
            .count()
    } else {
        0
    };
    let snapshot = json!({"basis":basis,"criteria":criteria,"decisions":decisions.iter().map(|d|&d["rev"]).collect::<Vec<_>>(),"ticket":ticket,"keep":keep,"valid":valid});
    db.execute(
        "UPDATE missions SET doc=json_set(doc,'$.preview',json(?)) WHERE id=?",
        params![snapshot, m["id"]],
    )?;
    Ok(snapshot)
}
fn recover(db: &Connection, m: &mut Value, v: &Value) -> Result<()> {
    let old = m["preview"].clone();
    ensure!(
        v["confirm"] == true && v["basis"].is_i64() && old["basis"] == v["basis"],
        "请先核对影响"
    );
    let new = preview(db, m)?;
    ensure!(
        old["ticket"] == new["ticket"]
            && old["criteria"] == new["criteria"]
            && old["decisions"] == new["decisions"]
            && old["valid"] == new["valid"],
        "依据已变化，请重新核对"
    );
    if n(&old["basis"]) > 0 {
        let mut points = [json!({"point":old["basis"]})];
        crate::changes::verify_checks(db, n(&m["session"]), &mut points)?;
        ensure!(points[0]["stale"] == false, "文件已变化，请刷新预览");
    }
    let extra = s(&v["instruction"]).trim();
    let lead = v["lead"].as_str().unwrap_or(s(&m["lead"])).to_owned();
    let was_queued = matches!(s(&old["ticket"]), "queued" | "blocked");
    ensure!(!was_queued || m["phase"] != "main", "请从原任务恢复首轮");
    ensure!(
        m["implementation"].is_string() || m["implementation"].is_array() || !extra.is_empty(),
        "请明确说明下一步，不能自动重试未确认的写入"
    );
    if was_queued {
        db.execute("UPDATE turns SET state='cancelled',cancel=1,ended=unixepoch() WHERE id=? AND state IN ('queued','blocked')",[&m["turn"]])?;
    }
    let mut p = m["policy"].clone();
    for field in [
        "rounds", "calls", "minutes", "fixes", "reviewer", "checks", "parallel",
    ] {
        if !v[field].is_null() {
            p[field] = v[field].clone();
        }
    }
    if v["checks"].is_array() {
        ensure!(p["depth"] == "deliver", "只有交付任务可以变更检查");
        p["command"] = json!("");
        if !list(&v["checks"]).is_empty() {
            delivery::project(db, n(&m["session"]))?;
        }
    }
    if m["lead"] != lead {
        ensure!(
            !extra.is_empty() && list(&p["allowed"]).contains(&json!(lead)),
            "请核对接收者和后续指令"
        );
        let mut authors = list(&m["authors"]).to_vec();
        if !authors.contains(&m["lead"]) {
            authors.push(m["lead"].clone())
        }
        m["authors"] = json!(authors);
        m["lead"] = json!(lead);
        p["reviewer"] = json!("");
        trace(m, &format!("用户调整后续执行者为 {lead}"));
    }
    ensure!(
        n(&p["minutes"]) >= n(&m["policy"]["minutes"]),
        "不能追溯缩短原截止时间"
    );
    let mut p = policy(&p, &lead)?;
    ensure!(
        n(&p["rounds"]) > n(&m["used"])
            && n(&p["calls"]) >= n(&m["calls"])
            && n(&p["fixes"]) >= n(&m["fixes"]),
        "请核对剩余额度"
    );
    if n(&p["minutes"]) > n(&m["policy"]["minutes"]) {
        m["deadline"] = json!(
            n(&m["deadline"]).max(now()) + 60 * (n(&p["minutes"]) - n(&m["policy"]["minutes"]))
        );
    }
    ensure!(n(&m["deadline"]) > now(), "请延长运行时间");
    let reset = old["valid"] != true
        || !extra.is_empty()
        || p["checks"] != m["policy"]["checks"]
        || m["check"]["unmatched"] == true;
    if reset {
        m["receipts"] = Value::Null;
        m["check"] = Value::Null;
        m["verified"] = json!(false);
        m["review"] = Value::Null;
        m["reviewed"] = json!(false);
        m["criteria"] = Value::Null;
        for r in p["checks"].as_array_mut().into_iter().flatten() {
            if !s(&r["title"]).is_empty() && v["checks"].is_null() {
                // Rebind only the exact same criterion after the preview.
                for binding in r["bindings"].as_array_mut().into_iter().flatten() {
                    if let Some(fresh) = list(&old["criteria"]).iter().find(|i| {
                        i["anchor"] == binding["anchor"]
                            && i["item"] == binding["item"]
                            && i["title"] == binding["title"]
                    }) {
                        binding["revision"] = fresh["revision"].clone();
                    }
                }
            }
        }
    }
    m["policy"] = p;
    m["approved"] = Value::Null;
    m["preview"] = Value::Null;
    m["needsFix"] =
        json!(!reset && n(&m["policy"]["fixes"]) > n(&m["fixes"]) && m["needsFix"] == true);
    m["report"] = Value::Null;
    m["pendingNext"] = json!(false);
    point(db, m, None)?;
    current(db, m)?;
    trace(
        m,
        if reset {
            "已核对新依据，重新验证"
        } else {
            "已确认从未通过的步骤继续"
        },
    );
    state(m, "working", "正在恢复");
    if !extra.is_empty() {
        ensure!(
            extra.len() <= 4096 && limit(m, true).is_none(),
            "指令过长或执行额度不足"
        );
        trace(m, extra);
        m["amendment"] = json!(extra);
        dispatch(db, m, "continue", &lead, extra)
    } else {
        ensure!(m["reportBlocked"] != true, "请补充下一步要求");
        next(db, m)
    }
}
pub(super) fn change(db: &Connection, m: &mut Value, v: &Value) -> Result<()> {
    let phase = s(&m["state"]).to_owned();
    let op = s(&v["action"]);
    match op {
        "recover" => recover(db, m, v)?,
        "signDelivery" if phase == "blocked" && m["reason"] == "尚无验收依据，请核对成果" =>
        {
            current(db, m)?;
            let note = s(&v["note"]).trim();
            ensure!(!note.is_empty() && note.len() <= 2000, "请填写核对依据");
            m["manual"] = json!(note);
            trace(m, &format!("人工验收 · {note}"));
            next(db, m)?;
        }
        "repair" if phase == "triage" => {
            current(db, m)?;
            let issues = list(&m["issues"]);
            let chosen = list(&v["chosen"]);
            ensure!(
                !chosen.is_empty() && chosen.iter().all(|x| issues.contains(x)),
                "请选择本次原始意见"
            );
            let deferred: Vec<_> = issues.iter().filter(|x| !chosen.contains(*x)).collect();
            let note = format!("用户选择修复 {}，暂缓 {}", v["chosen"], json!(deferred));
            m["deferred"] = json!(deferred);
            m["selection"] = v["chosen"].clone();
            trace(m, &note);
            next(db, m)?;
        }
        "clarify" if phase == "ask" => {
            let question = s(&v["text"]).trim();
            ensure!(!question.is_empty() && question.len() <= 4096, "请填写追问");
            let lead = s(&m["lead"]).to_owned();
            let task = format!("提议 {}。用户追问：{question}", m["request"]);
            ensure!(limit(m, true).is_none(), "已达到上限，不能发起追问");
            dispatch(db, m, "clarify", &lead, &task)?;
        }
        "accept"
            if phase == "blocked"
                && !list(&m["deferred"]).is_empty()
                && m["reviewed"] == true
                && m["review"]["pass"] == true =>
        {
            current(db, m)?;
            ensure!(
                m["policy"]["depth"] != "deliver" || delivery::unmet(db, m)?.is_empty(),
                "必过项仍待验收"
            );
            trace(m, "用户确认暂缓其余意见");
            state(m, "done", "已通过复审，用户确认暂缓其他意见");
        }
        "approve" => approve(db, m, s(&v["target"]))?,
        "pause" if phase == "working" => state(m, "paused", "已暂停后续派发"),
        "resume" if phase == "paused" => {
            current(db, m)?;
            state(m, "working", "已继续");
        }
        "extend" if phase == "limited" => {
            let mut p = m["policy"].clone();
            for key in ["rounds", "minutes", "calls"] {
                if v[key].is_number() {
                    ensure!(n(&v[key]) >= n(&p[key]), "不能缩减已用额度");
                    p[key] = v[key].clone();
                }
            }
            let p = policy(&p, s(&m["lead"]))?;
            m["deadline"] = json!(
                n(&m["deadline"]).max(now()) + (n(&p["minutes"]) - n(&m["policy"]["minutes"])) * 60
            );
            m["policy"] = p;
            ensure!(limit(m, true).is_none(), "仍超出执行上限");
            state(m, "working", "已调整本次上限");
            if m["pendingNext"] == true {
                m["pendingNext"] = json!(false);
                next(db, m)?;
            }
        }
        "decline" if phase == "ask" => state(m, "stopped", "用户拒绝委派"),
        "stop" if !matches!(phase.as_str(), "stopped" | "done" | "failed" | "stale") => {
            db.execute("UPDATE turns SET cancel=1,ended=CASE WHEN state IN ('queued','blocked') THEN unixepoch() ELSE ended END,state=CASE WHEN state IN ('queued','blocked') THEN 'cancelled' ELSE state END WHERE state IN ('queued','running','waiting','blocked') AND (id IN (SELECT turn FROM mission_steps WHERE mission=?1) OR session IN (SELECT session FROM flow_jobs WHERE flow=?2 AND run=?3))",params![m["id"],m["flow"],m["run"]])?;
            state(m, "stopped", "已停止，已发操作请核对回执");
        }
        "recheck" if phase == "done" => {
            if let Err(e) = current(db, m) {
                state(m, "stale", &e.to_string());
                return Ok(());
            }
            trace(m, "已核对当前文件版本");
        }
        _ => bail!("当前状态不可执行此操作"),
    }
    Ok(())
}
