//! All SmallModel policy and persistence. This file is a cache of ordering
//! preferences only. Native CLI credentials and model availability stay with Codex.
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

pub(super) const FILE: &str = "small-model.json";
pub(super) const CONCURRENCY: usize = 3;
pub(super) const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);
// The cold CLI path includes process startup, account and catalog discovery.
pub(super) const CODEX_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const CODEX_MODEL: &str = "gpt-5.6-luna";
pub(super) const MODEL_COOLDOWN: Duration = Duration::from_secs(30);
pub(super) const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
pub(super) const JSON_INSTRUCTION: &str =
    "Return only valid JSON matching the requested structure. Do not use Markdown fences.";

pub(super) const EXACT_TIERS: &[(&str, u8)] = &[
    ("gpt-5-nano", 0),
    ("gpt-4.1-nano", 0),
    ("gemini-2.5-flash-lite", 0),
    ("gpt-4o-mini", 1),
    ("claude-haiku-4-5", 1),
    ("gemini-2.5-flash", 1),
    ("gpt-4o", 2),
    ("gpt-4.1", 2),
    ("gpt-5", 2),
    ("deepseek-chat", 2),
    ("deepseek-r1", 3),
    ("o1", 3),
    ("o3", 3),
];
// Match complete tokens, in order. More specific phrases precede their parts.
pub(super) const FEATURE_TIERS: &[(&[&str], u8)] = &[
    (&["nano"], 0),
    (&["flash", "lite"], 0),
    (&["mini"], 1),
    (&["haiku"], 1),
    (&["flash"], 1),
    (&["air"], 1),
    (&["lite"], 1),
    (&["pro"], 3),
    (&["opus"], 3),
    (&["reasoner"], 3),
    (&["sonnet"], 2),
    (&["chat"], 2),
    (&["standard"], 2),
    (&["gpt"], 2),
];
pub(super) const UNKNOWN_TIER: u8 = 4;
pub(super) const NON_TEXT: &[&str] = &[
    "embed",
    "embedding",
    "embeddings",
    "rerank",
    "reranker",
    "image",
    "imagen",
    "whisper",
    "tts",
    "asr",
    "transcribe",
    "audio",
    "video",
    "moderation",
    "sora",
];
pub(super) const NON_TEXT_PREFIXES: &[&str] = &["dall-e", "stable-diffusion", "text-to-speech"];

#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Candidate {
    pub provider_id: String,
    pub model: String,
    pub tier: u8,
}

#[derive(Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Catalog {
    pub candidates: Vec<Candidate>,
}

impl Catalog {
    pub fn load(home: &Path) -> Option<Self> {
        serde_json::from_reader(std::fs::File::open(home.join(FILE)).ok()?).ok()
    }

    pub fn persist(&self, home: &Path) -> io::Result<()> {
        if Self::load(home).as_ref() == Some(self) {
            return Ok(());
        }
        let mut temp = NamedTempFile::new_in(home)?;
        serde_json::to_writer_pretty(&mut temp, self)?;
        temp.write_all(b"\n")?;
        temp.as_file().sync_all()?;
        temp.persist(home.join(FILE))?;
        Ok(())
    }
}
