//! A passive observer. Only this worker changes board state; model tasks own input copies.
mod board;
mod config;
mod model;

use crate::infra::{EventPublisher, SmallModel};
use board::{Board, Decision};
use config::*;
use legato_db::{BoardRecord, DbResult, Store};
use legato_protocol::{
    BoardView, ErrorCode, MessageRole, PushEvent, RoomSenderKind, RpcError, RunBoardWatchParams,
    RunBoardWatchResult, RunStatus,
};
use model::Context;
use std::{collections::HashMap, sync::Arc};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    task::{AbortHandle, JoinSet},
    time::Instant,
};
use uuid::Uuid;

type Tx = mpsc::UnboundedSender<BoardView>;
pub(crate) type Sender = mpsc::UnboundedSender<Command>;
pub(crate) enum Command {
    Watch(
        Uuid,
        Tx,
        RunBoardWatchParams,
        oneshot::Sender<Result<RunBoardWatchResult, RpcError>>,
    ),
    Disconnect(Uuid),
}
pub(crate) struct Connection {
    id: Uuid,
    worker: Sender,
    updates: Tx,
}
impl Connection {
    pub(crate) fn new(worker: Sender, updates: Tx) -> Self {
        Self {
            id: Uuid::new_v4(),
            worker,
            updates,
        }
    }
    pub(crate) async fn watch(
        &self,
        p: RunBoardWatchParams,
    ) -> Result<RunBoardWatchResult, RpcError> {
        let (tx, rx) = oneshot::channel();
        let unavailable = || RpcError::new(ErrorCode::DaemonUnavailable, "whiteboard unavailable");
        self.worker
            .send(Command::Watch(self.id, self.updates.clone(), p, tx))
            .map_err(|_| unavailable())?;
        rx.await.map_err(|_| unavailable())?
    }
}
impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.worker.send(Command::Disconnect(self.id));
    }
}

#[derive(Default)]
struct Session {
    board: Board,
    ctx: Context,
    watchers: HashMap<Uuid, Tx>,
    seq: u64,
    revision: u64,
    room: Option<String>,
    task: Option<AbortHandle>,
    next: Option<Instant>,
    retry: Option<Instant>,
}
struct Answer {
    run: String,
    card: Option<String>,
    steps: Vec<String>,
    decisions: Vec<Option<Decision>>,
}

