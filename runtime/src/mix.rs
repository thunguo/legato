//! Compose line ranges against the common candidate baseline. Never edit a candidate.
use crate::{
    hub::{list, s},
    workspace::{files, patch},
};
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Debug, PartialEq)]
struct Edit {
    at: usize,
    end: usize,
    body: String,
    removed: String,
}
fn edits(p: &str) -> Result<Vec<Edit>> {
    let mut out = vec![];
    let mut pos = 0usize;
    let mut open: Option<Edit> = None;
    let mut added = false;
    for line in p.split_inclusive('\n').skip(2) {
        let sign = line.as_bytes()[0];
        if matches!(sign, b'+' | b'-' | b'\\') {
            let part = open.get_or_insert_with(|| Edit {
                at: pos,
                end: pos,
                body: String::new(),
                removed: String::new(),
            });
            match sign {
                b'+' => {
                    added = true;
                    part.body += &line[1..];
                }
                b'-' => {
                    added = false;
                    part.removed += &line[1..];
                    part.end += 1;
                    pos += 1;
                }
                _ => {
                    if added {
                        part.body.pop();
                    } else {
                        part.removed.pop();
                    }
                }
            }
        } else {
            if let Some(e) = open.take() {
                out.push(e)
            }
            if sign == b'@' {
                let token = line.split_whitespace().nth(1).context("差异格式错误")?;
                let start = token[1..].split(',').next().unwrap().parse::<usize>()?;
                pos = if token.ends_with(",0") {
                    start
                } else {
                    start.saturating_sub(1)
                };
            } else {
                pos += 1
            }
        }
    }
    if let Some(e) = open {
        out.push(e)
    }
    Ok(out)
}
fn apply(base: &str, mut parts: Vec<Edit>) -> Result<String> {
    let lines: Vec<_> = base.split_inclusive('\n').collect();
    parts.sort_by_key(|e| e.at);
    parts.dedup();
    let mut start = 0;
    let mut prev = None;
    let mut result = String::new();
    for e in parts {
        ensure!(
            e.at >= start && e.end <= lines.len() && prev != Some(e.at),
            "变更块重叠，请只保留一种实现或先处理本地冲突"
        );
        ensure!(lines[e.at..e.end].concat() == e.removed, "差异与基线不符");
        result += &lines[start..e.at].concat();
        result += &e.body;
        start = e.end;
        prev = Some(e.at)
    }
    result += &lines[start..].concat();
    Ok(result)
}
type Entry = (Option<String>, Vec<Edit>);
pub fn preview(db: &Connection, g: &Value, team: &[Value], v: &Value) -> Result<Value> {
    ensure!(
        g["meta"]["strict"] != true,
        "此流程需对完整候选重新检查后才能合入"
    );
    let root = Path::new(s(&g["cwd"]));
    let mut blocks = vec![];
    let mut group: BTreeMap<String, Entry> = BTreeMap::new();
    let mut sources = vec![];
    let picks = list(&v["mix"]);
    let mut picked = 0;
    for m in team
        .iter()
        .filter(|m| m["state"] == "done" && m["kind"] != "review")
    {
        for file in list(&m["patches"]) {
            let name = s(&file["path"]);
            let (old, new): (Option<String>, String) = db.query_row(
                "SELECT original,updated FROM candidate_edits WHERE session=? AND path=?",
                rusqlite::params![m["session"], name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let parts = edits(s(&file["patch"]))?;
            ensure!(
                apply(old.as_deref().unwrap_or_default(), parts.clone())? == new,
                "不能精确还原该候选，请整份采纳"
            );
            for (n, e) in parts.into_iter().enumerate() {
                let key = json!(format!("{}:{}:{}:{name}", m["session"], m["turn"], n));
                let slot = m["slot"].as_u64().unwrap_or_default();
                let source = format!(
                    "{} · {} #{} · {name} L{}",
                    (b'A' + slot as u8) as char,
                    s(&m["prefs"]["harness"]),
                    m["turn"],
                    e.at + 1
                );
                let body = format!(
                    "{}{}",
                    e.removed
                        .lines()
                        .map(|l| format!("- {l}\n"))
                        .collect::<String>(),
                    e.body
                        .lines()
                        .map(|l| format!("+ {l}\n"))
                        .collect::<String>()
                );
                blocks.push(json!({"id":key,"source":source,"path":name,"body":body,"member":m["session"],"turn":m["turn"]}));
                if picks.contains(&key) {
                    let (base, entries) = group
                        .entry(name.to_owned())
                        .or_insert((old.clone(), vec![]));
                    ensure!(*base == old, "候选基线不一致");
                    sources.push(source);
                    entries.push(e);
                    picked += 1;
                }
            }
        }
    }
    ensure!(picked == picks.len(), "来源已更新，请重新选择");
    let mut files_out = vec![];
    for (name, (base, mut parts)) in group {
        let disk = files::read(root, &name)?;
        if disk != base {
            let (Some(old), Some(actual)) = (&base, &disk) else {
                anyhow::bail!("{name} 新建或删除冲突，保留当前版本")
            };
            parts.extend(edits(&patch(&name, Some(old), actual)?)?);
        }
        let new = apply(base.as_deref().unwrap_or_default(), parts)
            .with_context(|| format!("{name} 存在重叠，请取消冲突块"))?;
        ensure!(Some(&new) != disk.as_ref(), "所选改动已在工作目录中");
        files_out.push(
            json!({"path":name,"old":disk,"new":new,"patch":patch(&name,disk.as_deref(),&new)?}),
        );
    }
    Ok(json!({"files":files_out,"blocks":blocks,"sources":sources}))
}
#[test]
fn combine_ranges_and_keep_manual_lines() {
    for (a, b) in [
        ("a\nb\nc\n", "x\nb\ny\n"),
        ("", "new"),
        ("a", "b\n"),
        ("中文\n", "中文\n2"),
        ("a\nb\n", "b\n"),
        ("a\nb\n", "1\na\nb\n"),
    ] {
        let d = edits(&patch("x", Some(a), b).unwrap()).unwrap();
        assert_eq!(apply(a, d).unwrap(), b);
    }
    let base = "one\ntwo\nthree\n";
    let mut e = edits(&patch("x", Some(base), "a\ntwo\nthree\n").unwrap()).unwrap();
    e.extend(edits(&patch("x", Some(base), "one\ntwo\nb\n").unwrap()).unwrap());
    assert_eq!(apply(base, e.clone()).unwrap(), "a\ntwo\nb\n");
    e.extend(edits(&patch("x", Some(base), "other\ntwo\nthree\n").unwrap()).unwrap());
    assert!(apply(base, e).is_err());
}
