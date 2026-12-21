use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use legato_db::Store;
use legato_protocol::{MemoryUpdatedEvent, PushEvent};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::infra::EventPublisher;
use crate::infra::error::MemoryError;
use crate::infra::sandbox::stays_within_workspace;

static AGENTS_MD_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

pub const LEGATO_BLOCK_BEGIN_PREFIX: &str = "<!-- legato:rules:begin";
pub const LEGATO_BLOCK_BEGIN_LINE: &str =
    "<!-- legato:rules:begin — 由 Legato 管理，可在应用内编辑 -->";
pub const LEGATO_BLOCK_END_LINE: &str = "<!-- legato:rules:end -->";

const MANAGED_BLOCK_END_PREFIX: &str = "<!-- legato:rules:end";

/// Locate exact byte span `[begin_start, end_end)` and inner slice `[inner_start, inner_end)`
/// of the Legato managed rules block inside `content`.
fn find_managed_block_spans(content: &str) -> Option<(usize, usize, usize, usize)> {
    let begin_start = content.find(LEGATO_BLOCK_BEGIN_PREFIX)?;
    let begin_close_rel = content[begin_start..].find("-->")?;
    let mut inner_start = begin_start + begin_close_rel + 3;
    if content[inner_start..].starts_with("\r\n") {
        inner_start += 2;
    } else if content[inner_start..].starts_with('\n') {
        inner_start += 1;
    }

    let end_rel = content[inner_start..].find(MANAGED_BLOCK_END_PREFIX)?;
    let inner_end = inner_start + end_rel;
    let end_close_rel = content[inner_end..].find("-->")?;
    let end_end = inner_end + end_close_rel + 3;

    Some((begin_start, end_end, inner_start, inner_end))
}

/// Parse the bullet rules inside `<!-- legato:rules:begin ... --> ... <!-- legato:rules:end -->`.
/// Returns `None` if no managed block exists in `content`.
pub fn parse_managed_block(content: &str) -> Option<Vec<String>> {
    let (_, _, inner_start, inner_end) = find_managed_block_spans(content)?;
    let inner = &content[inner_start..inner_end];
    let mut rules: Vec<String> = Vec::new();
    for raw_line in inner.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            let text = rest.trim();
            if !text.is_empty() {
                rules.push(text.to_owned());
            }
        } else if let Some(last) = rules.last_mut()
            && (raw_line.starts_with("  ") || raw_line.starts_with('\t'))
        {
            last.push('\n');
            last.push_str(trimmed);
        } else {
            rules.push(trimmed.to_owned());
        }
    }
    Some(rules)
}

/// Render the canonical managed block for `rules`.
pub fn render_managed_block(rules: &[String]) -> String {
    let mut out = String::new();
    out.push_str(LEGATO_BLOCK_BEGIN_LINE);
    out.push('\n');
    for rule in rules {
        let trimmed = rule.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut lines = trimmed.lines();
        if let Some(first) = lines.next() {
            out.push_str("- ");
            out.push_str(first.trim());
            out.push('\n');
            for cont in lines {
                let c = cont.trim();
                if !c.is_empty() {
                    out.push_str("  ");
                    out.push_str(c);
                    out.push('\n');
                }
            }
        }
    }
    out.push_str(LEGATO_BLOCK_END_LINE);
    out
}

/// Return the updated file contents after updating ONLY the Legato managed block,
/// preserving EVERY single byte outside the markers verbatim.
/// Returns `None` when no disk change is needed (idempotent diff-check or empty non-existent file).
pub fn apply_managed_block_to_text(existing: Option<&str>, rules: &[String]) -> Option<String> {
    let clean_rules: Vec<String> = rules
        .iter()
        .map(|r| r.trim().to_owned())
        .filter(|r| !r.is_empty())
        .collect();
    let rendered = render_managed_block(&clean_rules);

    match existing {
        Some(text) => {
            if let Some((begin_start, end_end, _, _)) = find_managed_block_spans(text) {
                let mut next = String::with_capacity(text.len() + rendered.len());
                next.push_str(&text[..begin_start]);
                next.push_str(&rendered);
                next.push_str(&text[end_end..]);
                if next == text { None } else { Some(next) }
            } else {
                if clean_rules.is_empty() {
                    return None;
                }
                let mut next = String::with_capacity(text.len() + rendered.len() + 4);
                next.push_str(text);
                if !text.is_empty() {
                    if text.ends_with("\n\n") || text.ends_with("\r\n\r\n") {
                        // Already separated cleanly.
                    } else if text.ends_with('\n') {
                        next.push('\n');
                    } else {
                        next.push_str("\n\n");
                    }
                }
                next.push_str(&rendered);
                next.push('\n');
                if next == text { None } else { Some(next) }
            }
        }
        None => {
            if clean_rules.is_empty() {
                return None;
            }
            Some(format!("{rendered}\n"))
        }
    }
}

/// Remove the Legato managed block from `content` (used when extracting non-managed repo instructions
/// for context injection or import scanning).
pub fn strip_managed_block(content: &str) -> String {
    let Some((begin_start, end_end, _, _)) = find_managed_block_spans(content) else {
        return content.to_owned();
    };
    let mut out = String::with_capacity(content.len());
    out.push_str(content[..begin_start].trim_end());
    let after = content[end_end..].trim_start();
    if !out.is_empty() && !after.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(after);
    out
}