impl Session {
    fn visible(&self) -> bool {
        !self.watchers.is_empty() && self.board.status == RunStatus::Running
    }
    fn stop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
        self.board.drain_local();
        self.ctx.reset_streams();
    }
    fn apply(&mut self, event: &PushEvent, allow: bool) {
        let active = allow && self.visible();
        match event {
            PushEvent::RunUpdated(r)
                if r.run_epoch >= self.board.epoch
                    && (r.run_epoch > self.board.epoch || r.status != RunStatus::Running) =>
            {
                self.stop()
            }
            PushEvent::RunNodeUpdated(n)
                if self
                    .board
                    .attempts
                    .get(&n.id)
                    .is_some_and(|v| *v < (n.attempt_epoch, n.attempt_count)) =>
            {
                self.stop()
            }
            PushEvent::DiscussionUpdated(room) => self.room = Some(room.id.clone()),
            PushEvent::RoomMessageCreated(m) if m.seq > self.board.room_seq => {
                self.board.room_seq = m.seq;
                if m.sender_kind == RoomSenderKind::Human {
                    self.stop();
                    self.ctx.steer = model::clean(&m.content_md, GOAL);
                } else if m.sender_kind != RoomSenderKind::System {
                    self.ctx
                        .public(&mut self.board, &m.room_id, &m.content_md, active);
                }
            }
            PushEvent::MessageCreated(m) if m.role == MessageRole::Assistant => {
                self.ctx.public(
                    &mut self.board,
                    m.node_id.as_deref().unwrap_or_default(),
                    &m.content_md,
                    active,
                );
            }
            _ => {}
        }
        self.board.observe(event, active);
        self.ctx.observe(&mut self.board, event, active);
    }

    /// Historical input always settles locally. A normal gap can also contain new live events.
    fn replay(&mut self, db: &Store, through: u64, live: bool) -> DbResult<()> {
        let id = self.board.run_id.clone();
        while self.seq < through {
            let page = db.board_history(&id, self.seq, through)?;
            if page.partial && !self.board.partial {
                self.board.partial = true;
                self.board.changed = true;
            }
            for e in page.events {
                if matches!(e, PushEvent::ThreadStageSummaryChanged(_))
                    && self.ctx.inputs(db.board_inputs(&id)?)
                {
                    self.stop();
                }
                self.apply(&e, live);
            }
            self.seq = page.through;
        }
        Ok(())
    }
    fn load(db: &Store, id: &str) -> DbResult<Self> {
        let run = db.get_run(id)?;
        let mut s = Self::default();
        if let Some(record) = db.load_board(id)? {
            s.seq = record.last_event_seq;
            s.revision = record.revision;
            s.board = serde_json::from_str(&record.snapshot_json)?;
            s.board.drain_local();
        } else {
            s.board.run_id = id.into();
            s.board.changed = true;
        }
        s.ctx.inputs(db.board_inputs(id)?);
        let through = db.max_event_seq()?;
        s.replay(db, through, false)?;
        s.apply(&PushEvent::RunUpdated(run), false);
        for node in db.list_run_nodes_for_run(id)? {
            s.apply(&PushEvent::RunNodeUpdated(node), false);
        }
        for ask in db.board_attention_ids(id)? {
            s.apply(
                &PushEvent::AttentionChanged(db.get_attention_item(&ask)?),
                false,
            );
        }
        for p in db.list_patches_for_run(id)? {
            s.apply(&PushEvent::PatchUpdated(p), false);
        }
        for a in db.list_node_artifacts_for_run(id)? {
            s.apply(&PushEvent::NodeArtifactCreated(a), false);
        }
        if let Some(room) = db.get_discussion_room_by_run(id)? {
            s.room = Some(room.id.clone());
            for msg in db.list_room_messages(&room.id)? {
                s.apply(&PushEvent::RoomMessageCreated(msg), false);
            }
        }
        Ok(s)
    }

    async fn save(&mut self, db: &Store) -> DbResult<()> {
        if !self.board.changed {
            return Ok(());
        }
        let id = self.board.run_id.clone();
        let revision = self.revision + 1;
        let b = BoardRecord {
            revision,
            last_event_seq: self.seq,
            snapshot_json: serde_json::to_string(&self.board)?,
        };
        db.run_write(move |s| s.save_board(&id, &b)).await?;
        self.revision = revision;
        if !self.watchers.is_empty() {
            let view = self.board.view(revision, false);
            self.watchers.retain(|_, tx| tx.send(view.clone()).is_ok());
        }
        self.board.changed = false;
        self.board.dirty.clear();
        self.retry = None;
        Ok(())
    }
    fn deadline(&self) -> Option<Instant> {
        let mut due = self.retry;
        if let Some(s) = self.board.pending.front() {
            let mut time = s.at + DEADLINE;
            if self.visible() && self.task.is_none() {
                time = time.min((s.at + MERGE).max(self.next.unwrap_or(s.at)));
            }
            due = Some(due.map_or(time, |d| d.min(time)));
        }
        due
    }
    fn tick(&mut self, jobs: &mut JoinSet<Answer>, model: Arc<SmallModel>, db: Store) {
        let now = Instant::now();
        if !self.visible() {
            self.stop();
            return;
        }
        while self
            .board
            .pending
            .front()
            .is_some_and(|s| s.at + DEADLINE <= now)
        {
            if let Some(s) = self.board.pending.pop_front() {
                self.board.place(&s, None);
            }
        }
        let Some(first) = self.board.pending.front() else {
            if let Some(task) = self.task.take() {
                task.abort();
            }
            return;
        };
        if self.task.is_some() || first.at + MERGE > now || self.next.is_some_and(|d| d > now) {
            return;
        }
        let Some(input) = self.ctx.input(&self.board) else {
            self.stop();
            return;
        };
        let run = self.board.run_id.clone();
        let steps = self
            .board
            .pending
            .iter()
            .take(BATCH)
            .map(|s| s.id.clone())
            .collect();
        let card = self.board.cards.last().map(|c| c.id.clone());
        self.next = Some(now + COOLDOWN);
        self.task = Some(jobs.spawn(async move {
            let decisions = model::draw(&model, &db, input).await;
            Answer {
                run,
                card,
                steps,
                decisions,
            }
        }));
    }
    fn finish(&mut self, answer: Answer) {
        self.task = None;
        let mut valid =
            self.visible() && self.board.cards.last().map(|c| &c.id) == answer.card.as_ref();
        let mut replies = answer.decisions.into_iter();
        for id in answer.steps {
            let d = replies.next().flatten();
            if self.board.pending.front().is_none_or(|s| s.id != id) {
                valid = false;
                continue;
            }
            if let Some(s) = self.board.pending.pop_front() {
                let use_reply = valid && s.at + DEADLINE > Instant::now();
                valid = self.board.place(&s, d.filter(|_| use_reply));
            }
        }
    }
}

