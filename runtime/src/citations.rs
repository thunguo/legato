//! Source handles are local to one store. A dispatched prompt is immutable.
use crate::{
    context,
    db::{Store, rows},
    hub::{list, s},
    spaces, workspace,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

fn number(v: &Value) -> Result<i64> {
    v.as_i64().context("缺少来源编号")
}
fn scope(db: &Connection, src: &Value) -> Result<Value> {
    let sid = number(&src["session"])?;
    if sid == 0 && src["kind"] == "file" {
        spaces::valid(s(&src["root"]))?;
        return Ok(json!([src["root"]]));
    }
    ensure!(
        context::public(db, sid)?
            && !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM archived WHERE session=?)",
                [sid],
                |r| r.get::<_, bool>(0)
            )?,
        "来源会话不可用，请重新选择"
    );
    let roots = spaces::roots(db, sid)?;
    for root in &roots {
        spaces::valid(root)?;
    }
    if src["kind"] == "file" {
        ensure!(
            roots.iter().any(|root| src["root"] == *root),
            "文件已不在关联项目内"
        );
    }
    Ok(json!(roots))
}

fn fetch(db: &Connection, src: &Value, latest: bool) -> Result<(String, String, String)> {
    let sid = number(&src["session"])?;
    let obj = src["id"].as_i64().unwrap_or_default();
    let (name, body, rev) = match s(&src["kind"]) {
        "file" => {
            let path = s(&src["path"]);
            let root = spaces::valid(s(&src["root"]))?;
            let body = workspace::read(root, path)?;
            (
                format!(
                    "{}/{}",
                    root.file_name().unwrap_or_default().to_string_lossy(),
                    path
                ),
                body,
                String::new(),
            )
        }
        "session" => {
            let title: String =
                db.query_row("SELECT title FROM sessions WHERE id=?", [sid], |r| r.get(0))?;
            let all = rows(
                db,
                "SELECT json_object('seq',m.seq,'role',role,'harness',harness,'body',body) FROM messages m JOIN turns t ON t.id=m.turn WHERE session=? AND t.state='done' ORDER BY seq",
                [sid],
            )?;
            let last = all.last().context("来源会话还没有已完成的对话")?;
            let body = all
                .iter()
                .map(|m| {
                    format!(
                        "[{} · {} · #{}]\n{}",
                        s(&m["role"]),
                        s(&m["harness"]),
                        m["seq"],
                        s(&m["body"])
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            (
                format!("会话 #{sid} · {title}"),
                body,
                format!("消息 #{}", last["seq"]),
            )
        }
        "answer" | "result" => {
            let sub = src["kind"] == "result";
            let (from,h,body):(i64,String,String)=db.query_row("SELECT t.session,t.harness,m.body FROM turns t JOIN messages m ON m.turn=t.id WHERE t.id=? AND t.state='done' AND m.role='assistant'",[obj],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).context("该回答暂不可用")?;
            ensure!(
                if sub {
                    db.query_row("SELECT EXISTS(SELECT 1 FROM members m JOIN rounds g ON g.anchor=m.anchor WHERE m.session=? AND g.parent=?)",params![from,sid],|r|r.get::<_,bool>(0))?
                } else {
                    from == sid
                },
                "回答不属于来源会话"
            );
            let (n, body) = if latest && sub {
                db.query_row("SELECT t.id,m.body FROM turns t JOIN messages m ON m.turn=t.id WHERE t.session=? AND t.state='done' AND m.role='assistant' ORDER BY t.id DESC LIMIT 1",[from],|r|Ok((r.get(0)?,r.get(1)?)))?
            } else {
                (obj, body)
            };
            (format!("{h} · 回答 #{obj}"), body, format!("#{n}"))
        }
        "diff" => {
            let (path,root):(String,Option<String>)=db.query_row("SELECT json_extract(data,'$.path'),json_extract(data,'$.root') FROM events e JOIN turns t ON t.id=e.turn WHERE e.id=? AND t.session=? AND e.kind='diff'",params![obj,sid],|r|Ok((r.get(0)?,r.get(1)?)))?;
            let (id,body):(i64,String)=db.query_row("SELECT e.id,json_extract(data,'$.body') FROM events e JOIN turns t ON t.id=e.turn WHERE session=? AND e.kind='diff' AND json_extract(data,'$.path')=? AND json_extract(data,'$.root') IS ? AND (? OR e.id=?) ORDER BY e.id DESC LIMIT 1",params![sid,path,root,latest,obj],|r|Ok((r.get(0)?,r.get(1)?)))?;
            (format!("Diff · {path}"), body, format!("#{id}"))
        }
        "node" => {
            let flow: Value = db.query_row(
                "SELECT doc FROM workflows WHERE owner=? AND id=?",
                params![sid, obj],
                |r| r.get(0),
            )?;
            let node = s(&src["node"]);
            let run = list(&flow["runs"])
                .iter()
                .rev()
                .find(|r| {
                    (latest || r["id"] == src["run"]) && !s(&r["steps"][node]["output"]).is_empty()
                })
                .context("没有可引用的节点结果")?;
            let step = &run["steps"][node];
            (
                format!("{} · {}", s(&flow["title"]), s(&step["title"])),
                s(&step["output"]).to_owned(),
                format!("运行 {} · V{}", run["id"], step["version"]),
            )
        }
        _ => bail!("不支持的引用来源"),
    };
    ensure!(
        body.len() <= 512 * 1024,
        "材料超过 512 KiB，请选取更小范围，原文未截断"
    );
    Ok((name, body, rev))
}
fn freeze(db: &Connection, src: &Value) -> Result<Value> {
    let roots = scope(db, src)?;
    if src["kind"] == "file" {
        let path = s(&src["path"]);
        if [".png", ".jpeg", ".jpg", ".webp", ".gif"]
            .iter()
            .any(|e| path.to_lowercase().ends_with(e))
        {
            let bytes = workspace::files::read_image(spaces::valid(s(&src["root"]))?, path)?;
            let image = crate::media::store(db, path, bytes)?;
            ensure!(image["image"].is_string(), "图片文件格式无效");
            return Ok(image);
        }
    }
    let (name, body, rev) = fetch(db, src, false)?;
    let ver = crate::timeline::version(db, &body)?;
    let rev = if rev.is_empty() {
        format!("V{ver}")
    } else {
        rev
    };
    db.execute(
        "INSERT INTO citations(source,scope,title,version,rev) VALUES(?,?,?,?,?)",
        params![src, roots, name, ver, rev],
    )?;
    Ok(
        json!({"name":name,"text":body,"rev":rev,"id":db.last_insert_rowid(),"source":src,"live":false}),
    )
}
fn resolve(db: &Connection, item: &Value, preview: bool) -> Result<Value> {
    let id = number(&item["id"])?;
    let mut data:Value=db.query_row("SELECT json_object('name',title,'text',v.body,'source',json(source),'rev',rev,'scope',json(scope)) FROM citations c JOIN versions v ON v.id=c.version WHERE c.id=?",[id],|r|r.get(0)).context("原始引用不存在")?;
    ensure!(
        scope(db, &data["source"])? == data["scope"],
        "来源项目范围已变更，请重新选择材料"
    );
    let live = item["live"] == true;
    if live || preview {
        let (_, new, rev) = fetch(db, &data["source"], true)?;
        let changed = new != s(&data["text"]);
        if changed && preview {
            data["patch"] = json!(
                workspace::patch("reference", Some(s(&data["text"])), &new)
                    .unwrap_or_else(|_| "变更过长，请对照原文和最新内容".into())
            );
            data["latest"] = json!(new);
        }
        if live && changed {
            data["text"] = json!(new);
            data["rev"] = json!(if rev.is_empty() {
                format!("V{}", crate::timeline::version(db, s(&data["text"]))?)
            } else {
                rev
            });
        }
        data["changed"] = json!(changed);
    }
    data["id"] = json!(id);
    data["live"] = json!(live);
    Ok(data)
}
pub fn render(db: &Connection, text: &str, refs: &Value) -> Result<String> {
    let mut out = text.to_owned();
    for item in list(refs) {
        let v = resolve(db, item, false)?;
        let mode = if item["live"] == true {
            "动态"
        } else {
            "快照"
        };
        out.push_str(&format!(
            "\n\n[Legato 附件 · {} · {mode} · {} · 来源会话 {} · 引用 #{}]\n{}",
            s(&v["name"]),
            s(&v["rev"]),
            v["source"]["session"],
            v["id"],
            s(&v["text"])
        ));
        ensure!(out.len() <= 640 * 1024, "引用内容过长，请减少材料");
    }
    Ok(out)
}
impl Store {
    pub fn cite(&mut self, v: &Value) -> Result<Value> {
        let tx = self.db.transaction()?;
        let res = match s(&v["action"]) {
            "preview" => resolve(&tx, v, true)?,
            "pin" => freeze(&tx, &v["source"])?,
            "render" => json!(render(&tx, s(&v["text"]), &v["refs"])?),
            _ => bail!("引用操作无效"),
        };
        // Standalone CLI pins return an ID to a different process. The desktop
        // keeps its pin staged until its draft or turn is saved.
        if v["op"] != "cite"
            && let Some(id) = res["image"].as_str()
        {
            crate::media::persist(&tx, id)?;
        }
        tx.commit()?;
        Ok(res)
    }
}