/// Write active `SharedAgentsMd` rules into `<workspace_root>/AGENTS.md` inside the managed block.
/// - Does NOT create `AGENTS.md` until at least one shared rule exists.
/// - Diff-checks before writing so unchanged files produce zero disk writes / git diffs.
/// - Returns a typed `MemoryError` when directory/file is read-only so callers can handle fallback.
pub fn write_shared_rules_to_agents_md(
    workspace_root: &Path,
    rules: &[String],
) -> Result<bool, MemoryError> {
    if !workspace_root.is_dir() {
        return Err(MemoryError::WorkspaceDirMissing(
            workspace_root.display().to_string(),
        ));
    }
    let agents_path = workspace_root.join("AGENTS.md");
    if agents_path.symlink_metadata().is_ok()
        && !stays_within_workspace(workspace_root, &agents_path)
    {
        return Err(MemoryError::PathOutsideWorkspace);
    }

    let _guard = AGENTS_MD_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let existing = if agents_path.exists() {
        Some(
            std::fs::read_to_string(&agents_path)
                .map_err(|err| MemoryError::AgentsMdRead(err.to_string()))?,
        )
    } else {
        None
    };

    let Some(updated) = apply_managed_block_to_text(existing.as_deref(), rules) else {
        return Ok(false);
    };

    // Atomic temp-file-in-same-dir + sync + rename so concurrent writers or mid-write crashes
    // can never truncate or corrupt AGENTS.md.
    let tmp_path = workspace_root.join(format!(
        ".AGENTS.md.legato.{}.tmp",
        Uuid::new_v4().simple()
    ));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp_path)?;
        f.write_all(updated.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp_path, &agents_path)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(MemoryError::AgentsMdWrite(err.to_string()));
    }
    Ok(true)
}

/// Reconcile active `SharedAgentsMd` rules in SQLite with the managed block of `<workspace_root>/AGENTS.md`.
/// Returns `Ok(true)` if any database change occurred.
pub fn sync_workspace_from_agents_md(
    store: &Store,
    workspace_id: &str,
    workspace_root: &Path,
) -> Result<bool, MemoryError> {
    let agents_path = workspace_root.join("AGENTS.md");
    if !agents_path.is_file() || !stays_within_workspace(workspace_root, &agents_path) {
        return Ok(false);
    }
    let Ok(content) = std::fs::read_to_string(&agents_path) else {
        return Ok(false);
    };
    let Some(bullets) = parse_managed_block(&content) else {
        return Ok(false);
    };
    store
        .sync_shared_agents_md_rules(workspace_id, &bullets)
        .map_err(MemoryError::from)
}

/// Write the workspace's current active `SharedAgentsMd` rules from SQLite out to `<workspace_root>/AGENTS.md`.
pub fn flush_workspace_shared_rules_to_disk(
    store: &Store,
    workspace_id: &str,
) -> Result<bool, MemoryError> {
    let ws = store.get_workspace(workspace_id)?;
    let shared_rules: Vec<String> = store
        .list_shared_agents_md_rules(workspace_id)?
        .into_iter()
        .map(|item| item.content_md)
        .collect();
    write_shared_rules_to_agents_md(Path::new(&ws.root_path), &shared_rules)
}

/// Lightweight background task monitoring every registered workspace's `AGENTS.md` for external edits
/// (manual edit or `git pull`), re-parsing the managed block and pushing `MemoryUpdated` in real time.
/// Returns its `JoinHandle` so lifecycle managers can track and await graceful shutdown.
pub fn spawn_agents_md_watcher(
    store: Store,
    publisher: EventPublisher,
    mut shutdown_rx: tokio::sync::watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut last_seen: HashMap<String, (Option<SystemTime>, u64)> = HashMap::new();
        let mut interval = tokio::time::interval(Duration::from_millis(800));
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = interval.tick() => {
                    let st = store.clone();
                    let workspaces = tokio::task::spawn_blocking(move || st.list_workspaces())
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or_default();
                    for ws in workspaces {
                        let root = PathBuf::from(&ws.root_path);
                        let agents_path = root.join("AGENTS.md");
                        let Ok(meta) = tokio::fs::metadata(&agents_path).await else {
                            continue;
                        };
                        let stamp = (meta.modified().ok(), meta.len());
                        let prev = last_seen.get(&ws.id).copied();
                        if prev == Some(stamp) {
                            continue;
                        }
                        last_seen.insert(ws.id.clone(), stamp);
                        let sync_store = store.clone();
                        let ws_id = ws.id.clone();
                        let changed = tokio::task::spawn_blocking(move || {
                            sync_workspace_from_agents_md(&sync_store, &ws_id, &root)
                        })
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or(false);
                        if changed {
                            let global_rev = store
                                .run_read(Store::current_memory_rev)
                                .await
                                .unwrap_or(0);
                            publisher.emit(PushEvent::MemoryUpdated(MemoryUpdatedEvent {
                                workspace_id: Some(ws.id),
                                memory_id: None,
                                global_rev,
                            }));
                        }
                    }
                }
            }
        }
    })
}
