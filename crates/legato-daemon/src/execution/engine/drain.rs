use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use legato_protocol::{ErrorCode, PushEvent, RpcError};
use tokio::sync::{Notify, OnceCell, RwLock, RwLockReadGuard, watch};

use super::RunEngine;

#[derive(Debug, Default)]
pub(super) struct DrainState {
    admission: RwLock<()>,
    pub(super) draining: watch::Sender<bool>,
    // Synchronous RPC workers (fusion and delegation) hold a receiver for their lifetime.
    interrupt: watch::Sender<bool>,
    fencing: AtomicBool,
    worker_finished: Notify,
    completed: OnceCell<usize>,
}

impl RunEngine {
    pub(super) fn draining_error() -> RpcError {
        RpcError::new(ErrorCode::DaemonUpgrading, "daemon is draining active runs").retryable(true)
    }

    #[must_use]
    pub fn is_draining(&self) -> bool {
        *self.drain.draining.borrow()
    }

    pub(super) fn is_interrupting(&self) -> bool {
        self.drain.fencing.load(Ordering::Acquire)
    }

    /// Keep the guard through durable creation/claim AND registration of the worker.
    pub async fn admission(&self) -> Result<RwLockReadGuard<'_, ()>, RpcError> {
        if self.is_draining() {
            return Err(Self::draining_error());
        }
        let guard = self.drain.admission.read().await;
        if self.is_draining() {
            return Err(Self::draining_error());
        }
        Ok(guard)
    }

    pub(super) fn inline_worker(&self, _guard: &RwLockReadGuard<'_, ()>) -> watch::Receiver<bool> {
        self.drain.interrupt.subscribe()
    }

    async fn wait_for_workers(&self) {
        while self.active_run_count().await != 0 {
            // OnceCell serializes drain calls. notify_one saves a permit even if the
            // last worker exits between reading the count and waiting here.
            self.drain.worker_finished.notified().await;
        }
        self.drain.interrupt.closed().await;
    }

    /// Upgrade RPC and signal teardown share one grace period and one checkpoint pass.
    pub async fn drain(&self, grace: Duration) -> Result<usize, RpcError> {
        self.drain
            .completed
            .get_or_try_init(|| async {
                let deadline = tokio::time::Instant::now() + grace.min(Duration::from_secs(15));
                self.drain.draining.send_replace(true);
                // Cross the admission barrier once. Never wait for workers under the writer lock.
                drop(self.drain.admission.write().await);
                let initial = self.active_run_count().await;
                if !self.is_interrupting() {
                    let _ = tokio::time::timeout_at(deadline, self.wait_for_workers()).await;
                }

                // Include durable queued rows even if the in-memory waiter already left the queue.
                // Store fences all run/node epochs atomically, excluding durable human gates.
                self.drain.fencing.store(true, Ordering::Release);
                let interrupted = self
                    .store
                    .run_write(|s| s.reconcile_interrupted_runs())
                    .await?;
                self.drain.interrupt.send_replace(true);
                for tx in self.active_cancels.lock().await.values() {
                    tx.send_replace(true);
                }
                for run in interrupted {
                    self.emit(PushEvent::RunUpdated(run));
                }
                // Cancellation is cooperative. A checkpoint taken before the last branch exits can
                // miss the very last writes or race a worktree finalizer.
                tokio::time::timeout(Duration::from_secs(5), self.wait_for_workers())
                    .await
                    .map_err(|_| {
                        RpcError::new(
                            ErrorCode::DaemonUpgrading,
                            "workers still stopping, retry shutdown before upgrading",
                        )
                        .retryable(true)
                    })?;
                let store = self.store.clone();
                let home = self.home_dir.clone();
                let attention = self.attention.clone();
                tokio::task::spawn_blocking(move || {
                    super::capture_interrupted_runs(&store, &home, &attention)
                })
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                Ok(initial)
            })
            .await
            .copied()
    }

    pub(super) async fn unregister_worker(&self, id: &str) {
        self.active_steers.lock().await.remove(id);
        self.run_permissions.lock().await.remove(id);
        self.dag_defs.lock().await.remove(id);
        self.active_cancels.lock().await.remove(id);
        if self.is_draining() {
            self.drain.worker_finished.notify_one();
        }
    }

    pub(super) fn defer_finalization(&self, outcome: &Result<String, RpcError>) -> bool {
        self.is_interrupting()
            || (self.is_draining()
                && outcome
                    .as_ref()
                    .is_err_and(|err| err.code == ErrorCode::DaemonUpgrading))
    }
}

/// Do not detach a blocking `output()` writer on timeout or shutdown. Read both pipes while
/// waiting and reap the process group before allowing the caller to checkpoint the workspace.
pub(super) async fn run_command(
    mut cmd: tokio::process::Command,
    mut cancel: watch::Receiver<bool>,
) -> Result<std::process::Output, RpcError> {
    use crate::execution::harness::process_group::{
        graceful_terminate_tokio, spawn_tokio_process_group,
    };
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;

    if *cancel.borrow() {
        return Err(RpcError::new(ErrorCode::Conflict, "command cancelled"));
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let io_error = |err: std::io::Error| RpcError::new(ErrorCode::IoError, err.to_string());
    let mut child = spawn_tokio_process_group(cmd).map_err(io_error)?;
    let mut out = child
        .stdout()
        .take()
        .ok_or_else(|| RpcError::new(ErrorCode::IoError, "missing command stdout"))?;
    let mut err = child
        .stderr()
        .take()
        .ok_or_else(|| RpcError::new(ErrorCode::IoError, "missing command stderr"))?;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let result = tokio::select! {
        output = async { tokio::try_join!(child.wait(), out.read_to_end(&mut stdout), err.read_to_end(&mut stderr)) } => {
            output.map(|(status, _, _)| std::process::Output {status,stdout,stderr}).map_err(io_error)
        }
        _ = crate::execution::protocol::wait_for_cancel(&mut cancel) => Err(RpcError::new(ErrorCode::Conflict, "command cancelled")),
        _ = tokio::time::sleep(Duration::from_secs(60)) => Err(RpcError::new(ErrorCode::AgentExecutionFailed, "command node timed out")),
    };
    if result.is_err() {
        graceful_terminate_tokio(&mut child, Duration::from_millis(250)).await;
    }
    result
}
