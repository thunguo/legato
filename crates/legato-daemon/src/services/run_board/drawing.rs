//! Native Codex drawing is owned by the run, never by the watchers.
//! Only the existing writer mutates a scene. Inference runs outside its select loop.
use super::*;
use crate::execution::AgentRegistry;
use crate::infra::event_bus::BOARD_DETAIL_MAX_BYTES;
use drawing_agent::DrawingAgent;
use legato_gateway::GatewayRuntime;
use legato_protocol::{Run, RunActivityKind as Kind, RunShape};
use model::clean;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

pub(crate) struct Runtime {
    tx: Sender,
    agents: Arc<AgentRegistry>,
    gateway: Arc<GatewayRuntime>,
    cooldown: Duration,
}
impl Runtime {
    pub(crate) fn new(
        tx: Sender,
        agents: Arc<AgentRegistry>,
        gateway: Arc<GatewayRuntime>,
        home: &std::path::Path,
    ) -> Self {
        Self {
            tx,
            agents,
            gateway,
            cooldown: draw_cooldown(home),
        }
    }
}

// Bound the size *in transit* too, without ever waiting in the working agent.
pub(crate) fn connect_inputs(publisher: &EventPublisher, worker: Sender) {
    let space = Arc::new(tokio::sync::Semaphore::new(DRAW_INPUTS));
    publisher.connect_boards(move |run, signal| {
        let slot = match signal {
            BoardInput::Detail { .. } | BoardInput::Public { .. } => {
                let Ok(permit) = space.clone().try_acquire_owned() else {
                    return;
                };
                Some(permit)
            }
            _ => None,
        };
        let _ = worker.send(Command::Input(run.into(), signal, slot));
    });
}

pub(super) struct Source {
    pub node: String,
    pub attempt: i64,
    pub options: DrawingOptions,
}

#[derive(Default)]
pub(super) struct Drawing {
    agent: Option<DrawingAgent>,
    source: Option<Source>,
    previous: Option<String>,
    // Small recent window also seeds a new thread after a crash. Results appear
    // here only by ID. Materialize previews at dispatch, never in a snapshot.
    recent: VecDeque<Value>,
    pending: usize,
    due: Option<Instant>,
    details: VecDeque<(String, String)>,
    bytes: usize,
    // Only uncorrected diagnostics survive until the next repair input.
    errors: BTreeMap<String, String>,
    retries: u8,
    final_input: Option<Value>,
    deadline: Option<Instant>,
    final_call: bool,
}

impl Drawing {
    fn push(&mut self, event: Value, trigger: bool) {
        if self.recent.back() == Some(&event) {
            return;
        }
        if self.recent.len() >= DRAW_INPUTS {
            self.recent.pop_front();
        }
        self.recent.push_back(event);
        self.pending = (self.pending + 1).min(DRAW_INPUTS);
        if trigger {
            self.due.get_or_insert_with(|| Instant::now() + MERGE);
        }
    }

    fn matches(&self, node: &str, attempt: i64) -> bool {
        self.source
            .as_ref()
            .is_some_and(|s| s.node == node && s.attempt == attempt)
    }

    fn activity(&mut self, a: &legato_protocol::RunActivityEvent) {
        if !self.matches(&a.node_id, a.attempt_epoch.unwrap_or_default()) {
            return;
        }
        let title = clean(a.tool_title.as_deref().unwrap_or(&a.label), 180);
        match a.kind {
            Kind::ToolStarted | Kind::ToolFinished => {
                let started = a.kind == Kind::ToolStarted;
                let mut v = json!({"action":title,"status":a.status,"call_id":a.tool_call_id});
                if let Some(id) = &a.tool_call_id
                    && !started
                    && let Some(index) = self
                        .recent
                        .iter()
                        .rposition(|v| v["call_id"] == *id && v["status"] == "running")
                    && let Some(old) = self.recent.remove(index)
                {
                    if a.tool_title.is_none() {
                        v["action"] = old["action"].clone();
                    }
                    if index + self.pending > self.recent.len() {
                        self.pending = self.pending.saturating_sub(1);
                    }
                }
                // A descriptive title can explain a long first action before any
                // output arrives. Generic tool names stay in the live strip.
                let named_first = started
                    && self.agent.is_none()
                    && self.recent.is_empty()
                    && a.tool_title.is_some()
                    && !title.is_empty();
                self.push(v, !started || named_first);
            }
            Kind::PlanUpdated => self.push(
                json!({"plan":clean(a.detail.as_deref().unwrap_or(""),1000)}),
                true,
            ),
            Kind::FileChanged => self.push(
                json!({"modified":model::basename(a.path.as_deref().unwrap_or(""))}),
                true,
            ),
            _ => {}
        }
    }

