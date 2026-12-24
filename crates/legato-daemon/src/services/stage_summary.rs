//! One event consumer for all preview subscribers. Inference never blocks run execution.
mod config;
#[cfg(test)]
mod tests;

use crate::{
    execution::terminal::redact_secrets,
    infra::{EventPublisher, SmallModel},
    services::ThreadService,
};
pub(crate) use config::cooldown;
use legato_protocol::{PushEvent, RunActivityEvent, RunActivityKind, RunStatus, ThreadPreview};
use serde::Deserialize;
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{broadcast, watch},
    task::{AbortHandle, JoinSet},
    time::Instant,
};

#[derive(Deserialize)]
struct Answer {
    changed: bool,
    summary: Option<String>,
}

fn clean(text: &str, limit: usize) -> String {
    let text = text
        .split("\n\n[Legato ")
        .next()
        .unwrap_or_default()
        .split("\n\n[引用 · ")
        .next()
        .unwrap_or_default();
    let visible = text.split("```").next().unwrap_or_default();
    redact_secrets(visible)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}

fn label(answer: Answer) -> Option<String> {
    let text = answer.summary?.trim().to_owned();
    (answer.changed
        && text.chars().count() <= config::MAX_SUMMARY
        && text.chars().any(char::is_alphanumeric)
        && !text.chars().any(char::is_control)
        && !text.contains(['{', '}', '`', '/', '\\'])
        && !text.contains("[REDACTED]")
        && redact_secrets(&text) == text)
        .then_some(text)
}

// Only send a short tool name, command verb, basename and status. Raw tool output,
// argument strings and reasoning never belong in a cross-provider model request.
fn activity(a: &RunActivityEvent) -> Option<String> {
    use RunActivityKind::*;
    if !matches!(
        a.kind,
        ToolStarted | ToolFinished | FileChanged | PlanUpdated
    ) || a.status.as_deref() == Some("steered")
    {
        return None;
    }
    let name = if a.path.is_some() {
        "file"
    } else {
        a.label.split_whitespace().next().unwrap_or("tool")
    };
    let file = a
        .path
        .as_deref()
        .and_then(|p| p.rsplit(['/', '\\']).next())
        .unwrap_or_default();
    let command = a
        .command
        .as_deref()
        .unwrap_or_default()
        .split_whitespace()
        .next()
        .unwrap_or_default();
    let plan = if a.kind == PlanUpdated {
        a.detail.as_deref().unwrap_or_default()
    } else {
        ""
    };
    Some(clean(
        &format!(
            "{name} {command} {file} {} {plan}",
            a.status.as_deref().unwrap_or_default()
        ),
        config::ACTIVITY_CHARS,
    ))
}

struct Stage {
    run_id: String,
    epoch: i64,
    status: RunStatus,
    goal: String,
    summary: Option<String>,
    activities: VecDeque<String>,
    progress: String,
    dirty: bool,
    next: Instant,
    task: Option<AbortHandle>,
}

impl Stage {
    fn new(p: ThreadPreview) -> Option<Self> {
        let goal = clean(
            p.last_user_message.as_deref().unwrap_or_default(),
            config::GOAL_CHARS,
        );
        let mut state = Self {
            run_id: p.run_id?,
            epoch: p.run_epoch,
            status: p.status,
            goal,
            dirty: p.stage_summary.is_none(),
            summary: p.stage_summary,
            activities: VecDeque::new(),
            progress: String::new(),
            next: Instant::now(),
            task: None,
        };
        if let Some(action) = p.current_action {
            let verb = action.split_whitespace().next().unwrap_or_default();
            state
                .activities
                .push_back(clean(verb, config::ACTIVITY_CHARS));
        }
        Some(state)
    }

    // Model-visible progress is bounded separately from the full transcript.
    fn progress(&mut self, chunk: &str) {
        if self.status != RunStatus::Running || chunk.is_empty() {
            return;
        }
        self.progress.push_str(chunk);
        if let Some((index, _)) = self
            .progress
            .char_indices()
            .rev()
            .nth(config::PROGRESS_CHARS - 1)
        {
            self.progress.drain(..index);
        }
        self.dirty = true;
    }

    fn record(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        if self.activities.len() >= config::MAX_ACTIVITIES {
            self.activities.pop_front();
        }
        self.activities.push_back(text);
        self.dirty = true;
    }

