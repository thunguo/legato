use legato_db::Store;
use legato_protocol::PushEvent;
use tokio::runtime::{Handle, RuntimeFlavor};
use tokio::sync::broadcast;

use legato_protocol::{AgentBinding, DrawingOptions};
use std::{
    collections::HashSet,
    sync::{Arc, RwLock},
};

pub(crate) const BOARD_DETAIL_MAX_BYTES: usize = 64 * 1024;

/// Private, non-replayable signals. Never distribute raw tool output on the UI bus.
pub(crate) enum BoardInput {
    Start,
    Steer(String),
    Model {
        node: String,
        attempt: i64,
        options: DrawingOptions,
    },
    Public {
        node: String,
        attempt: i64,
        text: String,
    },
    Detail {
        node: String,
        attempt: i64,
        call: String,
        text: String,
    },
}

type BoardSink = dyn Fn(&str, BoardInput) + Send + Sync;

#[derive(Default)]
struct BoardFeed {
    enabled: RwLock<HashSet<String>>,
    send: std::sync::OnceLock<Box<BoardSink>>,
}

impl std::fmt::Debug for BoardFeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BoardFeed")
    }
}

impl EventPublisher {
    pub(crate) fn connect_boards(&self, send: impl Fn(&str, BoardInput) + Send + Sync + 'static) {
        let _ = self.boards.send.set(Box::new(send));
    }
    pub(crate) fn mark_board(&self, run: &str, enabled: bool) {
        if let Ok(mut ids) = self.boards.enabled.write() {
            if enabled {
                ids.insert(run.into());
            } else {
                ids.remove(run);
            }
        }
    }
    pub(crate) fn board_enabled(&self, run: &str) -> bool {
        self.boards.enabled.read().is_ok_and(|s| s.contains(run))
    }
    pub(crate) fn board_start(&self, run: &str) {
        self.mark_board(run, true);
        if let Some(send) = self.boards.send.get() {
            send(run, BoardInput::Start)
        }
    }
    pub(crate) fn board_steer(&self, run: &str, text: &str) {
        if self.board_enabled(run)
            && let Some(send) = self.boards.send.get()
        {
            send(run, BoardInput::Steer(text.chars().take(2000).collect()));
        }
    }
    pub(crate) fn board_model(
        &self,
        run: &str,
        node: &str,
        attempt: i64,
        model: Option<String>,
        binding: AgentBinding,
    ) {
        if let Some(send) = self.boards.send.get() {
            send(
                run,
                BoardInput::Model {
                    node: node.into(),
                    attempt,
                    options: DrawingOptions {
                        model,
                        binding: Some(binding),
                        reasoning_effort: None,
                    },
                },
            )
        }
    }
    pub(crate) fn board_detail(
        &self,
        run: &str,
        node: &str,
        attempt: i64,
        call_id: &str,
        detail: String,
    ) {
        if self.board_enabled(run)
            && let Some(send) = self.boards.send.get()
        {
            send(
                run,
                BoardInput::Detail {
                    node: node.into(),
                    attempt,
                    call: call_id.into(),
                    text: detail,
                },
            )
        }
    }
    pub(crate) fn board_public(&self, run: &str, node: &str, attempt: i64, text: &str) {
        if self.board_enabled(run)
            && let Some(send) = self.boards.send.get()
        {
            send(
                run,
                BoardInput::Public {
                    node: node.into(),
                    attempt,
                    text: text.chars().take(4000).collect(),
                },
            )
        }
    }
}

const DURABLE_CHANNEL_CAP: usize = 2048;
const EPHEMERAL_CHANNEL_CAP: usize = 2048;

/// Unified dual-channel durable + ephemeral `PushEvent` publisher.
///
/// - **Durable channel** (`durable_tx`, `seq >= 1`): receives ONLY crash-safe SQLite-persisted
///   state transitions & Attention Bus events, so high-frequency streaming byte bursts can NEVER
///   overflow or drop critical state updates (`AttentionChanged`, `ThreadLedgerUpdated`, etc.).
/// - **Ephemeral channel** (`ephemeral_tx`, `seq = 0`): receives ONLY high-frequency live chunks
///   (`RunDelta`, `TerminalOutput`, `SetupPtyOutput`, `McpBridgeNotification`, `ThinkingDelta`,
///   `ToolOutputDelta`) with zero SQLite write amplification.
/// - **Legacy combined channel** (`events_tx`): mirrors both for backward-compatible test harnesses
///   while production transports & L4 workers subscribe directly to the split channels.
#[derive(Debug, Clone)]
pub struct EventPublisher {
    boards: Arc<BoardFeed>,
    store: Store,
    durable_tx: broadcast::Sender<(u64, PushEvent)>,
    ephemeral_tx: broadcast::Sender<PushEvent>,
    events_tx: broadcast::Sender<(u64, PushEvent)>,
}

impl EventPublisher {
    #[must_use]
    pub fn new(store: Store, events_tx: broadcast::Sender<(u64, PushEvent)>) -> Self {
        let (durable_tx, _) = broadcast::channel(DURABLE_CHANNEL_CAP);
        let (ephemeral_tx, _) = broadcast::channel(EPHEMERAL_CHANNEL_CAP);
        Self {
            boards: Default::default(),
            store,
            durable_tx,
            ephemeral_tx,
            events_tx,
        }
    }

    #[must_use]
    pub fn latest_seq(&self) -> u64 {
        self.store.max_event_seq().unwrap_or(0)
    }

