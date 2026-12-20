use legato_db::Store;
use legato_protocol::{
    AttentionListParams, PushEvent, RpcError, Thread, ThreadCreateParams, ThreadListParams,
    ThreadListResult, ThreadSearchResult, ThreadSnapshot,
};

use crate::infra::EventPublisher;

/// Single source of truth for thread lifecycle, snapshots, and FTS5 message search.
/// Shared by both JSON-RPC (`rpc/thread.rs`) and built-in MCP tools (`legato_get_thread_context`,
/// `legato_search_threads`).
#[derive(Debug, Clone)]
pub struct ThreadService {
    store: Store,
    publisher: EventPublisher,
}

impl ThreadService {
    #[must_use]
    pub fn new(store: Store, publisher: EventPublisher) -> Self {
        Self { store, publisher }
    }

    pub async fn list(&self, params: ThreadListParams) -> Result<ThreadListResult, RpcError> {
        let threads = self
            .store
            .run_read(move |s| {
                s.list_threads(params.workspace_id.as_deref(), params.include_archived)
            })
            .await
            .map_err(RpcError::from)?;
        Ok(ThreadListResult { threads })
    }

    pub async fn create(&self, params: ThreadCreateParams) -> Result<Thread, RpcError> {
        let thread = self
            .store
            .run_write(move |s| {
                let title = if params.title.trim().is_empty() {
                    "Untitled Thread"
                } else {
                    params.title.trim()
                };
                s.create_thread(
                    &params.workspace_id,
                    params.project_id.as_deref(),
                    title,
                    params.mode,
                )
            })
            .await
            .map_err(RpcError::from)?;
        self.publisher
            .emit(PushEvent::ThreadUpdated(thread.clone()));
        Ok(thread)
    }

    pub async fn get_snapshot(&self, thread_id: &str) -> Result<ThreadSnapshot, RpcError> {
        let tid = thread_id.to_owned();
        self.store
            .run_read(move |s| {
                let thread = s.get_thread(&tid)?;
                let messages = s.list_messages(&tid)?;
                let runs = s.list_runs(&tid)?;
                let nodes = s.list_run_nodes_for_thread(&tid)?;
                let patches = s.list_patches(&tid)?;
                let attention_items = s.list_attention_items(&AttentionListParams {
                    thread_id: Some(tid),
                    include_resolved: true,
                    ..Default::default()
                })?;
                Ok(ThreadSnapshot {
                    thread,
                    messages,
                    runs,
                    nodes,
                    patches,
                    attention_items,
                })
            })
            .await
            .map_err(RpcError::from)
    }

    pub async fn search(&self, query: &str, limit: u32) -> Result<ThreadSearchResult, RpcError> {
        let q = query.to_owned();
        let hits = self
            .store
            .run_read(move |s| s.search_messages(&q, limit))
            .await
            .map_err(RpcError::from)?;
        Ok(ThreadSearchResult { hits })
    }
}
