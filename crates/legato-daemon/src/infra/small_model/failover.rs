use std::collections::HashMap;
use std::time::Duration;

use legato_gateway::server::CompletionError;
use tokio::time::{Instant, timeout};

use super::config::{ATTEMPT_TIMEOUT, Candidate, MODEL_COOLDOWN};
use super::{SmallModel, SmallModelError, codex, config, inference};

#[derive(Debug, Default)]
pub(super) struct Cooldowns(HashMap<Candidate, Instant>);

impl Cooldowns {
    fn active(&self, candidate: &Candidate) -> bool {
        self.0
            .get(candidate)
            .is_some_and(|until| *until > Instant::now())
    }

    fn defer(&mut self, candidate: &Candidate, duration: Duration) {
        self.0.insert(candidate.clone(), Instant::now() + duration);
    }

    pub fn prune(&mut self, available: &[Candidate]) {
        let now = Instant::now();
        self.0
            .retain(|candidate, until| *until > now && available.contains(candidate));
    }
}

impl SmallModel {
    pub(super) async fn run<T>(
        &self,
        instruction: &str,
        input: &str,
        parse: impl Fn(String) -> Option<T>,
    ) -> Result<T, SmallModelError> {
        use SmallModelError as Error;

        if instruction.trim().is_empty() || input.trim().is_empty() {
            return Err(Error::InvalidInput);
        }

        // One permit per business request, held across the entire fallback chain.
        // Dropping the future cancels the current attempt and releases the permit.
        let _permit = self
            .permits
            .acquire()
            .await
            .map_err(|_| Error::Unavailable)?;
        let catalog = self.snapshot()?;
        // Only an empty provider registry authorizes use of the signed-in CLI.
        // Disabled, unconfigured, cooling or failed providers never opt into it.
        if catalog.candidates.is_empty()
            && self.gateway.vault.has_no_providers()
            && let Some(binary) = self.codex.as_deref()
        {
            let request = codex::complete(binary, &self.gateway.vault, instruction, input);
            let text = timeout(config::CODEX_TIMEOUT, request)
                .await
                .map_err(|_| Error::InferenceFailed)??;
            return parse(text).ok_or(Error::InvalidResponse);
        }
        let mut failure = Error::Unavailable;
        for candidate in &catalog.candidates {
            if self.cooldowns.lock().await.active(candidate) {
                continue;
            }
            let request = inference::complete(&self.gateway, candidate, instruction, input);
            match timeout(ATTEMPT_TIMEOUT, request).await {
                Ok(Ok(text)) => {
                    if let Some(value) = parse(text) {
                        return Ok(value);
                    }
                    // A schema mismatch for one task need not affect other tasks.
                    failure = Error::InvalidResponse;
                    continue;
                }
                Ok(Err(CompletionError::Unavailable)) => continue,
                Ok(Err(CompletionError::InvalidInput)) => return Err(Error::InvalidInput),
                Ok(Err(CompletionError::InvalidResponse)) => {
                    failure = Error::InvalidResponse;
                    continue;
                }
                Ok(Err(CompletionError::Provider)) => {} // Gateway tracks provider health.
                Ok(Err(CompletionError::Model { retry_after })) => {
                    self.cooldowns
                        .lock()
                        .await
                        .defer(candidate, retry_after.unwrap_or(MODEL_COOLDOWN));
                }
                Err(_) => self.cooldowns.lock().await.defer(candidate, MODEL_COOLDOWN),
            }
            if failure == Error::Unavailable {
                failure = Error::InferenceFailed;
            }
        }
        Err(failure)
    }
}