    /// Subscribe to the combined channel (preserved for backwards-compatible unit/integration tests).
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<(u64, PushEvent)> {
        self.events_tx.subscribe()
    }

    /// Subscribe EXCLUSIVELY to persisted durable events (`seq >= 1`).
    /// Never wakes on high-frequency token or terminal byte bursts.
    #[must_use]
    pub fn subscribe_durable(&self) -> broadcast::Receiver<(u64, PushEvent)> {
        self.durable_tx.subscribe()
    }

    /// Subscribe EXCLUSIVELY to high-frequency ephemeral streaming chunks (`seq = 0`).
    #[must_use]
    pub fn subscribe_ephemeral(&self) -> broadcast::Receiver<PushEvent> {
        self.ephemeral_tx.subscribe()
    }

    /// Emit any `PushEvent`, automatically persisting durable state events off Tokio worker threads
    /// and routing high-frequency output chunks to the isolated ephemeral channel (`seq = 0`).
    pub fn emit(&self, event: PushEvent) -> u64 {
        if is_ephemeral_stream_event(&event) {
            let _ = self.ephemeral_tx.send(event.clone());
            let _ = self.events_tx.send((0, event));
            return 0;
        }
        let (run_id, node_id, thread_id) = extract_event_scope(&event);
        let persist = || {
            if matches!(
                event,
                PushEvent::RunUpdated(_) | PushEvent::SessionGoalUpdated(_)
            ) && let Some(tid) = thread_id.as_deref()
            {
                return self
                    .store
                    .persist_status_with_ledger(run_id.as_deref(), tid, &event)
                    .unwrap_or_default();
            }
            let seq = self
                .store
                .persist_push_event(
                    run_id.as_deref(),
                    node_id.as_deref(),
                    thread_id.as_deref(),
                    &event,
                )
                .unwrap_or(0);
            (seq, None)
        };
        let (seq, ledger) = match Handle::try_current() {
            Ok(h) if h.runtime_flavor() == RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(persist)
            }
            _ => persist(),
        };
        let _ = self.durable_tx.send((seq, event.clone()));
        let _ = self.events_tx.send((seq, event));
        if let Some(update) = ledger {
            let _ = self.durable_tx.send(update.clone());
            let _ = self.events_tx.send(update);
        }
        seq
    }
}

fn is_ephemeral_stream_event(event: &PushEvent) -> bool {
    match event {
        PushEvent::RunDelta(_)
        | PushEvent::TerminalOutput(_)
        | PushEvent::SetupPtyOutput(_)
        | PushEvent::PtyBlockCompleted(_)
        | PushEvent::McpBridgeNotification(_)
        | PushEvent::ResourceGuardUpdated(_) => true,
        PushEvent::RunActivity(ev) => matches!(
            ev.kind,
            legato_protocol::RunActivityKind::ThinkingDelta
                | legato_protocol::RunActivityKind::ToolOutputDelta
        ),
        _ => false,
    }
}

fn extract_event_scope(event: &PushEvent) -> (Option<String>, Option<String>, Option<String>) {
    match event {
        PushEvent::ThreadStageSummaryChanged(e) => {
            (Some(e.run_id.clone()), None, Some(e.thread_id.clone()))
        }
        PushEvent::ThreadUpdated(t) => (None, None, Some(t.id.clone())),
        PushEvent::MessageCreated(m) => (
            m.run_id.clone(),
            m.node_id.clone(),
            Some(m.thread_id.clone()),
        ),
        PushEvent::RunUpdated(r) => (Some(r.id.clone()), None, Some(r.thread_id.clone())),
        PushEvent::RunNodeUpdated(n) => (Some(n.run_id.clone()), Some(n.id.clone()), None),
        PushEvent::RunActivity(a) => (
            Some(a.run_id.clone()),
            Some(a.node_id.clone()),
            Some(a.thread_id.clone()),
        ),
        PushEvent::ThreadLedgerUpdated(l) => {
            (l.source_run_id.clone(), None, Some(l.thread_id.clone()))
        }
        PushEvent::DiscussionUpdated(d) => {
            (Some(d.run_id.clone()), None, Some(d.thread_id.clone()))
        }
        PushEvent::WorktreeLeaseUpdated(w) => (
            Some(w.run_id.clone()),
            w.node_id.clone(),
            Some(w.thread_id.clone()),
        ),
        PushEvent::NodeArtifactCreated(a) => {
            (Some(a.run_id.clone()), Some(a.node_id.clone()), None)
        }
        PushEvent::ThreadQueueUpdated(q) => (None, None, Some(q.thread_id.clone())),
        PushEvent::HandoffPrepared(h) => (Some(h.run_id.clone()), None, Some(h.thread_id.clone())),
        PushEvent::PatchUpdated(p) => (
            Some(p.run_id.clone()),
            p.node_id.clone(),
            Some(p.thread_id.clone()),
        ),
        PushEvent::AttentionChanged(a) => (
            a.run_id.clone(),
            a.node_id.clone(),
            Some(a.thread_id.clone()),
        ),
        PushEvent::FailoverOffered(f) => (
            Some(f.run_id.clone()),
            Some(f.node_id.clone()),
            Some(f.thread_id.clone()),
        ),
        PushEvent::SubRunUpdated(s) => (
            Some(s.parent_run_id.clone()),
            None,
            Some(s.thread_id.clone()),
        ),
        PushEvent::BudgetAlert(b) => (b.run_id.clone(), None, b.thread_id.clone()),
        PushEvent::SessionGoalUpdated(g) => (None, None, Some(g.thread_id.clone())),
        _ => (None, None, None),
    }
}
