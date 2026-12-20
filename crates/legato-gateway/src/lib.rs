//! Legato Local AI Gateway: independent, Magpie-grade multi-protocol loopback gateway.
//!
//! Capabilities:
//! - Bidirectional streaming & non-streaming translation across Anthropic Messages (`/v1/messages`),
//!   OpenAI Chat (`/v1/chat/completions`), OpenAI Responses (`/v1/responses`), and Gemini (`/v1beta/models/*`).
//! - Zero-loss pass-through when inbound and upstream share the same wire protocol.
//! - Pre-first-byte invisible failover with backoff cooldown ladders & host-scoped circuit breaking.
//! - Encrypted ChaCha20-Poly1305 API key vault & zero-pollution per-agent bindings, completely isolated
//!   from any external gateway such as Magpie (`127.0.0.1:3425`).

pub mod codecs;
pub mod config;
pub mod ir;
pub mod presets;
pub mod resilience;
pub mod secrets;
pub mod server;
pub mod sse;

pub use config::{
    ProviderRecord, ProviderVault, ProviderView, RoutingGroupRecord, RoutingMember, VaultError,
    extract_host, is_loopback_url,
};
pub use ir::WireProtocol;
pub use presets::{ProviderPreset, builtin_presets};
pub use resilience::{HealthState, ProviderHealthSnapshot, ResilienceTracker, RoutingStrategy};
pub use secrets::{SecretStore, mask_secret};
pub use server::{
    GatewayError, GatewayHandle, GatewayRuntime, GatewayStatusSnapshot, LocalEngineSnapshot,
    ProviderTestResult, start_gateway,
};

#[cfg(test)]
mod tests;
