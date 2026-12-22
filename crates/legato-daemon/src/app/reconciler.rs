use std::sync::Arc;
use std::time::Duration;

use legato_protocol::PushEvent;
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

use crate::infra::EventPublisher;
use crate::services::RunService;

/// One cooperative worker for run admission. A terminal event can precede the actual
/// permit drop, so both signals matter. The clock also covers cooldown expiry without
/// any incoming traffic, lagged events and retryable database errors.
pub(super) fn spawn(
    service: Arc<RunService>,
    publisher: EventPublisher,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    let mut events = publisher.subscribe_durable();
    tokio::spawn(async move {
        let mut clock = tokio::time::interval(Duration::from_secs(1));
        clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut previous = legato_protocol::ResourceGuardSnapshot::default();
        while !*shutdown.borrow() {
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|done| *done) => break,
                _ = service.admission_changed() => {},
                _ = clock.tick() => {},
                event = events.recv() => match event {
                    Ok((_, PushEvent::RunUpdated(run))) if run.status.is_terminal() => {},
                    Ok((_, PushEvent::ThreadUpdated(thread))) if thread.active_run_id.is_none() => {},
                    Ok((_, PushEvent::RateLimitHoldUpdated(_))) => {},
                    Err(broadcast::error::RecvError::Lagged(_)) => {},
                    Err(broadcast::error::RecvError::Closed) => break,
                    _ => continue,
                },
            }
            let snapshot = service
                .reconcile_queued_runs(chrono::Utc::now().timestamp_millis())
                .await;
            if previous.global_running != snapshot.global_running
                || previous.active_holds != snapshot.active_holds
            {
                publisher.emit(PushEvent::ResourceGuardUpdated(snapshot.clone()));
            }
            previous = snapshot;
        }
    })
}