    fn cache(&mut self, call: String, text: String) {
        if call.is_empty()
            || call.len() > 256
            || text.is_empty()
            || text.len() > BOARD_DETAIL_MAX_BYTES
        {
            return;
        }
        if let Some(i) = self.details.iter().position(|(id, _)| id == &call)
            && let Some((id, old)) = self.details.remove(i)
        {
            self.bytes -= id.len() + old.len();
        }
        self.bytes += call.len() + text.len();
        self.details.push_back((call.clone(), text));
        while self.bytes > DRAW_CACHE_BYTES || self.details.len() > DRAW_INPUTS * 2 {
            if let Some((id, value)) = self.details.pop_front() {
                self.bytes -= id.len() + value.len();
            }
        }
        // The durable activity and private result can arrive in either order.
        if !self
            .recent
            .iter()
            .rev()
            .take(self.pending)
            .any(|v| v["call_id"] == call)
        {
            self.push(json!({"call_id":call,"result_available":true}), true);
        }
        self.due.get_or_insert_with(|| Instant::now() + MERGE);
    }

    fn detail(&self, id: &str) -> Option<&str> {
        self.details
            .iter()
            .rev()
            .find(|(key, _)| key == id)
            .map(|(_, v)| v.as_str())
    }

    fn input(&mut self, ctx: &Context, board: &Board) -> String {
        let fresh = self.agent.is_none();
        let count = if fresh {
            self.recent.len()
        } else {
            self.pending
        };
        let mut events = Vec::new();
        let mut budget = INPUT;
        let mut seen = std::collections::HashSet::new();
        for v in self.recent.iter().rev().take(count) {
            if budget == 0 {
                break;
            }
            let mut item = v.clone();
            if let Some(id) = v["call_id"].as_str()
                && seen.insert(id)
                && let Some(body) = self.detail(id)
            {
                let mut chars = body.chars();
                let mut preview = chars.by_ref().take(DRAW_PREVIEW).collect::<String>();
                if chars.next().is_some() {
                    let half = DRAW_PREVIEW / 2;
                    let tail: Vec<_> = body.chars().rev().take(half).collect();
                    preview = preview
                        .chars()
                        .take(half)
                        .chain(['…'])
                        .chain(tail.into_iter().rev())
                        .collect();
                    item["truncated"] = json!(true);
                }
                item["result"] = json!(preview);
            }
            budget = budget.saturating_sub(item.to_string().chars().count());
            events.push(item);
        }
        events.reverse();
        self.pending = 0;
        self.due = None;
        let mut payload = json!({"user_goal":ctx.goal,"latest_user_update":ctx.steer,"events":events,"run_status":board.status,
            "first_picture":board.scene.is_none(),"final":self.final_input});
        if fresh {
            payload["previous_answer_for_reference_only"] = json!(self.previous);
        }
        if fresh || self.retries != 0 || !self.errors.is_empty() {
            payload["current_board"] = json!(board.scene);
        }
        if self.retries > 0 && self.errors.is_empty() {
            // Avoid repeating an oversized or stalled final attempt verbatim.
            payload["errors"] = json!([{"path":"patch","reason":
                "上一次生成未完成。先用一条简短增量提交关键结论或数据，再补必要图形。压缩冗长代码，保留已有的有效内容。"}]);
        } else if !self.errors.is_empty() {
            payload["errors"] = Value::Array(
                self.errors
                    .iter()
                    .map(|(path, reason)| json!({"path":path,"reason":reason}))
                    .collect(),
            );
        }
        payload.to_string()
    }
}

