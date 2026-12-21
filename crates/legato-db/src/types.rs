use legato_protocol::{
    AttentionDecision, AttentionItem, AttentionKind, AttentionMessage, AttentionOption,
    AttentionSummary, AttentionSummaryState,
};

/// Unified atomic compare-and-swap outcome across thread active-run claims,
/// run status transitions, node attempt epochs, and worktree lease epochs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CasOutcome<T> {
    Applied(T),
    Stale {
        current_epoch: i64,
        current_status: String,
    },
}

impl<T> CasOutcome<T> {
    pub fn is_applied(&self) -> bool {
        matches!(self, Self::Applied(_))
    }

    pub fn into_applied(self) -> Option<T> {
        match self {
            Self::Applied(v) => Some(v),
            Self::Stale { .. } => None,
        }
    }
}

/// Input descriptor for creating a new `AttentionItem` via `AttentionBus::raise`.
#[derive(Debug, Clone)]
pub struct NewAttentionItem {
    pub kind: AttentionKind,
    pub workspace_id: String,
    pub workspace_name: String,
    pub thread_id: String,
    pub thread_title: String,
    pub run_id: Option<String>,
    pub node_id: Option<String>,
    pub agent_id: Option<String>,
    pub slot_key: Option<String>,
    pub slot_label: Option<String>,
    pub group_key: Option<String>,
    pub title: String,
    pub question: String,
    pub consequence: String,
    pub evidence_json: String,
    pub options: Vec<AttentionOption>,
    pub original_input: String,
    pub summary: Option<AttentionSummary>,
    pub summary_state: AttentionSummaryState,
    pub resolver_ref: Option<String>,
}

/// Persisted outbox row for durable decision delivery.
#[derive(Debug, Clone)]
pub struct AttentionOutboxEntry {
    pub id: String,
    pub item_id: String,
    pub item_version: i64,
    pub client_request_id: String,
    pub payload_json: String,
    pub status: String,
    pub attempts: i64,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub delivered_at: Option<i64>,
}

/// Result of atomically recording a user resolve decision into `attention_items` + `attention_outbox`.
#[derive(Debug, Clone)]
pub enum BeginResolveOutcome {
    Accepted {
        item: AttentionItem,
        outbox_id: String,
        decision: AttentionDecision,
    },
    IdempotentReplay {
        item: AttentionItem,
        outbox_id: String,
        outbox_status: String,
    },
    Conflict {
        latest_item: AttentionItem,
    },
}

/// Result of atomically recording a follow-up ask question on an `AttentionItem`.
#[derive(Debug, Clone)]
pub enum CreateAskOutcome {
    Created {
        item: AttentionItem,
        message: AttentionMessage,
    },
    IdempotentReplay {
        item: AttentionItem,
        message: AttentionMessage,
    },
    Conflict {
        latest_item: AttentionItem,
    },
}
