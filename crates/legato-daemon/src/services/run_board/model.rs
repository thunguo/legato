use super::{
    board::{Board, Decision, call_key},
    config::*,
};
use crate::{
    execution::{diff_hunks::parse_unified_diff, terminal::redact_secrets},
    infra::SmallModel,
};
use legato_db::Store;
use legato_protocol::{PushEvent, RunActivityKind};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};

fn sensitive(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    [
        ".env",
        ".pem",
        "id_rsa",
        "id_ed25519",
        ".ssh/",
        "/credentials",
        "private key",
        "api-key",
        "api_key",
        "password",
        "secret",
        "authorization:",
        "cookie:",
        "--token",
        "access_token",
        "<think",
        "</think",
        "<reasoning",
        "data:",
        "file://",
        "javascript:",
        "http://",
        "https://",
        "<svg",
        "<script",
    ]
    .iter()
    .any(|p| lower.contains(p))
}

pub(super) fn clean(s: &str, limit: usize) -> String {
    clean_lines(s, limit, 12)
}

// Long answers often place the measured results or caveats after a table.
pub(super) fn clean_answer(s: &str, limit: usize) -> String {
    clean_lines(s, limit, limit)
}

fn clean_lines(s: &str, limit: usize, lines: usize) -> String {
    let raw = s
        .split("\n\n[Legato ")
        .next()
        .unwrap_or_default()
        .split("\n\n[引用 · ")
        .next()
        .unwrap_or_default();
    let lines = raw
        .lines()
        .filter(|s| !sensitive(s))
        .take(lines)
        .collect::<Vec<_>>()
        .join(" ");
    redact_secrets(&lines)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect()
}
pub(super) fn basename(path: &str) -> String {
    if sensitive(path) {
        return String::new();
    }
    clean(path.rsplit(['/', '\\']).next().unwrap_or_default(), LABEL)
}
pub(super) fn safe_label(s: &str, max: usize) -> bool {
    s.chars().count() <= max
        && !s.chars().any(char::is_control)
        && !sensitive(s)
        && redact_secrets(s) == s
        && !s.contains(['✓', '✔', '✅', '❌', '❎', '✗', '☑'])
        && ![
            "已批准",
            "已获批",
            "全部通过",
            "测试通过",
            "验证通过",
            "已成功",
            "已完成",
            "passed",
            "approved",
            "succeeded",
        ]
        .iter()
        .any(|p| s.to_lowercase().contains(p))
}

fn excerpt(s: &str) -> Option<String> {
    let hits = s
        .lines()
        .rev()
        .take(60)
        .filter(|l| {
            let l = l.to_ascii_lowercase();
            [
                "error",
                "failed",
                "panic",
                "expected",
                "actual",
                "assert",
                "失败",
                "错误",
                "预期",
                "实际",
                "test result",
            ]
            .iter()
            .any(|p| l.contains(p))
        })
        .take(3)
        .collect::<Vec<_>>()
        .join(" ");
    let text = clean(&hits, DETAIL);
    (!text.is_empty()).then_some(text)
}
fn bounded<T>(q: &mut VecDeque<T>, item: T, max: usize) {
    if q.len() >= max {
        q.pop_front();
    }
    q.push_back(item);
}

#[derive(Default)]
pub(super) struct Context {
    pub goal: String,
    pub steer: String,
    notes: VecDeque<String>,
    results: VecDeque<(String, String)>,
    chunks: HashMap<String, String>,
    patch: Option<(String, Vec<String>)>,
}

