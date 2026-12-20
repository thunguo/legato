pub mod client;
pub mod mcp_stdio;
pub mod paths;

pub use client::{DaemonClient, UpgradeNegotiation};
pub use paths::{default_db_path, default_home_dir, default_socket_path};
