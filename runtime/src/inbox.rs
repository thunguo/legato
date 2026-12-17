use crate::{
    db::Store,
    interaction::{self, InteractionResponse},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{TransactionBehavior, params};
use serde_json::{Value, json};

impl Store {
    pub fn inbox(&self) -> Result<Value> {
        let mut st=self.db.prepare("SELECT json_object('id',q.id,'session',coalesce(rj.owner,z.owner,w.owner,g.parent,t.session),'title',coalesce(ps.title,s.title),'goalTitle',(SELECT name.title FROM goals name WHERE name.id=coalesce((SELECT goal FROM goal_flow WHERE flow=w.id),(SELECT goal FROM goal_turn WHERE turn=coalesce(oj.anchor,g.anchor,t.id)))),'flow',w.id,'run',j.run,'node',j.node,'slot',b.slot,'anchor',b.anchor,'turn',t.id,'harness',t.harness,'outcome',oj.kind,'task',oj.anchor,
        'prompt',CASE WHEN oj.kind='review' THEN '只读审查 · '||json_extract(oj.meta,'$.role')
                      WHEN oj.kind='extract' THEN '提取验收标准'
                      WHEN oj.kind='merge' THEN '汇总审查意见'
                      WHEN oj.kind IN ('fix','discuss') THEN coalesce((SELECT json_extract(settings,'$.submitted') FROM run_options WHERE turn=t.id),t.prompt)
                      ELSE t.prompt END,'fields',json(q.fields)) FROM questions q JOIN turns t ON t.id=q.turn JOIN sessions s ON s.id=t.session LEFT JOIN members b ON b.session=t.session LEFT JOIN rounds g ON g.anchor=b.anchor LEFT JOIN flow_jobs j ON j.session=coalesce(g.parent,t.session) LEFT JOIN workflows w ON w.id=j.flow LEFT JOIN review_jobs rj ON rj.session=t.session LEFT JOIN outcome_jobs oj ON oj.turn=t.id LEFT JOIN memory_jobs z ON z.session=t.session LEFT JOIN sessions ps ON ps.id=coalesce(rj.owner,w.owner,g.parent) WHERE q.state='pending' AND t.state IN ('running','waiting') AND t.cancel=0 ORDER BY q.id")?;
        let list = st
            .query_map([], |row| row.get::<_, Value>(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Value::Array(list))
    }
    pub fn ask(&mut self, turn: i64, key: &str, fields: &[Value]) -> Result<i64> {
        ensure!(!fields.is_empty(), "问题列表为空");
        let mut unique = std::collections::HashSet::new();
        for f in fields {
            let id = f["id"].as_str().context("缺少问题标识")?;
            ensure!(
                !id.is_empty() && unique.insert(id) && f["question"].is_string(),
                "问题格式无效"
            );
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(tx.execute(
            "INSERT INTO questions(turn,native_key,fields,state)
             SELECT id,?,?,'pending' FROM turns WHERE id=? AND state IN ('running','waiting') AND cancel=0",
            params![key, json!(fields),turn],
        )?==1,"任务已过期");
        let id = tx.last_insert_rowid();
        interaction::recalculate(&tx, turn)?;
        tx.commit()?;
        Ok(id)
    }
    pub fn answer(&mut self, id: i64, raw: &str) -> Result<Value> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let fields:Value=tx.query_row("SELECT fields FROM questions q JOIN turns t ON q.turn=t.id WHERE q.id=? AND q.state='pending' AND t.state IN ('running','waiting') AND t.cancel=0",[id],|r|r.get(0)).context("请求已处理或已失效")?;
        let fields = fields.as_array().context("问题格式无效")?;
        if matches!(
            fields[0]["interaction"].as_str(),
            Some("confirmation" | "form")
        ) {
            let value: Value = serde_json::from_str(raw).context("授权需要结构化操作")?;
            let validated = InteractionResponse::validate(fields, &value)?.value();
            tx.execute(
                "UPDATE questions SET answer=?,state='submitted' WHERE id=?",
                params![validated, id],
            )?;
            tx.commit()?;
            return Ok(json!({"id":id,"state":"submitted"}));
        }
        ensure!(
            fields[0]["version"].is_null()
                || (fields[0]["version"] == 1
                    && matches!(fields[0]["interaction"].as_str(), Some("input" | "project"))),
            "无法处理该版本的请求"
        );
        let mut supplied: Value = if fields.len() == 1 && !raw.trim_start().starts_with('{') {
            json!({(fields[0]["id"].as_str().unwrap()):raw})
        } else {
            serde_json::from_str(raw).context("多项回答需要以问题 ID 为键的 JSON")?
        };
        let note = if fields[0]["kind"].is_string() {
            supplied
                .as_object_mut()
                .and_then(|o| o.remove("feedback"))
                .and_then(|s| s.as_str().map(|n| n.chars().take(2000).collect::<String>()))
        } else {
            None
        };
        ensure!(
            supplied
                .as_object()
                .is_some_and(|o| o.len() == fields.len()),
            "回答数量不匹配"
        );
        let mut output = json!({});
        for f in fields {
            let id = f["id"].as_str().unwrap();
            if f["kind"] == "command"
                && supplied[id] == "批准"
                && f["options"][0]["label"] == "仅允许本次"
            {
                supplied[id] = json!("仅允许本次");
            }
            let values = match &supplied[id] {
                Value::String(v) => vec![json!(v)],
                Value::Array(arr) if f["multi"] == true => arr.clone(),
                _ => anyhow::bail!("回答类型错误"),
            };
            ensure!(
                !values.is_empty()
                    && values
                        .iter()
                        .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())),
                "请填写完整答案"
            );
            if let Some(options) = f["options"]
                .as_array()
                .filter(|o| !o.is_empty() && f["free"] == false)
            {
                ensure!(
                    values
                        .iter()
                        .all(|v| options.iter().any(|opt| opt["label"] == *v)),
                    "请使用提供的选项"
                );
            }
            output[id] = json!(values);
        }
        if let Some(note) = note {
            output["feedback"] = json!(note);
        }
        tx.execute(
            "UPDATE questions SET answer=?,state='submitted' WHERE id=?",
            params![output, id],
        )?;
        tx.commit()?;
        Ok(json!({"id":id,"state":"submitted"}))
    }
    pub fn submission(&self, id: i64) -> Result<Option<Value>> {
        Ok(self.db.query_row(
            "SELECT answer FROM questions WHERE id=? AND state IN ('pending','submitted')",
            [id],
            |r| r.get(0),
        )?)
    }
    pub fn forwarded(&mut self, turn: i64, id: i64) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(tx.execute("UPDATE questions SET state='forwarded' WHERE id=? AND turn=? AND state='submitted'",params![id,turn])?==1,"找不到待回复请求");
        interaction::recalculate(&tx, turn)?;
        tx.execute("UPDATE questions SET answer=json_object('action',json_extract(answer,'$.action')),
            fields=json_array(json_object('version',1,'interaction',json_extract(fields,'$[0].interaction')))
            WHERE id=? AND json_extract(fields,'$[0].interaction') IN ('confirmation','form')",[id])?;
        tx.commit()?;
        Ok(())
    }
    pub fn cancel(&self, id: i64) -> Result<Value> {
        ensure!(
            self.db.execute(
                "UPDATE turns SET cancel=1,
          ended=CASE WHEN state IN ('queued','blocked') THEN unixepoch() ELSE ended END,
          state=CASE WHEN state IN ('queued','blocked') THEN 'cancelled' ELSE state END
          WHERE id=? AND cancel=0 AND state IN ('queued','blocked','waiting','running')",
                [id]
            )? == 1,
            "该任务已结束或正在停止"
        );
        Ok(json!({"turn":id,"cancel_requested":true}))
    }
    pub fn cancelled(&self, id: i64) -> Result<bool> {
        Ok(self
            .db
            .query_row("SELECT cancel FROM turns WHERE id=?", [id], |r| r.get(0))?)
    }
    pub fn release(&mut self, sid: i64) -> Result<Value> {
        // The pre-0.14 shortcut cannot serve as consent to send a staged draft.
        let q = crate::continuity::queue(&self.db, sid)?;
        let pending: Vec<_> = crate::hub::list(&q["entries"])
            .iter()
            .filter(|x| x["state"] == "blocked")
            .collect();
        let first = pending.first().context("没有待恢复队列")?;
        ensure!(
            pending.iter().all(|x| x["options"]["staged"] != true),
            "队列含预排消息，请核对后用 continuity 确认"
        );
        crate::continuity::control(
            self,
            &json!({"action":"all","session":sid,"turn":first["turn"],"token":q["token"]}),
        )?;
        Ok(json!({"session":sid,"released":pending.len()}))
    }
}