impl Context {
    pub fn inputs(&mut self, (goal, steer): (Option<String>, Option<String>)) -> bool {
        let new = clean(steer.as_deref().unwrap_or_default(), GOAL);
        let changed = self.steer != new;
        self.goal = clean(goal.as_deref().unwrap_or_default(), GOAL);
        self.steer = new;
        changed
    }
    pub fn discard_transient(&mut self) {
        self.reset_streams();
        self.notes.clear();
        self.results.clear();
        self.patch = None;
    }
    pub fn reset_streams(&mut self) {
        self.chunks.clear();
    }
    pub fn public(&mut self, board: &mut Board, node: &str, text: &str, live: bool) {
        let text = clean(text.split("```").next().unwrap_or_default(), DETAIL);
        if text.is_empty() || self.notes.contains(&text) {
            return;
        }
        let lower = text.to_lowercase();
        if live
            && text.chars().count() >= 6
            && [
                "→",
                "->",
                "算法",
                "流程",
                "原理",
                "分支",
                "依赖",
                "架构",
                "步骤",
                "区间",
                "中点",
                "数组",
                "关系",
                "调用链",
                "algorithm",
                "diagram",
                "binary search",
                "pipeline",
                "architecture",
            ]
            .iter()
            .any(|w| lower.contains(w))
        {
            board.note(node, &text, true);
        }
        bounded(&mut self.notes, text, NOTES);
    }
    pub fn observe(&mut self, board: &mut Board, event: &PushEvent, live: bool) {
        match event {
            PushEvent::RunDelta(e) if e.agent_id.is_some() && live => {
                let buf = self.chunks.entry(e.node_id.clone()).or_default();
                buf.extend(e.chunk.chars().take(DETAIL * 3));
                if e.done
                    || buf.len() >= DETAIL * 3
                    || buf.contains(['。', '！', '？', '\n'])
                    || buf.ends_with(". ")
                {
                    let text = std::mem::take(buf);
                    self.public(board, &e.node_id, &text, true);
                }
            }
            PushEvent::RunDelta(e) if e.agent_id.is_none() && live => {
                if let Some(t) = excerpt(&e.chunk) {
                    bounded(&mut self.results, ("command".into(), t), RESULTS);
                }
            }
            PushEvent::RunActivity(a)
                if matches!(
                    a.kind,
                    RunActivityKind::ToolOutputDelta | RunActivityKind::ToolFinished
                ) =>
            {
                if let Some(alias) = board.source(&call_key(a))
                    && let Some(t) = a.detail.as_deref().and_then(excerpt)
                {
                    bounded(&mut self.results, (alias.to_owned(), t), RESULTS);
                }
            }
            PushEvent::PatchUpdated(p) => {
                let paths = p
                    .files_changed
                    .iter()
                    .filter(|file| !sensitive(&file.path))
                    .take(RECENT)
                    .map(|file| file.path.clone())
                    .collect::<Vec<_>>();
                self.patch = (!paths.is_empty()).then(|| (p.diff_blob_hash.clone(), paths));
            }
            PushEvent::NodeArtifactCreated(a) => {
                if let Some(t) = excerpt(&a.stdout_tail) {
                    bounded(&mut self.results, (clean(&a.node_key, LABEL), t), RESULTS);
                }
            }
            _ => {}
        }
    }

