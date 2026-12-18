pub mod adapter;
mod automation;
pub mod catalog;
pub mod changes;
mod citations;
pub mod client;
mod codex;
mod connectors;
mod context;
pub mod continuity;
mod copies;
pub mod db;
mod delivery;
mod editor;
pub mod execution;
mod forge;
mod guidance;
pub mod hub;
mod inbox;
mod interaction;
pub mod live;
mod mandates;
mod media;
mod memory;
pub mod mission;
mod mix;
pub mod objectives;
pub mod outcomes;
mod probe;
mod quota;
mod recall;
mod resources;
mod review;
mod rounds;
pub mod service;
mod spaces;
mod storage;
mod tasks;
mod terminal;
mod timeline;

mod transport;
mod workflow;
mod workspace;
use anyhow::{Context, Result};
use std::{env, path::PathBuf};

pub fn default_home() -> Result<PathBuf> {
    if let Some(path) = env::var_os("LEGATO_HOME") {
        return Ok(path.into());
    }
    #[cfg(target_os = "macos")]
    let path = PathBuf::from(env::var_os("HOME").context("请指定 --home")?)
        .join("Library/Application Support/com.legato.app");
    #[cfg(windows)]
    let path = PathBuf::from(env::var_os("LOCALAPPDATA").context("请指定 --home")?).join("Legato");
    #[cfg(not(any(windows, target_os = "macos")))]
    let path = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|s| PathBuf::from(s).join(".local/share")))
        .context("请指定 --home")?
        .join("legato");
    Ok(path)
}
#[cfg(test)]
mod tests;

#[cfg(test)]
mod round_tests;

#[cfg(test)]
mod memory_tests;

#[cfg(test)]
mod review_tests;

#[cfg(test)]
mod daily_tests;

#[cfg(test)]
mod media_tests;

#[cfg(test)]
mod continuity_tests;
#[cfg(test)]
mod engineering_tests;

#[cfg(test)]
mod outcome_tests;

#[cfg(test)]
mod goal_tests;