    fn deadline(&self) -> Option<Instant> {
        (self.dirty
            && self.task.is_none()
            && matches!(
                self.status,
                RunStatus::Running | RunStatus::Succeeded | RunStatus::Failed
            ))
        .then_some(self.next)
    }

    fn input(&self) -> Option<String> {
        // Keep valid JSON even for inputs with many escaped characters.
        let mut activities = self.activities.clone();
        loop {
            let input = serde_json::json!({
                "status":self.status,"goal":self.goal,"current_summary":self.summary,
                "progress":clean(&self.progress,config::PROGRESS_CHARS),"activities":activities
            })
            .to_string();
            if input.chars().count() <= config::MAX_INPUT {
                return Some(input);
            }
            activities.pop_front()?;
        }
    }
}

struct Worker {
    threads: Arc<ThreadService>,
    model: Arc<SmallModel>,
    stages: HashMap<String, Stage>,
    jobs: JoinSet<(String, Option<String>)>,
    cooldown: Duration,
}

impl Worker {
    // Called on first interest and when durable events overrun. Subscribe before
    // reading the snapshot so a run starting during the read is not missed.
    async fn sync_active(&mut self) {
        let Ok(rows) = self.threads.list_previews(None).await else {
            return;
        };
        let mut old = std::mem::take(&mut self.stages);
        for row in rows {
            let tid = row.thread_id.clone();
            if let Some(mut stage) = Stage::new(row) {
                if let Some(previous) = old.remove(&tid)
                    && previous.run_id == stage.run_id
                    && previous.epoch == stage.epoch
                {
                    stage.next = previous.next;
                    stage.task = previous.task;
                    if stage.task.is_some() && stage.goal == previous.goal {
                        stage.dirty = false;
                    }
                }
                self.stages.insert(tid, stage);
            }
        }
        // A request already sent before the last disconnect can finish normally.
        self.stages
            .extend(old.into_iter().filter(|(_, s)| s.task.is_some()));
    }

    async fn load(&mut self, tid: &str, rid: &str) {
        // Only finalized labels are exposed on succeeded and failed runs.
        if let Ok(rows) = self.threads.list_previews(Some(vec![tid.into()])).await
            && let Some(row) = rows.into_iter().next()
            && row.run_id.as_deref() == Some(rid)
            && !(matches!(row.status, RunStatus::Succeeded | RunStatus::Failed)
                && row.stage_summary.is_some())
            && let Some(stage) = Stage::new(row)
        {
            if let Some(current) = self.stages.get_mut(tid)
                && current.run_id == rid
            {
                if current.goal != stage.goal {
                    if let Some(task) = current.task.take() {
                        task.abort();
                    }
                    current.goal = stage.goal;
                    current.dirty = true;
                }
            } else {
                self.stages.insert(tid.into(), stage);
            }
        }
    }

    async fn handle(&mut self, event: PushEvent) {
        match event {
            PushEvent::RunUpdated(r) => {
                if self
                    .stages
                    .get(&r.thread_id)
                    .is_none_or(|s| s.run_id != r.id)
                {
                    if matches!(r.status, RunStatus::Cancelled | RunStatus::Interrupted) {
                        return;
                    }
                    self.load(&r.thread_id, &r.id).await;
                }
                let Some(s) = self.stages.get_mut(&r.thread_id) else {
                    return;
                };
                if s.run_id != r.id || s.epoch > r.run_epoch {
                    return;
                }
                if s.epoch != r.run_epoch {
                    if let Some(task) = s.task.take() {
                        task.abort();
                    }
                    s.epoch = r.run_epoch;
                }
                s.status = r.status;
                match r.status {
                    RunStatus::Cancelled | RunStatus::Interrupted => {
                        self.stages.remove(&r.thread_id);
                    }
                    RunStatus::Succeeded | RunStatus::Failed => {
                        s.progress = clean(
                            r.summary_md
                                .as_deref()
                                .or(r.error_code.as_deref())
                                .unwrap_or(&s.progress),
                            config::PROGRESS_CHARS,
                        );
                        if let Some(task) = s.task.take() {
                            task.abort();
                        }
                        s.dirty = true;
                        s.next = Instant::now();
                    }
                    RunStatus::Running if s.summary.is_none() => s.dirty = true,
                    _ => {}
                }
            }
            PushEvent::ThreadStageSummaryChanged(e) => {
                // A live steer changes the effective input. Summary-only notifications
                // do not feed the next inference.
                if self
                    .stages
                    .get(&e.thread_id)
                    .is_some_and(|s| s.run_id == e.run_id && !s.status.is_terminal())
                {
                    self.load(&e.thread_id, &e.run_id).await;
                }
            }
            PushEvent::RunActivity(a) => {
                if let Some(s) = self.stages.get_mut(&a.thread_id)
                    && s.run_id == a.run_id
                    && let Some(text) = activity(&a)
                {
                    s.record(text);
                }
            }
            PushEvent::RunNodeUpdated(n) => {
                if let Some(s) = self.stages.values_mut().find(|s| s.run_id == n.run_id) {
                    s.record(clean(
                        &format!("{} {:?}", n.label, n.status),
                        config::ACTIVITY_CHARS,
                    ));
                }
            }
            _ => {}
        }
    }