struct Worker {
    sessions: HashMap<String, Session>,
    db: Store,
    model: Arc<SmallModel>,
    jobs: JoinSet<Answer>,
}
impl Worker {
    async fn load(&mut self, id: &str) -> DbResult<()> {
        let k = id.to_owned();
        let session = self.db.run_read(move |db| Session::load(db, &k)).await?;
        self.sessions.insert(id.to_owned(), session);
        Ok(())
    }
    async fn flush(&mut self, id: &str) {
        let Some(s) = self.sessions.get_mut(id) else {
            return;
        };
        if s.retry.is_some_and(|t| t > Instant::now()) {
            return;
        }
        if let Err(err) = s.save(&self.db).await {
            tracing::warn!(%err,"board checkpoint failed");
            if matches!(err, legato_db::DbError::NotFound(_)) {
                s.stop();
                self.sessions.remove(id);
            } else {
                s.retry = Some(Instant::now() + RETRY_WRITE);
            }
        } else if s.watchers.is_empty() && s.board.status.is_terminal() {
            self.sessions.remove(id);
        }
    }

    async fn update_watch(
        &mut self,
        owner: Uuid,
        tx: Tx,
        p: RunBoardWatchParams,
    ) -> Result<RunBoardWatchResult, RpcError> {
        if !p.enabled {
            self.release(owner, Some(&p.run_id)).await;
            return Ok(RunBoardWatchResult { board: None });
        }
        if !self.sessions.contains_key(&p.run_id) {
            self.load(&p.run_id).await?;
        }
        let s = self
            .sessions
            .get_mut(&p.run_id)
            .ok_or_else(|| RpcError::new(ErrorCode::NotFound, "run not found"))?;
        s.save(&self.db).await?;
        s.watchers.insert(owner, tx);
        Ok(RunBoardWatchResult {
            board: Some(s.board.view(s.revision, true)),
        })
    }
    async fn release(&mut self, owner: Uuid, run: Option<&str>) {
        let mut close = vec![];
        for (id, s) in &mut self.sessions {
            if run.is_none_or(|r| r == id)
                && s.watchers.remove(&owner).is_some()
                && s.watchers.is_empty()
            {
                s.stop();
                s.ctx.discard_transient();
                close.push(id.clone());
            }
        }
        for id in close {
            self.flush(&id).await;
        }
    }

    async fn event(&mut self, seq: u64, e: PushEvent, stream: bool) {
        use PushEvent::*;
        let run = match &e {
            RunUpdated(r) => &r.id,
            RunNodeUpdated(n) => &n.run_id,
            RunActivity(a) => &a.run_id,
            RunDelta(d) => &d.run_id,
            PatchUpdated(p) => &p.run_id,
            NodeArtifactCreated(a) => &a.run_id,
            ThreadStageSummaryChanged(v) => &v.run_id,
            SubRunUpdated(v) => &v.parent_run_id,
            AttentionChanged(a) => match &a.run_id {
                Some(id) => id,
                None => return,
            },
            MessageCreated(m) => match &m.run_id {
                Some(id) => id,
                None => return,
            },
            DiscussionUpdated(room) => &room.run_id,
            RoomMessageCreated(m) => {
                if let Some((id, s)) = self
                    .sessions
                    .iter_mut()
                    .find(|(_, s)| s.room.as_ref() == Some(&m.room_id))
                {
                    let id = id.clone();
                    s.apply(&e, true);
                    self.flush(&id).await;
                }
                return;
            }
            _ => return,
        }
        .clone();
        // Never read the database for an unopened run. Late receipts after a
        // terminal snapshot are durable and are replayed by the next watch.
        let Some(s) = self.sessions.get_mut(&run) else {
            return;
        };
        if stream {
            if !s.visible() {
                return;
            }
            s.apply(&e, true);
        } else if seq == 0 {
            self.recover(&run).await;
        } else if seq <= s.seq {
            return;
        } else if seq == s.seq + 1 {
            if matches!(e, ThreadStageSummaryChanged(_)) {
                let id = run.clone();
                if let Ok(inputs) = self.db.run_read(move |db| db.board_inputs(&id)).await
                    && s.ctx.inputs(inputs)
                {
                    s.stop();
                }
            }
            s.apply(&e, true);
            s.seq = seq;
        } else {
            self.catch_up(&run, seq, true).await;
        }
        self.flush(&run).await;
    }
    async fn catch_up(&mut self, run: &str, seq: u64, live: bool) {
        if let Some(mut s) = self.sessions.remove(run) {
            match self
                .db
                .run_read(move |db| {
                    if let Err(err) = s.replay(db, seq, live) {
                        s.board.partial = true;
                        s.board.changed = true;
                        tracing::warn!(%err,"board replay failed");
                    }
                    Ok(s)
                })
                .await
            {
                Ok(s) => {
                    self.sessions.insert(run.to_owned(), s);
                }
                Err(err) => tracing::warn!(%err,"board read worker stopped"),
            }
        }
    }
    async fn recover(&mut self, id: &str) {
        let key = id.to_owned();
        if let Ok(mut recovered) = self.db.run_read(move |db| Session::load(db, &key)).await
            && let Some(s) = self.sessions.get_mut(id)
        {
            s.stop();
            recovered.watchers = std::mem::take(&mut s.watchers);
            recovered.board.dirty.extend(0..recovered.board.cards.len());
            recovered.board.changed = true;
            *s = recovered;
        }
    }
}