    pub fn input(&self, b: &Board) -> Option<Input> {
        let public_fact = |f: &legato_protocol::BoardFact| {
            json!({
                "id":f.id, "label":f.label, "status":f.status, "detail":f.detail
            })
        };
        let batch = b.pending.iter().take(BATCH).collect::<Vec<_>>();
        if batch.is_empty() {
            return None;
        }
        let steps = batch
            .iter()
            .map(|s| {
                let f = &b.facts[&s.source];
                if s.kind == "note" {
                    json!({"step_id":s.id, "evidence_ids":[s.evidence],
                    "kind":"illustration", "explain":f.detail})
                } else {
                    let branch = batch.iter().position(|v| v.branch == s.branch);
                    json!({"step_id":s.id, "source":s.source, "evidence_ids":[s.evidence],
                    "kind":s.kind,"branch":branch,"fact":public_fact(f)})
                }
            })
            .collect::<Vec<_>>();
        let current = b.cards.last().map(|c| {
            let objects = c.objects.iter().map(|o|json!({
                "id":o.id, "shape":o.shape, "source":o.source, "illustration":o.illustration,
                "label":o.label, "parent":o.parent, "layout":o.layout
            })).collect::<Vec<_>>();
            json!({"title":c.title, "space":OBJECTS.saturating_sub(objects.len()),"objects":objects})
        });
        let newest = || {
            (1..=b.facts.len())
                .rev()
                .filter_map(|n| b.facts.get(&format!("t{n}")))
        };
        let recent = newest()
            .filter(|f| f.status != "note")
            .take(RECENT)
            .map(public_fact)
            .collect::<Vec<_>>();
        let unresolved = newest()
            .filter(|f| matches!(f.status.as_str(), "running" | "failed" | "pending"))
            .take(RESULTS)
            .map(public_fact)
            .collect::<Vec<_>>();
        let relations = b
            .relations
            .iter()
            .filter(|(a, z, _)| batch.iter().any(|s| &s.source == a || &s.source == z))
            .take(RECENT)
            .collect::<Vec<_>>();
        let mut data = json!({
            "goal":self.goal,"latest_instruction":self.steer,"public_notes":self.notes,
            "results":self.results, "unresolved":unresolved, "recent":recent, "current_card":current,
            "previous_titles":b.cards.iter().rev().skip(1).take(3).map(|c|&c.title).collect::<Vec<_>>(),
            "relations":relations, "steps":steps
        });
        for key in ["recent", "previous_titles", "public_notes", "results"] {
            if data.to_string().chars().count() <= INPUT {
                break;
            }
            data[key] = Value::Null;
        }
        // A result may refer to a different file. Include an excerpt only on
        // a path match, or for a single-file patch that is itself in this batch.
        let patch = self.patch.as_ref().and_then(|(hash, paths)| {
            let target = self
                .results
                .iter()
                .rev()
                .find_map(|(_, result)| {
                    let mut hits = paths.iter().filter(|p| {
                        let file = basename(p);
                        !file.is_empty() && result.contains(&file)
                    });
                    let path = hits.next()?;
                    hits.next().is_none().then_some(path)
                })
                .or_else(|| {
                    if paths.len() == 1 && batch.iter().any(|s| s.kind == "patch") {
                        paths.first()
                    } else {
                        None
                    }
                })?;
            Some((hash.clone(), target.clone()))
        });
        Some(Input { data, patch })
    }
}

pub(super) struct Input {
    data: Value,
    patch: Option<(String, String)>,
}
#[derive(Deserialize)]
struct Batch {
    decisions: Vec<Value>,
}

pub(super) async fn draw(
    model: &SmallModel,
    store: &Store,
    mut input: Input,
) -> Vec<Option<Decision>> {
    if let Some((hash, path)) = input.patch {
        let snippet = store
            .run_read(move |s| {
                let bytes = s.get_blob(&hash)?;
                if bytes.len() > DIFF_BYTES {
                    return Ok(None);
                }
                let diff = parse_unified_diff(&String::from_utf8_lossy(&bytes));
                let lines = diff
                    .iter()
                    .find(|f| f.path == path)
                    .and_then(|f| f.hunks.first())
                    .map(|h| {
                        h.lines
                            .iter()
                            .filter(|l| l.starts_with(['+', '-']) && !sensitive(l))
                            .take(5)
                            .map(|l| clean(l, 100))
                            .collect::<Vec<_>>()
                    });
                Ok(lines)
            })
            .await
            .ok()
            .flatten();
        if let Some(lines) = snippet {
            input.data["diff_excerpt"] = json!(lines);
            if input.data.to_string().chars().count() > INPUT {
                input.data["diff_excerpt"] = Value::Null;
            }
        }
    }
    let text = input.data.to_string();
    if text.chars().count() > INPUT {
        return Vec::new();
    }
    model
        .generate_json::<Batch>(PROMPT, &text)
        .await
        .map(|r| {
            r.decisions
                .into_iter()
                .take(BATCH)
                .map(|v| serde_json::from_value(v).ok())
                .collect()
        })
        .unwrap_or_default()
}