impl Session {
    pub(super) fn setup_native(
        &mut self,
        db: &Store,
        r: &Run,
        opts: legato_protocol::RunStartParams,
    ) -> DbResult<()> {
        self.board.native_board = true;
        self.board.board_enabled |= opts.board_enabled == Some(true);
        let was_active = self.board.drawing_state == Some(DrawingState::Active);
        self.board.observe(&PushEvent::RunUpdated(r.clone()), false);
        if !self.board.board_enabled
            || self.board.drawing_state == Some(DrawingState::Finished)
            || (r.status.is_terminal()
                && !was_active
                && self.board.drawing_state != Some(DrawingState::Finalizing))
        {
            return Ok(());
        }
        self.board
            .drawing
            .get_or_insert_with(|| opts.drawing.unwrap_or_default());
        let (goal, steer) = db.board_inputs(&r.id)?;
        self.ctx.goal = clean(goal.as_deref().unwrap_or_default(), 4000);
        self.ctx.steer = clean(steer.as_deref().unwrap_or_default(), 2000);
        let mut d = Drawing::default();
        if let Some(n) = db
            .list_run_nodes_for_run(&r.id)?
            .into_iter()
            .find(|n| n.node_key == "answer" && n.agent_id.as_deref() == Some("codex"))
        {
            let sel = opts.agents.first();
            d.source = Some(Source {
                node: n.id,
                attempt: n.attempt_epoch,
                options: DrawingOptions {
                    model: n.model.or_else(|| sel.and_then(|s| s.model.clone())),
                    binding: sel.and_then(|s| s.binding_override.clone()),
                    reasoning_effort: None,
                },
            });
        }
        d.previous = db.previous_board_answer(&r.id)?.map(|v| clean(&v, 1200));
        // A mid-run opt-in can only replay durable facts. Do not resurrect raw streams.
        let mut cursor = 0;
        while cursor < self.seq {
            let page = db.board_history(&r.id, cursor, self.seq)?;
            for event in page.events {
                if let PushEvent::RunActivity(a) = event {
                    d.activity(&a)
                }
            }
            cursor = page.through;
        }
        self.drawing = Some(d);
        self.native_status(r);
        Ok(())
    }

    fn native_status(&mut self, r: &Run) {
        if r.run_epoch < self.board.epoch {
            return;
        }
        self.board.observe(&PushEvent::RunUpdated(r.clone()), false);
        let Some(d) = self.drawing.as_mut() else {
            return;
        };
        match r.status {
            RunStatus::Cancelled => self.end_drawing(None),
            RunStatus::Succeeded | RunStatus::Failed => {
                if d.final_input.is_some() {
                    return;
                }
                d.final_input = Some(
                    json!({"answer":r.summary_md.as_deref().map(|s|model::clean_answer(s,INPUT)),
                    "failure":r.error_detail.as_deref().map(|s|clean(s,1000))}),
                );
                // No regular turn may write after the run has completed.
                self.board.drawing_state = Some(DrawingState::Finalizing);
                self.board.changed = true;
                d.retries = 0;
                d.deadline = None;
                if let Some(task) = self.task.take() {
                    task.abort();
                }
                self.next = None;
            }
            RunStatus::Interrupted => {
                if let Some(task) = self.task.take() {
                    task.abort();
                }
                d.agent = None;
                d.deadline = None;
            }
            _ => {
                if self.board.drawing_state.is_none() {
                    self.board.drawing_state = Some(DrawingState::Active);
                    self.board.changed = true;
                }
            }
        }
    }
    fn live_input(&mut self, text: &str) {
        let Some(d) = self.drawing.as_mut() else {
            return;
        };
        if d.final_input.is_some() || self.board.status != RunStatus::Running {
            return;
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.ctx.steer = clean(text, 2000);
        d.deadline = None;
        d.retries = 0;
        d.errors.clear();
        d.push(json!({"user_updated":true}), true);
        d.due = Some(Instant::now());
        self.next = None;
    }

    fn end_drawing(&mut self, error: Option<String>) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
        self.drawing = None;
        self.next = None;
        self.board.drawing_state = Some(DrawingState::Finished);
        self.board.drawing_error = error;
        self.board.changed = true;
    }
    pub(super) fn source(&mut self, src: Source) {
        let Some(d) = self.drawing.as_mut() else {
            return;
        };
        if let Some(old) = &d.source {
            if d.final_input.is_some() && old.attempt != src.attempt {
                return;
            }
            if old.node != src.node || old.attempt > src.attempt {
                return;
            }
            if old.attempt < src.attempt {
                if let Some(task) = self.task.take() {
                    task.abort();
                }
                let previous = d.previous.take();
                *d = Drawing {
                    previous,
                    ..Default::default()
                };
                self.next = None;
            }
        }
        d.source = Some(src);
    }
    pub(super) fn draw_due(&self) -> Option<Instant> {
        if self.task.is_some() || self.retry.is_some() {
            return None;
        }
        let d = self.drawing.as_ref()?;
        if d.final_input.is_some() {
            return Some(Instant::now());
        }
        if self.board.status != RunStatus::Running {
            return None;
        }
        let due = d.due?;
        Some(self.next.map_or(due, |next| next.max(due)))
    }

