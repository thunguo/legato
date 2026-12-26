use legato_protocol::{
    BoardCard, BoardEdge, BoardFact, BoardObject, BoardSegment, BoardView, NodeKind, NodeStatus,
    PushEvent, RunActivityEvent, RunActivityKind, RunStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use tokio::time::Instant;

use super::{
    config::*,
    model::{basename, clean, safe_label},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Step {
    pub id: String,
    pub source: String,
    pub evidence: String,
    pub kind: String,
    pub branch: String,
    #[serde(skip, default = "Instant::now")]
    pub at: Instant,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct Board {
    #[serde(default)]
    pub native_board: bool,
    #[serde(default)]
    pub board_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing: Option<legato_protocol::DrawingOptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing_state: Option<legato_protocol::DrawingState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<Value>,
    pub run_id: String,
    pub status: RunStatus,
    pub epoch: i64,
    // Run epochs advance on permission/status changes too. Only a new
    // execution invalidates a still-running native invocation.
    #[serde(default)]
    started_epoch: i64,
    pub partial: bool,
    pub cards: Vec<BoardCard>,
    pub facts: BTreeMap<String, BoardFact>,
    pub pending: VecDeque<Step>,
    pub relations: BTreeSet<(String, String, String)>,
    keys: BTreeMap<String, String>,
    nodes: BTreeMap<String, String>,
    pub attempts: BTreeMap<String, (i64, u32)>,
    pub room_seq: i64,
    #[serde(skip)]
    pub dirty: BTreeSet<usize>,
    #[serde(skip)]
    pub changed: bool,
}

fn state<T: Serialize>(v: T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|x| x.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub(super) fn call_key(a: &RunActivityEvent) -> String {
    match a.tool_call_id.as_deref() {
        Some(id) if !id.is_empty() => format!(
            "tool:{:?}",
            (
                &a.node_id,
                a.run_epoch,
                a.attempt_epoch,
                a.attempt_count,
                id
            )
        ),
        _ => format!("event:{}", a.id),
    }
}

impl Board {
    pub fn source(&self, key: &str) -> Option<&str> {
        self.keys.get(key).map(String::as_str)
    }
    pub fn view(&self, revision: u64, full: bool) -> BoardView {
        let cards = self
            .cards
            .iter()
            .enumerate()
            .filter(|(i, _)| full || self.dirty.contains(i))
            .map(|(_, c)| {
                let mut out = c.clone();
                out.facts = c
                    .objects
                    .iter()
                    .filter_map(|o| self.facts.get(o.source.as_ref()?).cloned())
                    .collect();
                out
            })
            .collect();
        BoardView {
            native_board: self.native_board,
            board_enabled: self.board_enabled,
            drawing_state: self.drawing_state,
            drawing_error: self.drawing_error.clone(),
            scene: self.scene.clone(),
            run_id: self.run_id.clone(),
            run_status: self.status,
            revision,
            partial_history: self.partial,
            cards,
            pending: self
                .pending
                .iter()
                .filter_map(|s| self.facts.get(&s.source).cloned())
                .collect(),
        }
    }
    fn touch(&mut self, source: &str) {
        self.changed = true;
        for (i, c) in self.cards.iter().enumerate() {
            if c.objects
                .iter()
                .any(|o| o.source.as_deref() == Some(source))
            {
                self.dirty.insert(i);
            }
        }
    }

    /// Only the observer owns fact state. A duplicate start may fill in arguments, never undo a receipt.
    fn record(
        &mut self,
        key: String,
        kind: &str,
        branch: &str,
        mut f: BoardFact,
        live: bool,
    ) -> String {
        if let Some(id) = self.keys.get(&key).cloned() {
            let old = &self.facts[&id];
            f.id = id.clone();
            if kind == "tool" && f.status == "running" && old.status != "running" {
                return id;
            }
            if kind == "result" {
                f.label = old.label.clone();
            }
            if f.detail.is_empty() {
                f.detail = old.detail.clone();
            }
            if &f != old {
                self.facts.insert(id.clone(), f);
                self.touch(&id);
            }
            return id;
        }
        let n = self.facts.len() + 1;
        let source = format!("t{n}");
        f.id = source.clone();
        self.keys.insert(key, source.clone());
        self.facts.insert(source.clone(), f);
        self.changed = true;
        let step = Step {
            id: format!("s{n}"),
            evidence: format!("e{n}"),
            source: source.clone(),
            kind: kind.into(),
            branch: branch.into(),
            at: Instant::now(),
        };
        if !live
            || (self.cards.is_empty() && kind != "note")
            || matches!(kind, "approval" | "result" | "file" | "artifact")
        {
            self.place(&step, None);
        } else {
            self.pending.push_back(step);
        }
        source
    }

    pub fn note(&mut self, branch: &str, text: &str, live: bool) {
        let text = clean(text, DETAIL);
        if text.is_empty()
            || self
                .facts
                .values()
                .any(|f| f.status == "note" && f.detail == text)
        {
            return;
        }
        self.record(
            format!("note:{}", self.facts.len()),
            "note",
            branch,
            fact("公开说明", "note", text),
            live,
        );
    }

    pub fn observe(&mut self, event: &PushEvent, live: bool) {
        use PushEvent::*;
        match event {
            RunUpdated(r) if r.run_epoch >= self.epoch => {
                if self.epoch != r.run_epoch || self.status != r.status {
                    self.changed = true;
                    if r.status == RunStatus::Running
                        && matches!(self.status, RunStatus::Queued | RunStatus::Interrupted)
                    {
                        self.started_epoch = r.run_epoch;
                    }
                    self.epoch = r.run_epoch;
                    self.status = r.status;
                    if r.status.is_terminal() || r.status == RunStatus::Interrupted {
                        let mut changed = vec![];
                        for (id, f) in &mut self.facts {
                            if f.status == "running" {
                                f.status = if r.status == RunStatus::Cancelled {
                                    "cancelled"
                                } else {
                                    "unknown"
                                }
                                .into();
                                changed.push(id.clone());
                            }
                        }
                        for id in changed {
                            self.touch(&id);
                        }
                    }
                }
            }
            RunActivity(a) => self.activity(a, live),
            RunNodeUpdated(n) => {
                if n.status == NodeStatus::Pending {
                    return;
                }
                let attempt = (n.attempt_epoch, n.attempt_count);
                if self.attempts.get(&n.id).is_some_and(|v| *v > attempt) {
                    return;
                }
                self.attempts.insert(n.id.clone(), attempt);
                if n.kind == NodeKind::Agent && n.label.is_empty() {
                    return;
                }
                let key = format!("node:{:?}", (&n.id, attempt));
                let detail = n.exit_code.map_or_else(
                    || n.error_code.clone().unwrap_or_default(),
                    |code| format!("exit {code}"),
                );
                let id = self.record(
                    key,
                    "node",
                    &n.id,
                    fact(&n.label, &state(n.status), detail),
                    live && n.status == NodeStatus::Running,
                );
                if let Some(old) = self.nodes.insert(n.node_key.clone(), id.clone())
                    && old != id
                {
                    self.relations.insert((old, id.clone(), "retry".into()));
                }
                for dep in &n.deps {
                    if let Some(parent) = self.nodes.get(dep) {
                        self.relations
                            .insert((parent.clone(), id.clone(), "depends_on".into()));
                    }
                }
            }
            AttentionChanged(a) if a.blocking => {
                use legato_protocol::{AttentionDecisionAction as Action, AttentionStatus};
                let status = match (a.status, a.decision.as_ref().map(|d| d.action)) {
                    (AttentionStatus::Resolved, Some(Action::Allow | Action::AllowSimilar)) => {
                        "approved".to_owned()
                    }
                    (AttentionStatus::Resolved, Some(Action::Deny)) => "declined".to_owned(),
                    _ => state(a.status),
                };
                self.record(
                    format!("ask:{}", a.id),
                    "approval",
                    a.node_id.as_deref().unwrap_or_default(),
                    fact(&a.title, &status, clean(&a.question, DETAIL)),
                    false,
                );
            }
            PatchUpdated(p) => {
                let files = p
                    .files_changed
                    .iter()
                    .take(4)
                    .map(|f| format!("{} +{} −{}", basename(&f.path), f.additions, f.deletions))
                    .collect::<Vec<_>>()
                    .join(" · ");
                let mut f = fact(
                    &p.title,
                    &state(p.apply_status),
                    format!("{} · {}", state(p.verification_status), files),
                );
                f.patch_id = Some(p.id.clone());
                self.record(
                    format!("patch:{}", p.id),
                    "patch",
                    p.node_id.as_deref().unwrap_or_default(),
                    f,
                    live,
                );
            }
            NodeArtifactCreated(a) => {
                let mut f = fact(&a.node_key, &state(a.verdict), clean(&a.summary_md, DETAIL));
                f.patch_id = a.patch_id.clone();
                self.record(
                    format!("artifact:{}", a.id),
                    "artifact",
                    &a.node_id,
                    f,
                    false,
                );
            }
            SubRunUpdated(s) => {
                self.record(
                    format!("sub:{}", s.id),
                    "branch",
                    &s.id,
                    fact(
                        &s.agent_id,
                        &state(s.status),
                        clean(&s.output_preview, DETAIL),
                    ),
                    live,
                );
            }
            _ => {}
        }
    }

    fn activity(&mut self, a: &RunActivityEvent, live: bool) {
        use RunActivityKind::*;
        let key = call_key(a);
        let live = live
            && a.run_epoch
                .is_none_or(|v| v >= self.started_epoch && v <= self.epoch)
            && self.attempts.get(&a.node_id).is_none_or(|(e, c)| {
                a.attempt_epoch.is_none_or(|v| v >= *e) && a.attempt_count.is_none_or(|v| v >= *c)
            });
        let file = a.path.as_deref().map(basename).unwrap_or_default();
        let command = a
            .command
            .as_deref()
            .map(|s| {
                s.split_whitespace()
                    .take(3)
                    .take_while(|w| {
                        !w.starts_with('-')
                            && w.chars()
                                .all(|ch| ch.is_alphanumeric() || "._/-".contains(ch))
                    })
                    .map(basename)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let detail = if command.is_empty() {
            file.clone()
        } else {
            command
        };
        match a.kind {
            ToolStarted if a.status.as_deref() != Some("steered") => {
                self.record(
                    key,
                    "tool",
                    &a.node_id,
                    fact(&a.label, "running", detail),
                    live,
                );
            }
            ToolFinished => {
                let status = match a.status.as_deref() {
                    Some("ok" | "completed" | "succeeded" | "success") => "succeeded",
                    Some("error" | "failed") => "failed",
                    Some("cancelled" | "canceled" | "interrupted") => "cancelled",
                    Some("declined" | "denied" | "rejected") => "declined",
                    _ => "unknown",
                };
                self.record(
                    key,
                    "result",
                    &a.node_id,
                    fact(&a.label, status, detail),
                    false,
                );
            }
            FileChanged if !file.is_empty() => {
                let id = self.record(
                    format!("file:{key}:{:?}", a.path),
                    "file",
                    &a.node_id,
                    fact(&file, "observed", String::new()),
                    false,
                );
                if let Some(parent) = self.keys.get(&key) {
                    self.relations.insert((parent.clone(), id, "target".into()));
                }
            }
            PlanUpdated => {
                self.record(
                    format!("plan:{}", a.id),
                    "plan",
                    &a.node_id,
                    fact("计划", "plan", a.detail.clone().unwrap_or_default()),
                    live,
                );
            }
            _ => {}
        }
    }

    pub fn drain_local(&mut self) {
        while let Some(s) = self.pending.pop_front() {
            self.place(&s, None);
        }
    }

    /// Only commit a fully valid step. Mutating a detached card also keeps previous steps intact.
    pub fn place(&mut self, s: &Step, d: Option<Decision>) -> bool {
        let choice = d.and_then(|d| self.check(s, d));
        let accepted = choice.is_some();
        let (new, mut card) = choice.unwrap_or_else(|| {
            let last = self.cards.last();
            let new = last.is_none_or(|c| c.objects.len() >= OBJECTS)
                || matches!(s.kind.as_str(), "plan" | "branch" | "patch");
            let c = if new {
                self.fresh(&self.facts[&s.source].label)
            } else {
                last.cloned().unwrap_or_default()
            };
            (new, c)
        });
        if !card
            .objects
            .iter()
            .any(|o| o.source.as_ref() == Some(&s.source))
            && !(s.kind == "note" && accepted && card.objects.iter().any(|o| o.illustration))
        {
            card.objects.push(BoardObject {
                id: format!("fact_{}", s.source),
                source: Some(s.source.clone()),
                shape: "rect".into(),
                ..Default::default()
            });
        }
        if new {
            self.cards.push(card);
        } else if let Some(dest) = self.cards.last_mut() {
            *dest = card;
        }
        self.dirty.insert(self.cards.len() - 1);
        self.changed = true;
        accepted
    }

    fn fresh(&self, title: &str) -> BoardCard {
        BoardCard {
            id: format!("c{}", self.cards.len() + 1),
            title: clean(title, TITLE),
            ..Default::default()
        }
    }

    fn check(&self, s: &Step, d: Decision) -> Option<(bool, BoardCard)> {
        if d.step_id != s.id || d.evidence_ids != [s.evidence.clone()] || d.operations.len() > OPS {
            return None;
        }
        if d.operations.is_empty() && s.kind == "note" {
            return None;
        }
        let new = match d.action.as_str() {
            "new" => true,
            "extend" => false,
            _ => return None,
        };
        let mut c = if new {
            let t = d.title.as_deref()?;
            if !safe_label(t, TITLE) || t.trim().is_empty() {
                return None;
            }
            self.fresh(t)
        } else {
            self.cards.last()?.clone()
        };
        let mut allowed = BTreeSet::new();
        if s.kind != "note" {
            allowed.insert(s.source.as_str());
        }
        if let Some(last) = self.cards.last() {
            allowed.extend(last.objects.iter().filter_map(|o| o.source.as_deref()));
        }
        for (a, b, _) in &self.relations {
            if a == &s.source || b == &s.source {
                allowed.insert(a);
                allowed.insert(b);
            }
        }
        for op in d.operations {
            apply(&mut c, op, &allowed, &self.relations)?;
        }
        if c.objects.is_empty()
            || c.objects.len()
                + usize::from(
                    !c.objects
                        .iter()
                        .any(|o| o.source.as_ref() == Some(&s.source)),
                )
                > OBJECTS
            || c.edges.len() > OPS
        {
            return None;
        }
        Some((new, c))
    }
}

fn fact(label: &str, status: &str, detail: String) -> BoardFact {
    let label = clean(label, LABEL);
    BoardFact {
        id: String::new(),
        label: if label.is_empty() {
            "执行动作".into()
        } else {
            label
        },
        status: status.into(),
        detail: clean(&detail, DETAIL),
        patch_id: None,
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Decision {
    pub step_id: String,
    action: String,
    title: Option<String>,
    evidence_ids: Vec<String>,
    operations: Vec<Operation>,
}

type Anchor = BTreeMap<String, String>;
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Operation {
    Add {
        id: String,
        shape: String,
        source: Option<String>,
        role: Option<String>,
        label: Option<String>,
        parent: Option<String>,
        layout: Option<String>,
        tone: Option<String>,
        at: Option<Anchor>,
        aspect: Option<Vec<u16>>,
        x: Option<u16>,
        y: Option<u16>,
        segments: Option<Vec<Vec<Value>>>,
    },
    Update {
        ids: Vec<String>,
        tone: Option<String>,
        label: Option<String>,
        visible: Option<bool>,
        at: Option<Anchor>,
    },
    Connect {
        id: String,
        from: String,
        to: String,
        relation: String,
    },
}

fn unique(c: &BoardCard, id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && !id.starts_with("fact_")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        && !c.objects.iter().any(|o| o.id == id)
        && !c.edges.iter().any(|o| o.id == id)
}
fn object<'a>(c: &'a BoardCard, id: &str) -> Option<&'a BoardObject> {
    c.objects.iter().find(|o| o.id == id)
}
fn anchor(c: &BoardCard, id: &str, a: &Anchor, parent: Option<&str>) -> Option<()> {
    if a.len() != 1 {
        return None;
    }
    let (k, v) = a.first_key_value()?;
    if !matches!(k.as_str(), "left_of" | "right_of" | "above" | "below") {
        return None;
    }
    let mut next = object(c, v)?;
    if next.parent.as_deref() != parent {
        return None;
    }
    loop {
        if next.id == id {
            return None;
        }
        match next.at.values().next() {
            None => return Some(()),
            Some(target) => next = object(c, target)?,
        }
    }
}
fn valid_tone(t: &str) -> Option<()> {
    matches!(t, "normal" | "accent" | "muted").then_some(())
}

fn apply(
    c: &mut BoardCard,
    op: Operation,
    allowed: &BTreeSet<&str>,
    relations: &BTreeSet<(String, String, String)>,
) -> Option<()> {
    match op {
        Operation::Add {
            id,
            shape,
            source,
            role,
            label,
            parent,
            layout,
            tone,
            at,
            aspect,
            x,
            y,
            segments,
        } => {
            if !unique(c, &id)
                || !matches!(
                    shape.as_str(),
                    "rect" | "ellipse" | "diamond" | "text" | "path" | "group"
                )
            {
                return None;
            }
            let mut illustration = match role.as_deref() {
                Some("illustration") => true,
                None => false,
                _ => return None,
            };
            let mut plane = false;
            if let Some(p) = &parent {
                let mut group = object(c, p)?;
                if group.shape != "group" {
                    return None;
                }
                plane = group.layout == "plane";
                illustration |= group.illustration;
                let mut depth = 1;
                while let Some(parent) = &group.parent {
                    group = object(c, parent)?;
                    depth += 1;
                }
                if depth >= DEPTH {
                    return None;
                }
            }
            let label = label.unwrap_or_default();
            if !safe_label(&label, LABEL) {
                return None;
            }
            if let Some(alias) = &source {
                if illustration
                    || !allowed.contains(alias.as_str())
                    || !label.is_empty()
                    || matches!(shape.as_str(), "group" | "path")
                    || c.objects.iter().any(|o| o.source.as_ref() == Some(alias))
                {
                    return None;
                }
            } else if !illustration && (shape != "group" || !label.is_empty()) {
                return None;
            }
            let layout = layout.unwrap_or_else(|| {
                if shape == "group" {
                    "row".into()
                } else {
                    String::new()
                }
            });
            if (shape == "group" && !matches!(layout.as_str(), "row" | "column" | "grid" | "plane"))
                || (shape != "group" && !layout.is_empty())
            {
                return None;
            }
            let aspect = aspect.unwrap_or_default();
            if !aspect.is_empty()
                && (layout != "plane"
                    || aspect.len() != 2
                    || aspect.iter().any(|n| *n == 0 || *n > 1000))
            {
                return None;
            }
            if x.is_some() != y.is_some()
                || x.is_some() && (!plane || at.is_some())
                || x.is_some_and(|v| v > 1000)
                || y.is_some_and(|v| v > 1000)
            {
                return None;
            }
            if let Some(a) = &at {
                anchor(c, &id, a, parent.as_deref())?;
            }
            let mut path = vec![];
            if shape == "path" {
                let segments = segments?;
                if !plane || segments.is_empty() || segments.len() > PATH {
                    return None;
                }
                for segment in segments {
                    let op = segment.first()?.as_str()?;
                    if path.is_empty() && op != "M" {
                        return None;
                    }
                    let count = match op {
                        "M" | "L" => 2,
                        "C" => 6,
                        "Z" => 0,
                        _ => return None,
                    };
                    if segment.len() != count + 1 {
                        return None;
                    }
                    let points = segment[1..]
                        .iter()
                        .map(|p| p.as_u64().filter(|v| *v <= 1000).map(|v| v as u16))
                        .collect::<Option<_>>()?;
                    path.push(BoardSegment {
                        op: op.into(),
                        points,
                    });
                }
            } else if segments.is_some() {
                return None;
            }
            let tone = tone.unwrap_or_else(|| "normal".into());
            valid_tone(&tone)?;
            c.objects.push(BoardObject {
                id,
                shape,
                label,
                source,
                parent,
                illustration,
                layout,
                tone,
                hidden: false,
                at: at.unwrap_or_default(),
                x,
                y,
                aspect,
                segments: path,
            });
        }
        Operation::Update {
            ids,
            tone,
            label,
            visible,
            at,
        } => {
            if ids.is_empty() || ids.len() > OBJECTS {
                return None;
            }
            if let Some(t) = &tone {
                valid_tone(t)?;
            }
            let marker = label.is_some() || at.is_some() || visible.is_some();
            if marker && ids.len() != 1 {
                return None;
            }
            for id in ids {
                let o = object(c, &id)?;
                if marker && (!o.illustration || o.shape != "text") {
                    return None;
                }
                if let Some(a) = &at {
                    anchor(c, &id, a, o.parent.as_deref())?;
                }
                let o = c.objects.iter_mut().find(|o| o.id == id)?;
                if let Some(t) = &tone {
                    o.tone = t.clone();
                }
                if let Some(t) = &label {
                    if !safe_label(t, LABEL) {
                        return None;
                    }
                    o.label = t.clone();
                }
                if let Some(a) = &at {
                    o.at = a.clone();
                    o.x = None;
                    o.y = None;
                }
                if let Some(v) = visible {
                    o.hidden = !v;
                }
            }
        }
        Operation::Connect {
            id,
            from,
            to,
            relation,
        } => {
            if !unique(c, &id) || from == to {
                return None;
            }
            let a = object(c, &from)?;
            let b = object(c, &to)?;
            let ok = match (a.illustration, b.illustration) {
                (true, true) => matches!(
                    relation.as_str(),
                    "flow" | "target" | "depends_on" | "sequence" | "illustrates"
                ),
                (false, false) => {
                    relations.contains(&(a.source.clone()?, b.source.clone()?, relation.clone()))
                }
                _ => relation == "illustrates" && (a.source.is_some() || b.source.is_some()),
            };
            if !ok {
                return None;
            }
            c.edges.push(BoardEdge {
                id,
                from,
                to,
                relation,
            });
        }
    }
    Some(())
}
