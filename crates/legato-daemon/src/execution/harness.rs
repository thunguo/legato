mod adapters;
pub mod command_compiler;
mod discovery;
pub mod injection;
pub mod prewarm;
pub use crate::infra::process_group;
pub mod registry;
pub mod subprocess;

#[cfg(test)]
mod tests;

pub use crate::infra::harness_specs::{ALL_HARNESSES, HarnessSpec, find_harness};
pub use prewarm::global_harness_standby_pool;
pub use registry::{AgentRegistry, extract_https_url, run_setup_command_streaming};