    fn can_write(&self, id: tokio::task::Id) -> bool {
        self.task.as_ref().is_some_and(|t| t.id() == id)
            && self.drawing.as_ref().is_some_and(|d| {
                d.deadline.is_some_and(|end| Instant::now() < end)
                    && if d.final_call {
                        self.board.drawing_state == Some(DrawingState::Finalizing)
                    } else {
                        self.board.status == RunStatus::Running
                            && self.board.drawing_state == Some(DrawingState::Active)
                    }
            })
    }
}

pub(super) struct DrawAnswer {
    run: String,
    result: Result<DrawingAgent, String>,
}

impl Session {
    pub(super) fn native_event(&mut self, e: &PushEvent) {
        match e {
            PushEvent::RunUpdated(r) => self.native_status(r),
            PushEvent::RunNodeUpdated(n)
                if n.node_key == "answer" && n.agent_id.as_deref() == Some("codex") =>
            {
                let Some(d) = self.drawing.as_ref() else {
                    return;
                };
                if d.source
                    .as_ref()
                    .is_none_or(|s| n.attempt_epoch > s.attempt)
                {
                    self.source(Source {
                        node: n.id.clone(),
                        attempt: n.attempt_epoch,
                        options: DrawingOptions {
                            model: n.model.clone(),
                            ..Default::default()
                        },
                    });
                }
            }
            PushEvent::RunActivity(a) => {
                if let Some(d) = &mut self.drawing {
                    d.activity(a);
                }
            }
            _ => {}
        }
    }

    pub(super) fn start_draw(&mut self, rt: &Runtime, jobs: &mut JoinSet<DrawAnswer>) {
        let Some(d) = self.drawing.as_mut() else {
            return;
        };
        let Some(src) = d.source.as_ref() else {
            self.end_drawing(Some("drawing_failed".into()));
            return;
        };
        let mut opts = self.board.drawing.clone().unwrap_or_default();
        if opts.binding.is_none() {
            opts.binding = src.options.binding.clone();
        }
        if opts.model.is_none() && opts.binding == src.options.binding {
            opts.model = src.options.model.clone();
        }
        let Some(binary) = rt
            .agents
            .binary_path_for("codex")
            .filter(|_| rt.agents.is_live_cli_enabled())
        else {
            self.end_drawing(Some("model_unavailable".into()));
            return;
        };
        let input = d.input(&self.ctx, &self.board);
        let agent = d.agent.take();
        let run = self.board.run_id.clone();
        let worker = rt.tx.clone();
        let gateway = rt.gateway.clone();
        let now = Instant::now();
        let deadline = now + DRAW_TIMEOUT;
        d.deadline = Some(deadline);
        d.final_call = d.final_input.is_some();
        self.next = Some(now + rt.cooldown);
        self.task = Some(jobs.spawn(async move {
            let result = tokio::time::timeout_at(deadline, async {
                let mut agent = match agent {
                    Some(v) => v,
                    None => DrawingAgent::launch(&binary, &opts, Some(&gateway)).await?,
                };
                agent.turn(&worker, &run, &input).await?;
                Ok(agent)
            })
            .await
            .unwrap_or_else(|_| Err("drawing_timeout".into()));
            DrawAnswer { run, result }
        }));
    }

