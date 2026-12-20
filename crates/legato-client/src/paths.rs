use std::path::PathBuf;

/// Resolve Legato v2's default home directory (`LEGATO_HOME`, else `~/.legato-v2`).
#[must_use]
pub fn default_home_dir() -> PathBuf {
    std::env::var_os("LEGATO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".legato-v2")))
        .unwrap_or_else(|| PathBuf::from(".legato-v2"))
}

/// Default Unix Domain Socket path (`<LEGATO_HOME>/legatod.sock`).
#[must_use]
pub fn default_socket_path() -> PathBuf {
    default_home_dir().join("legatod.sock")
}

/// Default SQLite database path (`<LEGATO_HOME>/legato.sqlite3`).
#[must_use]
pub fn default_db_path() -> PathBuf {
    default_home_dir().join("legato.sqlite3")
}
