use super::RunStatus;
use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// UI data only. Native tool identifiers, model input and raw operations stay in the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct BoardFact {
    pub id: String,
    pub label: String,
    pub status: String,
    pub detail: String,
    pub patch_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct BoardSegment {
    pub op: String,
    pub points: Vec<u16>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct BoardObject {
    pub id: String,
    pub shape: String,
    pub label: String,
    pub source: Option<String>,
    pub parent: Option<String>,
    pub illustration: bool,
    pub layout: String,
    pub tone: String,
    pub hidden: bool,
    pub at: BTreeMap<String, String>,
    pub x: Option<u16>,
    pub y: Option<u16>,
    pub aspect: Vec<u16>,
    pub segments: Vec<BoardSegment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct BoardEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub relation: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct BoardCard {
    pub id: String,
    pub title: String,
    pub objects: Vec<BoardObject>,
    pub edges: Vec<BoardEdge>,
    /// Projected at read time from the run's sole fact store.
    #[serde(default)]
    pub facts: Vec<BoardFact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct BoardView {
    pub run_id: String,
    pub revision: u64,
    pub run_status: RunStatus,
    pub partial_history: bool,
    /// Ordered full snapshot on watch, changed cards only on push.
    pub cards: Vec<BoardCard>,
    pub pending: Vec<BoardFact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunBoardWatchParams {
    pub run_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunBoardWatchResult {
    pub board: Option<BoardView>,
}