pub(crate) async fn run(
    db: Store,
    publisher: EventPublisher,
    model: Arc<SmallModel>,
    mut commands: mpsc::UnboundedReceiver<Command>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut durable = publisher.subscribe_durable();
    let mut stream = publisher.subscribe_ephemeral();
    let mut w = Worker {
        db,
        model,
        sessions: HashMap::new(),
        jobs: JoinSet::new(),
    };
    if let Ok(ids) = w.db.run_read(|s| s.unfinished_boards()).await {
        for id in ids {
            if w.load(&id).await.is_ok() {
                w.flush(&id).await;
            }
        }
    }
    while !*shutdown.borrow() {
        let next = w
            .sessions
            .iter()
            .filter_map(|(id, s)| s.deadline().map(|when| (when, id.clone())))
            .min();
        let ready = next.as_ref().map(|v| v.0).unwrap_or_else(Instant::now);
        let observing = w.sessions.values().any(Session::visible);
        tokio::select! {
            _ = shutdown.changed() => break,
            cmd = commands.recv() => match cmd {
                Some(Command::Watch(owner, tx, p, reply)) => {
                    let result = w.update_watch(owner, tx, p).await;
                    if !observing && w.sessions.values().any(Session::visible) {
                        stream = publisher.subscribe_ephemeral();
                    }
                    let _ = reply.send(result);
                    continue;
                }
                Some(Command::Disconnect(owner)) => w.release(owner, None).await,
                None => break,
            },
            e = durable.recv() => match e {
                Ok((seq, e)) => w.event(seq, e, false).await,
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    for id in w.sessions.keys().cloned().collect::<Vec<_>>() {
                        w.recover(&id).await;
                        w.flush(&id).await;
                    }
                }
                Err(_) => break,
            },
            e = stream.recv(), if observing => match e {
                Ok(e) => w.event(0, e, true).await,
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    for s in w.sessions.values_mut() { s.ctx.reset_streams(); }
                }
                Err(_) => break,
            },
            _ = tokio::time::sleep_until(ready), if next.is_some() => {
                if let Some((_, id)) = next && let Some(s) = w.sessions.get_mut(&id) {
                    s.tick(&mut w.jobs, Arc::clone(&w.model), w.db.clone());
                    w.flush(&id).await;
                }
            }
            Some(result) = w.jobs.join_next_with_id(), if !w.jobs.is_empty() => {
                match result {
                    Ok((task, answer)) => {
                        let id = answer.run.clone();
                        if let Some(s) = w.sessions.get_mut(&id)
                            && s.task.as_ref().is_some_and(|t| t.id() == task) {
                            s.finish(answer);
                            w.flush(&id).await;
                        }
                    }
                    Err(error) => {
                        if let Some((id,s)) = w.sessions.iter_mut()
                            .find(|(_,s)| s.task.as_ref().is_some_and(|t| t.id()==error.id())) {
                            let id=id.clone();
                            s.stop();
                            w.flush(&id).await;
                        }
                    }
                }
            }
        }
        if !observing && w.sessions.values().any(Session::visible) {
            // Discard fragments produced before the board became visible.
            stream = publisher.subscribe_ephemeral();
        }
    }
    for s in w.sessions.values_mut() {
        s.stop();
        let _ = s.save(&w.db).await;
    }
}

#[cfg(test)]
mod tests;
