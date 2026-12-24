//! Shared, one-shot text inference for internal daemon tasks. Each attempt may
//! send the same instruction and input to a different configured provider.
mod codex;
#[cfg(test)]
pub(crate) use codex::Client as TestCodex;
mod config;
mod failover;
mod inference;
mod selector;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use legato_gateway::GatewayRuntime;
use serde::de::DeserializeOwned;
use tokio::sync::{Semaphore, watch};

use config::Catalog;
use failover::Cooldowns;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SmallModelError {
    #[error("no eligible model is available")]
    Unavailable,
    #[error("invalid inference input")]
    InvalidInput,
    #[error("no model returned a valid result")]
    InvalidResponse,
    #[error("all inference attempts failed")]
    InferenceFailed,
    #[error("could not access the model catalog")]
    ConfigError,
}

#[derive(Debug)]
struct Selection {
    catalog: Arc<Catalog>,
    changes: watch::Receiver<()>,
}

#[derive(Debug)]
pub struct SmallModel {
    gateway: Arc<GatewayRuntime>,
    codex: Option<PathBuf>,
    selection: Mutex<Selection>,
    permits: Semaphore,
    cooldowns: tokio::sync::Mutex<Cooldowns>,
    home: PathBuf,
}

impl SmallModel {
    pub(crate) fn new(gateway: Arc<GatewayRuntime>, home: PathBuf, codex: Option<PathBuf>) -> Self {
        let changes = gateway.vault.subscribe_config_changes();
        let previous = Catalog::load(&home).unwrap_or_default();
        let catalog = Arc::new(selector::rank(gateway.vault.list_providers(), &previous));
        if let Err(error) = catalog.persist(&home) {
            tracing::warn!(%error, "could not persist initial SmallModel catalog");
        }
        Self {
            gateway,
            codex,
            selection: Mutex::new(Selection { catalog, changes }),
            permits: Semaphore::new(config::CONCURRENCY),
            cooldowns: tokio::sync::Mutex::new(Cooldowns::default()),
            home,
        }
    }

    // A caller may arrive after provider.upsert returns but before the background
    // task wakes. Only the first reader of the change rebuilds the in-memory list.
    fn snapshot(&self) -> Result<Arc<Catalog>, SmallModelError> {
        let mut state = self
            .selection
            .lock()
            .map_err(|_| SmallModelError::ConfigError)?;
        if state.changes.has_changed().unwrap_or(false) {
            state.changes.borrow_and_update();
            state.catalog = Arc::new(selector::rank(
                self.gateway.vault.list_providers(),
                &state.catalog,
            ));
        }
        Ok(Arc::clone(&state.catalog))
    }

    // The background receiver is independent of the one used for cache invalidation.
    // It is the only writer after startup. Never hold a lock across disk or network I/O.
    pub(crate) async fn monitor(
        self: Arc<Self>,
        mut changes: watch::Receiver<()>,
        mut shutdown: watch::Receiver<bool>,
    ) {
        loop {
            tokio::select! {
                // Finish a pending write when a save and shutdown arrive together.
                biased;
                event = changes.changed() => if event.is_err() { break; },
                _ = shutdown.changed() => break,
            }
            let Ok(catalog) = self.snapshot() else { break };
            self.cooldowns.lock().await.prune(&catalog.candidates);
            let home = self.home.clone();
            match tokio::task::spawn_blocking(move || catalog.persist(&home)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::warn!(%error, "could not persist SmallModel catalog"),
                Err(error) => tracing::warn!(%error, "SmallModel cache writer failed"),
            }
        }
    }

    /// Return the first non-empty text response without creating a persistent chat.
    pub async fn generate(
        &self,
        instruction: &str,
        input: &str,
    ) -> Result<String, SmallModelError> {
        self.run(instruction, input, Some).await
    }

    /// Describe the desired fields in the instruction. A malformed or mistyped
    /// response advances to the next candidate, just like an unavailable model.
    pub async fn generate_json<T: DeserializeOwned>(
        &self,
        instruction: &str,
        input: &str,
    ) -> Result<T, SmallModelError> {
        if instruction.trim().is_empty() {
            return Err(SmallModelError::InvalidInput);
        }
        let instruction = format!("{instruction}\n{}", config::JSON_INSTRUCTION);
        self.run(&instruction, input, |text| {
            let text = text.trim();
            let json = text
                .strip_prefix("```json")
                .or_else(|| text.strip_prefix("```"))
                .and_then(|s| s.strip_suffix("```"))
                .unwrap_or(text);
            serde_json::from_str(json).ok()
        })
        .await
    }
}
