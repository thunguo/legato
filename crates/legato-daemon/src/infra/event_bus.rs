use legato_db::Store;
use legato_protocol::PushEvent;
use tokio::sync::broadcast;

/// Unified durable + ephemeral `PushEvent` publisher.
///
/// - Durable events (all state transitions & Attention Bus events) receive a strictly monotonic,
///   crash-safe SQLite `seq >= 1` persisted into `events` for `events.replay(since_seq)`.
/// - Ephemeral high-frequency byte streams (`RunDelta`, `TerminalOutput`, `SetupPtyOutput`,
///   `McpBridgeNotification`) are broadcast live with `seq = 0` without SQLite write amplification.
#[derive(Debug, Clone)]
pub struct EventPublisher {
    store: Store,
    events_tx: broadcast::Sender<(u64, PushEvent)>,
}

impl EventPublisher {
    #[must_use]
    pub fn new(store: Store, events_tx: broadcast::Sender<(u64, PushEvent)>) -> Self {
        Self { store, events_tx }
    }

    #[must_use]
    pub fn latest_seq(&self) -> u64 {
        self.store.max_event_seq().unwrap_or(0)
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<(u64, PushEvent)> {
        self.events_tx.subscribe()
    }

    /// Emit any `PushEvent`, automatically persisting durable state events and streaming
    /// high-frequency raw output chunks ephemerally (`seq = 0`).
    pub fn emit(&self, event: PushEvent) -> u64 {
        if is_ephemeral_stream_event(&event) {
            let _ = self.events_tx.send((0, event));
            return 0;
        }
        let (run_id, node_id, thread_id) = extract_event_scope(&event);
        let seq = self
            .store
            .persist_push_event(
                run_id.as_deref(),
                node_id.as_deref(),
                thread_id.as_deref(),
                &event,
            )
            .unwrap_or(0);
        let _ = self.events_tx.send((seq, event));
        seq
    }
}

fn is_ephemeral_stream_event(event: &PushEvent) -> bool {
    match event {
        PushEvent::RunDelta(_)
        | PushEvent::TerminalOutput(_)
        | PushEvent::SetupPtyOutput(_)
        | PushEvent::McpBridgeNotification(_) => true,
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
        PushEvent::ThreadLedgerUpdated(l) => (
            l.source_run_id.clone(),
            None,
            Some(l.thread_id.clone()),
        ),
        PushEvent::DiscussionUpdated(d) => (Some(d.run_id.clone()), None, Some(d.thread_id.clone())),
        PushEvent::WorktreeLeaseUpdated(w) => (
            Some(w.run_id.clone()),
            w.node_id.clone(),
            Some(w.thread_id.clone()),
        ),
        PushEvent::NodeArtifactCreated(a) => (Some(a.run_id.clone()), Some(a.node_id.clone()), None),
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
        _ => (None, None, None),
    }
}
