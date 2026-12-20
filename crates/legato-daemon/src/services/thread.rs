mod title;

use std::sync::Arc;

use legato_db::Store;
use legato_protocol::{
    AttentionListParams, ErrorCode, PushEvent, RpcError, Thread, ThreadCreateParams,
    ThreadListParams, ThreadListResult, ThreadRenameParams, ThreadSearchResult, ThreadSnapshot,
    TitleSource,
};
use tokio::sync::Mutex;

use crate::infra::{EventPublisher, SmallModel};

/// Single source of truth for thread lifecycle, snapshots, and FTS5 message search.
/// Shared by both JSON-RPC (`rpc/thread.rs`) and built-in MCP tools (`legato_get_thread_context`,
/// `legato_search_threads`).
#[derive(Debug)]
pub struct ThreadService {
    store: Store,
    publisher: EventPublisher,
    small_model: Arc<SmallModel>,
    title_updates: Mutex<()>,
}

impl ThreadService {
    #[must_use]
    pub fn new(store: Store, publisher: EventPublisher, small_model: Arc<SmallModel>) -> Self {
        Self {
            store,
            publisher,
            small_model,
            title_updates: Mutex::new(()),
        }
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
                let (title, source) = if params.title_is_placeholder {
                    (title::placeholder(&params.title), TitleSource::Placeholder)
                } else {
                    (params.title.trim().to_owned(), TitleSource::Manual)
                };
                s.create_thread_with_source(
                    &params.workspace_id,
                    params.project_id.as_deref(),
                    if title.is_empty() {
                        "Untitled Thread"
                    } else {
                        &title
                    },
                    params.mode,
                    source,
                )
            })
            .await
            .map_err(RpcError::from)?;
        self.publisher
            .emit(PushEvent::ThreadUpdated(thread.clone()));
        Ok(thread)
    }

    pub async fn rename(&self, params: ThreadRenameParams) -> Result<Thread, RpcError> {
        self.update_title(params.thread_id, params.title, TitleSource::Manual)
            .await?
            .ok_or_else(|| RpcError::new(ErrorCode::NotFound, "thread not found"))
    }

    pub(crate) async fn auto_generate_title(&self, thread_id: String, input: String) {
        let id = thread_id.clone();
        // Check before sending any text, then guard the write again in SQLite.
        let source = self
            .store
            .run_read(move |s| Ok(s.get_thread(&id)?.title_source))
            .await;
        if !matches!(source, Ok(TitleSource::Placeholder)) {
            return;
        }
        if let Some(title) = title::generate(&self.small_model, &input).await
            && self
                .update_title(thread_id, title, TitleSource::Generated)
                .await
                .is_err()
        {
            tracing::warn!("could not persist generated thread title");
        }
    }

    async fn update_title(
        &self,
        thread_id: String,
        title: String,
        source: TitleSource,
    ) -> Result<Option<Thread>, RpcError> {
        if title.trim().is_empty() || title.trim().chars().any(char::is_control) {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "expected a non-empty, single-line title",
            ));
        }
        // Preserve publication order across simultaneous rename and generation.
        // No title lock is held during inference.
        let _guard = self.title_updates.lock().await;
        let updated = self
            .store
            .run_write(move |s| s.update_thread_title(&thread_id, title.trim(), source))
            .await?;
        if let Some(thread) = &updated {
            self.publisher
                .emit(PushEvent::ThreadUpdated(thread.clone()));
        }
        Ok(updated)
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