    fn drawn(&mut self, result: Result<(), String>) {
        self.task = None;
        let Some(d) = self.drawing.as_mut() else {
            return;
        };
        d.deadline = None;
        let has_scene = self.board.scene.is_some();
        let mut error = match result {
            Ok(()) => {
                if !d.errors.is_empty() {
                    Some("drawing_rejected".to_owned())
                } else if !has_scene {
                    Some("empty_drawing".to_owned())
                } else {
                    None
                }
            }
            Err(err) => Some(err),
        };
        // One budget per drawing, shared by final generation failures and corrections.
        // Preserve the worker's pending evidence until the repair actually starts.
        let retry = match error.as_deref() {
            Some("drawing_rejected") => true,
            Some("empty_drawing" | "drawing_failed" | "drawing_timeout") => {
                d.final_call || !d.errors.is_empty()
            }
            _ => false,
        };
        if retry && d.retries < DRAW_RETRIES {
            d.retries += 1;
            d.due = Some(Instant::now());
            self.next = None;
            return;
        }
        if error.is_some() && has_scene && (d.retries != 0 || !d.errors.is_empty()) {
            error = Some("partial_drawing".into());
        }
        if !d.errors.is_empty() {
            // Discard a thread whose perceived scene is still different from the committed one.
            d.agent = None;
            d.errors.clear();
        }
        d.retries = 0;
        if d.final_call || error.as_deref() == Some("model_unavailable") {
            self.end_drawing(error);
        } else if self.board.drawing_error != error {
            self.board.drawing_error = error;
            self.board.changed = true;
        }
    }
}

impl Worker {
    pub(super) async fn input(&mut self, id: &str, signal: BoardInput) {
        match signal {
            BoardInput::Start => {
                if !self.sessions.contains_key(id) && self.load(id).await.is_err() {
                    self.publisher.mark_board(id, false);
                    return;
                }
                self.flush(id).await;
            }
            BoardInput::Steer(text) => {
                if let Some(s) = self.sessions.get_mut(id) {
                    s.live_input(&text);
                }
            }
            BoardInput::Model {
                node,
                attempt,
                options,
            } => {
                let src = Source {
                    node,
                    attempt,
                    options,
                };
                if let Some(s) = self.sessions.get_mut(id).filter(|s| s.drawing.is_some()) {
                    s.source(src);
                } else {
                    self.sources.insert(id.to_owned(), src);
                }
            }
            BoardInput::Public {
                node,
                attempt,
                text,
            } => {
                if let Some(d) = self
                    .sessions
                    .get_mut(id)
                    .and_then(|s| s.drawing.as_mut())
                    .filter(|d| d.matches(&node, attempt))
                {
                    let text = clean(&text, 2000);
                    if !text.is_empty() {
                        d.push(json!({"progress":text}), true);
                    }
                }
            }
            BoardInput::Detail {
                node,
                attempt,
                call,
                text,
            } => {
                if let Some(d) = self
                    .sessions
                    .get_mut(id)
                    .and_then(|s| s.drawing.as_mut())
                    .filter(|d| d.matches(&node, attempt))
                {
                    d.cache(call, text);
                }
            }
        }
    }

    pub(super) async fn enable(
        &mut self,
        p: RunBoardEnableParams,
    ) -> Result<RunBoardWatchResult, RpcError> {
        let id = p.run_id;
        if self
            .sessions
            .get(&id)
            .is_none_or(|s| !s.board.board_enabled)
        {
            let key = id.clone();
            let mut session = self
                .db
                .run_read(move |db| {
                    let r = db.get_run(&key)?;
                    if r.shape != RunShape::Single
                        || r.primary_agent_id.as_deref() != Some("codex")
                        || r.status != RunStatus::Running
                    {
                        return Err(legato_db::DbError::Conflict(
                            "expected a running Codex task".into(),
                        ));
                    }
                    let mut s = Session::load(db, &key)?;
                    if !s.board.native_board || s.board.status != RunStatus::Running {
                        return Err(legato_db::DbError::Conflict(
                            "no active native board".into(),
                        ));
                    }
                    if !s.board.board_enabled {
                        let mut opts = db.run_context(&key)?.unwrap_or_default();
                        opts.board_enabled = Some(true);
                        opts.drawing = p.drawing;
                        s.setup_native(db, &r, opts)?;
                        if let Some(d) = s.drawing.as_mut().filter(|d| !d.recent.is_empty()) {
                            d.due = Some(Instant::now() + MERGE);
                        }
                    }
                    Ok(s)
                })
                .await?;
            if let Some(src) = self.sources.remove(&id) {
                session.source(src);
            }
            if let Some(old) = self.sessions.get_mut(&id) {
                session.watchers = std::mem::take(&mut old.watchers);
            }
            self.sessions.insert(id.clone(), session);
            self.publisher.mark_board(&id, true);
        }
        let s = self
            .sessions
            .get_mut(&id)
            .ok_or_else(|| RpcError::new(ErrorCode::NotFound, "unknown run"))?;
        if s.board.status != RunStatus::Running {
            return Err(RpcError::new(ErrorCode::Conflict, "not running"));
        }
        s.save(&self.db).await?;
        Ok(RunBoardWatchResult {
            board: Some(s.board.view(s.revision, true)),
        })
    }