    fn dispatch(&mut self, tid: String) {
        let Some(s) = self.stages.get_mut(&tid) else {
            return;
        };
        s.dirty = false;
        s.next = Instant::now() + self.cooldown;
        let Some(input) = s.input() else {
            if s.status.is_terminal() {
                self.stages.remove(&tid);
            }
            return;
        };
        let model = self.model.clone();
        s.task = Some(self.jobs.spawn(async move {
            let result = model
                .generate_json::<Answer>(config::PROMPT, &input)
                .await
                .ok()
                .and_then(label);
            (tid, result)
        }));
    }

    async fn finish(&mut self, id: tokio::task::Id, tid: String, output: Option<String>) {
        let Some(s) = self.stages.get_mut(&tid) else {
            return;
        };
        if s.task.as_ref().map(AbortHandle::id) != Some(id) {
            return;
        }
        s.task = None;
        let terminal = s.status.is_terminal();
        if let Some(text) = output
            && (terminal || s.summary.as_ref() != Some(&text))
        {
            match self
                .threads
                .update_stage_summary(
                    tid.clone(),
                    s.run_id.clone(),
                    s.epoch,
                    text.clone(),
                    terminal,
                )
                .await
            {
                Ok(true) => s.summary = Some(text),
                Ok(false) => {}
                Err(error) => tracing::warn!(%error,"could not persist stage summary"),
            }
        }
        if terminal {
            self.stages.remove(&tid);
        }
    }
}

pub(crate) async fn run(
    threads: Arc<ThreadService>,
    model: Arc<SmallModel>,
    publisher: EventPublisher,
    mut demand: watch::Receiver<usize>,
    mut shutdown: watch::Receiver<bool>,
    cooldown: Duration,
) {
    let mut worker = Worker {
        threads,
        model,
        stages: HashMap::new(),
        jobs: JoinSet::new(),
        cooldown,
    };
    let mut active = false;
    let mut durable = publisher.subscribe_durable();
    let mut live = publisher.subscribe_ephemeral();
    while !*shutdown.borrow() {
        let enabled = *demand.borrow_and_update() > 0;
        if enabled != active {
            active = enabled;
            if active {
                durable = publisher.subscribe_durable();
                live = publisher.subscribe_ephemeral();
                worker.sync_active().await;
            } else {
                worker.stages.retain(|_, s| {
                    s.dirty = false;
                    s.task.is_some()
                });
            }
        }
        let due = worker
            .stages
            .iter()
            .filter_map(|(k, s)| s.deadline().map(|t| (t, k)))
            .min_by_key(|(t, _)| *t);
        let deadline = due.map(|(at, _)| at).unwrap_or_else(Instant::now);
        tokio::select! {
            _ = shutdown.changed() => break,
            changed = demand.changed() => if changed.is_err() { break; },
            Some(result) = worker.jobs.join_next_with_id(), if !worker.jobs.is_empty() => {
                if let Ok((id, (tid, text))) = result {
                    worker.finish(id, tid, text).await;
                }
                if !active { worker.stages.retain(|_, s| s.task.is_some()); }
            }
            event = durable.recv(), if active => match event {
                Ok((_, event)) => worker.handle(event).await,
                Err(broadcast::error::RecvError::Lagged(_)) => worker.sync_active().await,
                Err(_) => break,
            },
            event = live.recv(), if active => {
                if let Ok(PushEvent::RunDelta(e)) = event
                    && let Some(s) = worker.stages.get_mut(&e.thread_id)
                    && s.run_id == e.run_id
                {
                    s.progress(&e.chunk);
                }
            }
            _ = tokio::time::sleep_until(deadline), if active && due.is_some() => {
                if let Some((_, tid)) = due && *demand.borrow() > 0 {
                    worker.dispatch(tid.clone());
                }
            }
        }
    }
}
