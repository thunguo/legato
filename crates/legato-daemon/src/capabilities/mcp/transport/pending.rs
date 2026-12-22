use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use legato_protocol::{ErrorCode, RpcError};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::{TransportInner, extract_jsonrpc_result};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CallMode {
    Normal,
    Code,
}

impl CallMode {
    pub(super) const fn limit(self) -> usize {
        match self {
            Self::Normal => 16 * 1024 * 1024,
            Self::Code => 4 * 1024 * 1024,
        }
    }

    pub(super) fn too_large(self) -> RpcError {
        RpcError::new(
            ErrorCode::AgentExecutionFailed,
            format!("MCP response exceeds {} byte limit", self.limit()),
        )
        .retryable(false)
    }
}

struct Entry {
    mode: CallMode,
    reply: oneshot::Sender<Result<Value, RpcError>>,
}

// Only map operations run under this lock. Drop must be able to unlink a
// receiver synchronously, even if the reader is blocked on the next byte.
#[derive(Clone, Default)]
pub(super) struct Pending(Arc<Mutex<HashMap<i64, Entry>>>);

impl Pending {
    fn entries(&self) -> MutexGuard<'_, HashMap<i64, Entry>> {
        match self.0.lock() {
            Ok(map) => map,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub(super) fn register(
        &self,
        id: i64,
        mode: CallMode,
    ) -> oneshot::Receiver<Result<Value, RpcError>> {
        let (reply, rx) = oneshot::channel();
        self.entries().insert(id, Entry { mode, reply });
        rx
    }

    pub(super) fn mode(&self, id: i64) -> Option<CallMode> {
        self.entries().get(&id).map(|entry| entry.mode)
    }

    pub(super) fn respond(&self, id: i64, response: Result<Value, RpcError>) {
        let entry = self.entries().remove(&id);
        if let Some(entry) = entry {
            let _ = entry.reply.send(response.and_then(extract_jsonrpc_result));
        }
    }

    pub(super) fn disconnect(&self, message: &str) {
        let entries = std::mem::take(&mut *self.entries());
        for entry in entries.into_values() {
            let _ = entry
                .reply
                .send(Err(RpcError::new(ErrorCode::AgentExecutionFailed, message)));
        }
    }
}

pub(super) struct InFlight<'a> {
    transport: &'a Arc<TransportInner>,
    pub(super) id: i64,
    pub(super) mode: CallMode,
    pending: Option<Pending>,
    cancel_reason: Option<&'static str>,
    http_session: Option<http::HeaderValue>,
}

impl<'a> InFlight<'a> {
    pub(super) fn new(transport: &'a Arc<TransportInner>, id: i64, mode: CallMode) -> Self {
        Self {
            transport,
            id,
            mode,
            pending: None,
            cancel_reason: None,
            http_session: None,
        }
    }

    pub(super) fn register(
        &mut self,
        pending: &Pending,
    ) -> oneshot::Receiver<Result<Value, RpcError>> {
        self.pending = Some(pending.clone());
        self.dispatched(None);
        pending.register(self.id, self.mode)
    }

    pub(super) fn dispatched(&mut self, session: Option<&http::HeaderValue>) {
        self.http_session = session.cloned();
        self.cancel_reason = (self.mode == CallMode::Code).then_some("code call cancelled");
    }

    pub(super) fn timed_out(&mut self) {
        if self.cancel_reason.is_some()
            || (self.pending.is_some()
                && matches!(self.transport.as_ref(), TransportInner::Stdio(_)))
        {
            self.cancel_reason = Some("timeout");
        }
    }

    pub(super) fn finish(&mut self) {
        self.cancel_reason = None;
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        if let Some(pending) = &self.pending
            && pending.entries().remove(&self.id).is_none()
        {
            // Response or disconnect won the race.
            return;
        }
        let Some(reason) = self.cancel_reason else {
            return;
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let transport = Arc::clone(self.transport);
            let id = self.id;
            let session = self.http_session.take();
            runtime.spawn(async move {
                let msg = json!({"jsonrpc":"2.0", "method":"notifications/cancelled",
                    "params":{"requestId":id, "reason": reason}});
                let cancel = async {
                    match transport.as_ref() {
                        TransportInner::StreamableHttp(t) => t.cancel(&msg, session).await,
                        _ => transport.notify(&msg).await,
                    }
                };
                let _ = tokio::time::timeout(Duration::from_secs(2), cancel).await;
            });
        }
    }
}