    pub(super) fn detail(
        &self,
        id: &str,
        task: tokio::task::Id,
        call: &str,
    ) -> Result<Value, String> {
        let s = self
            .sessions
            .get(id)
            .filter(|s| s.can_write(task))
            .ok_or("inactive_board")?;
        let value = s
            .drawing
            .as_ref()
            .and_then(|d| d.detail(call))
            .ok_or("detail_unavailable")?;
        Ok(json!({"call_id":call,"result":value}))
    }

    pub(super) async fn draw(
        &mut self,
        id: &str,
        task: tokio::task::Id,
        patch: Result<Value, String>,
    ) -> Result<u64, String> {
        let s = self
            .sessions
            .get_mut(id)
            .filter(|s| s.can_write(task))
            .ok_or("inactive_board")?;
        let d = s.drawing.as_ref().ok_or("inactive_board")?;
        let src = d.source.as_ref().ok_or("stale_attempt")?;
        let writer = (src.node.clone(), src.attempt, d.final_call);
        // Clear diagnostics only after a successful write covering that specific field.
        // An unrelated successful component must not mask a rejected one.
        let repaired: Vec<_> = d
            .errors
            .keys()
            .filter(|path| {
                patch.as_ref().is_ok_and(|p| {
                    if path.as_str() == "patch" {
                        return d.retries > 0;
                    }
                    path.split('.').try_fold(p, |v, key| v.get(key)).is_some()
                })
            })
            .cloned()
            .collect();
        let next = match patch.and_then(|p| scene::merge(s.board.scene.as_ref(), p)) {
            Ok(next) => next,
            Err(err) => {
                let (path, reason) = err.split_once(": ").unwrap_or(("patch", &err));
                if let Some(d) = s.drawing.as_mut()
                    && d.errors.len() < DRAW_MAX_ERRORS
                {
                    d.errors.insert(path.to_owned(), reason.to_owned());
                }
                return Err(if s.board.scene.is_some() {
                    "partial_drawing"
                } else {
                    "drawing_rejected"
                }
                .into());
            }
        };
        let previous = s.board.scene.replace(next);
        let old_error = s.board.drawing_error.take();
        let changed = std::mem::replace(&mut s.board.changed, true);
        if let Err(err) = s.persist(&self.db, Some(writer)).await {
            s.board.scene = previous;
            s.board.changed = changed;
            s.board.drawing_error = old_error;
            return Err(match err {
                legato_db::DbError::Conflict(_) => "stale_attempt",
                _ => "save_failed",
            }
            .into());
        }
        if let Some(d) = s.drawing.as_mut() {
            for path in repaired {
                d.errors.remove(&path);
            }
        }
        Ok(s.revision)
    }

    pub(super) async fn finish_draw(
        &mut self,
        result: Result<(tokio::task::Id, DrawAnswer), tokio::task::JoinError>,
    ) {
        let (task, run, result) = match result {
            Ok((task, a)) => (task, a.run, a.result),
            Err(err) => {
                let Some((id, _)) = self
                    .sessions
                    .iter()
                    .find(|(_, s)| s.task.as_ref().is_some_and(|t| t.id() == err.id()))
                else {
                    return;
                };
                (err.id(), id.clone(), Err("drawing_failed".into()))
            }
        };
        if let Some(s) = self
            .sessions
            .get_mut(&run)
            .filter(|s| s.task.as_ref().is_some_and(|t| t.id() == task))
        {
            let outcome = result.map(|agent| {
                if let Some(d) = s.drawing.as_mut() {
                    d.agent = Some(agent);
                }
            });
            s.drawn(outcome);
            self.flush(&run).await;
        }
    }
}

#[cfg(test)]
mod tests;
