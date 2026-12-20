use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use legato_db::Store;
use legato_protocol::{
    ErrorCode, MemoryExportToCliParams, MemoryExportToCliResult, MemoryImportCandidate, MemoryKind,
    MemoryListParams, MemoryScope, MemoryState, MemoryUpdatedEvent, PushEvent, RpcError,
};
use sha2::{Digest, Sha256};

use crate::attention_bus::EventPublisher;
use crate::sandbox::stays_within_workspace;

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
/// - Returns a clear permission error when directory/file is read-only so UI can fall back to `local`.
pub fn write_shared_rules_to_agents_md(
    workspace_root: &Path,
    rules: &[String],
) -> Result<bool, RpcError> {
    if !workspace_root.is_dir() {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!(
                "工作区目录不存在（{}），无法写入 AGENTS.md，可改存为「仅自己（本机）」",
                workspace_root.display()
            ),
        ));
    }
    let agents_path = workspace_root.join("AGENTS.md");
    if agents_path.symlink_metadata().is_ok()
        && !stays_within_workspace(workspace_root, &agents_path)
    {
        return Err(RpcError::new(
            ErrorCode::IoError,
            "AGENTS.md 路径越界，已拒绝写入，可改存为「仅自己（本机）」",
        ));
    }

    let existing = if agents_path.exists() {
        Some(std::fs::read_to_string(&agents_path).map_err(|err| {
            RpcError::new(
                ErrorCode::IoError,
                format!("无法读取工作区 AGENTS.md：{err}，可改存为「仅自己（本机）」"),
            )
        })?)
    } else {
        None
    };

    let Some(updated) = apply_managed_block_to_text(existing.as_deref(), rules) else {
        return Ok(false);
    };

    std::fs::write(&agents_path, updated).map_err(|err| {
        RpcError::new(
            ErrorCode::IoError,
            format!(
                "无法写入工作区 AGENTS.md（可能为只读目录或无权限：{err}），可改存为「仅自己（本机）」"
            ),
        )
    })?;
    Ok(true)
}

/// Reconcile active `SharedAgentsMd` rules in SQLite with the managed block of `<workspace_root>/AGENTS.md`.
/// Returns `Ok(true)` if any database change occurred.
pub fn sync_workspace_from_agents_md(
    store: &Store,
    workspace_id: &str,
    workspace_root: &Path,
) -> Result<bool, RpcError> {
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
        .map_err(RpcError::from)
}

/// Write the workspace's current active `SharedAgentsMd` rules from SQLite out to `<workspace_root>/AGENTS.md`.
pub fn flush_workspace_shared_rules_to_disk(
    store: &Store,
    workspace_id: &str,
) -> Result<bool, RpcError> {
    let ws = store
        .get_workspace(workspace_id)
        .map_err(RpcError::from)?;
    let shared_rules: Vec<String> = store
        .list_shared_agents_md_rules(workspace_id)
        .map_err(RpcError::from)?
        .into_iter()
        .map(|item| item.content_md)
        .collect();
    write_shared_rules_to_agents_md(Path::new(&ws.root_path), &shared_rules)
}

/// Lightweight background task monitoring every registered workspace's `AGENTS.md` for external edits
/// (manual edit or `git pull`), re-parsing the managed block and pushing `MemoryUpdated` in real time.
pub fn spawn_agents_md_watcher(
    store: Store,
    publisher: EventPublisher,
    mut shutdown_rx: tokio::sync::watch::Receiver<bool>,
) {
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
                    let Ok(workspaces) = store.list_workspaces() else {
                        continue;
                    };
                    for ws in workspaces {
                        let root = PathBuf::from(&ws.root_path);
                        let agents_path = root.join("AGENTS.md");
                        let Ok(meta) = std::fs::metadata(&agents_path) else {
                            continue;
                        };
                        let stamp = (meta.modified().ok(), meta.len());
                        let prev = last_seen.get(&ws.id).copied();
                        if prev == Some(stamp) {
                            continue;
                        }
                        last_seen.insert(ws.id.clone(), stamp);
                        if let Ok(true) = sync_workspace_from_agents_md(&store, &ws.id, &root) {
                            let global_rev = store.current_memory_rev().unwrap_or(0);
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
    });
}

/// First-run read-only scan of existing rule files (§5.3).
/// NEVER mutates any scanned file on disk!
pub fn scan_import_candidates(
    store: &Store,
    workspace_id: Option<&str>,
    workspace_root: Option<&Path>,
    home_override: Option<&Path>,
) -> Result<Vec<MemoryImportCandidate>, RpcError> {
    let existing_items = store
        .list_memory_items(&MemoryListParams {
            scope: None,
            workspace_id: workspace_id.map(str::to_owned),
            kind: None,
            state: None,
            query: None,
        })
        .map_err(RpcError::from)?;
    let existing_norms: HashSet<String> = existing_items
        .into_iter()
        .filter(|i| i.state != MemoryState::Archived)
        .map(|i| normalize_candidate_text(&i.content_md))
        .collect();

    let mut candidates: Vec<MemoryImportCandidate> = Vec::new();
    let mut seen_keys: HashSet<(MemoryScope, String)> = HashSet::new();

    // 1. Workspace-scoped sources: AGENTS.md (outside Legato managed block), CLAUDE.md, .cursor/rules/*
    if let Some(root) = workspace_root.filter(|p| p.is_dir()) {
        let agents_md = root.join("AGENTS.md");
        if agents_md.is_file()
            && stays_within_workspace(root, &agents_md)
            && let Ok(raw) = std::fs::read_to_string(&agents_md)
        {
            let outside = strip_managed_block(&raw);
            collect_candidates_from_markdown(
                &outside,
                MemoryScope::Workspace,
                &agents_md.display().to_string(),
                "AGENTS.md",
                &existing_norms,
                &mut seen_keys,
                &mut candidates,
            );
        }

        let claude_md = root.join("CLAUDE.md");
        if claude_md.is_file()
            && stays_within_workspace(root, &claude_md)
            && let Ok(raw) = std::fs::read_to_string(&claude_md)
        {
            collect_candidates_from_markdown(
                &raw,
                MemoryScope::Workspace,
                &claude_md.display().to_string(),
                "CLAUDE.md",
                &existing_norms,
                &mut seen_keys,
                &mut candidates,
            );
        }

        let cursor_rules_dir = root.join(".cursor").join("rules");
        if cursor_rules_dir.is_dir()
            && stays_within_workspace(root, &cursor_rules_dir)
            && let Ok(entries) = std::fs::read_dir(&cursor_rules_dir)
        {
            let mut files: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && matches!(
                            p.extension().and_then(|e| e.to_str()),
                            Some("md" | "mdc" | "txt")
                        )
                })
                .collect();
            files.sort();
            for path in files {
                if !stays_within_workspace(root, &path) {
                    continue;
                }
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("rule.mdc");
                if let Ok(raw) = std::fs::read_to_string(&path) {
                    collect_candidates_from_markdown(
                        &raw,
                        MemoryScope::Workspace,
                        &path.display().to_string(),
                        &format!(".cursor/rules/{fname}"),
                        &existing_norms,
                        &mut seen_keys,
                        &mut candidates,
                    );
                }
            }
        }
    }

    // 2. Personal (global CLI) sources — READ-ONLY! Never written unless user explicitly triggers export_to_cli.
    let home_dir = home_override
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from));
    if let Some(home) = home_dir {
        for (rel_parts, label) in [
            (&[".claude", "CLAUDE.md"][..], "~/.claude/CLAUDE.md"),
            (&[".codex", "AGENTS.md"][..], "~/.codex/AGENTS.md"),
        ] {
            let mut full = home.clone();
            for part in rel_parts {
                full.push(part);
            }
            if full.is_file()
                && let Ok(raw) = std::fs::read_to_string(&full)
            {
                let outside = strip_managed_block(&raw);
                collect_candidates_from_markdown(
                    &outside,
                    MemoryScope::Personal,
                    &full.display().to_string(),
                    label,
                    &existing_norms,
                    &mut seen_keys,
                    &mut candidates,
                );
            }
        }
    }

    Ok(candidates)
}

fn collect_candidates_from_markdown(
    raw: &str,
    scope: MemoryScope,
    source_path: &str,
    source_label: &str,
    existing_norms: &HashSet<String>,
    seen_keys: &mut HashSet<(MemoryScope, String)>,
    out: &mut Vec<MemoryImportCandidate>,
) {
    let entries = extract_rules_from_markdown(raw);
    for text in entries {
        let norm = normalize_candidate_text(&text);
        if norm.len() < 4 || !seen_keys.insert((scope, norm.clone())) {
            continue;
        }
        let mut hasher = Sha256::new();
        hasher.update(source_path.as_bytes());
        hasher.update(b"::");
        hasher.update(norm.as_bytes());
        let digest = hasher.finalize();
        let mut id = String::from("imp_");
        for byte in &digest[..6] {
            use std::fmt::Write as _;
            let _ = write!(&mut id, "{byte:02x}");
        }
        let already_imported = existing_norms.contains(&norm);
        out.push(MemoryImportCandidate {
            id,
            scope,
            kind: MemoryKind::Rule,
            content_md: text,
            source_path: source_path.to_owned(),
            source_label: source_label.to_owned(),
            already_imported,
        });
    }
}

/// Parse markdown bullets or concise standalone directives from rule docs,
/// skipping YAML frontmatter, fenced code blocks, HTML comments, and headings.
fn extract_rules_from_markdown(raw: &str) -> Vec<String> {
    let mut lines = raw.lines().peekable();
    // Skip optional YAML frontmatter (`--- ... ---`).
    if lines.peek().is_some_and(|l| l.trim() == "---") {
        let _ = lines.next();
        for l in lines.by_ref() {
            if l.trim() == "---" {
                break;
            }
        }
    }

    let mut bullets: Vec<String> = Vec::new();
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current_para = String::new();
    let mut in_fence = false;

    let flush_para = |buf: &mut String, out: &mut Vec<String>| {
        let text = buf.trim();
        let len = text.chars().count();
        if (8..=480).contains(&len) {
            out.push(text.to_owned());
        }
        buf.clear();
    };

    for raw_line in lines {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            flush_para(&mut current_para, &mut paragraphs);
            in_fence = !in_fence;
            continue;
        }
        if in_fence
            || trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with("<!--")
            || trimmed.starts_with("---")
            || trimmed.starts_with('|')
        {
            flush_para(&mut current_para, &mut paragraphs);
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| strip_numbered_list_prefix(trimmed))
        {
            flush_para(&mut current_para, &mut paragraphs);
            let text = rest.trim();
            if text.chars().count() >= 4 && text.chars().count() <= 320 {
                bullets.push(text.to_owned());
            }
        } else {
            if !current_para.is_empty() {
                current_para.push(' ');
            }
            current_para.push_str(trimmed);
        }
    }
    flush_para(&mut current_para, &mut paragraphs);

    let chosen = if !bullets.is_empty() {
        bullets
    } else {
        paragraphs
    };
    chosen.into_iter().take(40).collect()
}

fn strip_numbered_list_prefix(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > 0 && i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1] == b' ' {
        Some(&s[i + 2..])
    } else {
        None
    }
}

fn cli_global_rules_relative_path(agent_id: &str) -> Option<&'static [&'static str]> {
    match agent_id.trim().to_ascii_lowercase().as_str() {
        "claude" | "claude-code" => Some(&[".claude", "CLAUDE.md"]),
        "codex" | "codex-cli" => Some(&[".codex", "AGENTS.md"]),
        "agy" | "antigravity" => Some(&[".gemini", "GEMINI.md"]),
        "kimi" | "kimi-code" => Some(&[".kimi", "AGENTS.md"]),
        "opencode" => Some(&[".config", "opencode", "AGENTS.md"]),
        "dsh" | "deepseek" | "deepseek-cli" => Some(&[".dsh", "AGENTS.md"]),
        "pi" => Some(&[".pi", "AGENTS.md"]),
        _ => None,
    }
}

/// Explicitly triggered manual export of active Legato rules & memories to a single CLI's global
/// instructions file (D4).
///
/// - NEVER called automatically — only via the user-invoked `memory.export_to_cli` RPC.
/// - Creates a timestamped byte-for-byte backup (`<file>.legato-backup-<unix_ms>`) before modifying
///   any existing file on disk.
/// - Writes strictly inside `<!-- legato:rules:begin ... --> ... <!-- legato:rules:end -->`, leaving
///   all existing bytes outside the managed block verbatim.
pub fn export_memory_to_cli(
    store: &Store,
    params: &MemoryExportToCliParams,
    home_override: Option<&Path>,
) -> Result<MemoryExportToCliResult, RpcError> {
    let rel_parts = cli_global_rules_relative_path(&params.agent_id).ok_or_else(|| {
        RpcError::new(
            ErrorCode::InvalidParams,
            format!("不支持导出到未知执行者：{}", params.agent_id),
        )
    })?;
    let home = home_override
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .ok_or_else(|| RpcError::new(ErrorCode::IoError, "无法定位用户主目录 HOME"))?;

    let mut target = home;
    for part in rel_parts {
        target.push(part);
    }

    let ws_id = match params.scope {
        MemoryScope::Personal => None,
        MemoryScope::Workspace => {
            let wid = params
                .workspace_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        "导出工作区记忆时必须提供 workspace_id",
                    )
                })?;
            Some(wid.to_owned())
        }
    };

    let items = store
        .list_memory_items(&MemoryListParams {
            scope: Some(params.scope),
            workspace_id: ws_id,
            kind: None,
            state: Some(MemoryState::Active),
            query: None,
        })
        .map_err(RpcError::from)?;

    let mut rules: Vec<String> = Vec::new();
    let mut memories: Vec<String> = Vec::new();
    for item in items {
        let text = item.content_md.trim();
        if text.is_empty() {
            continue;
        }
        match item.kind {
            MemoryKind::Rule => rules.push(text.to_owned()),
            MemoryKind::Memory => memories.push(text.to_owned()),
        }
    }
    let mut exported = rules;
    exported.extend(memories);

    if exported.is_empty() {
        return Ok(MemoryExportToCliResult {
            target_path: target.display().to_string(),
            backup_path: None,
            exported_count: 0,
        });
    }

    let existing = if target.is_file() {
        Some(std::fs::read_to_string(&target).map_err(|err| {
            RpcError::new(
                ErrorCode::IoError,
                format!("无法读取目标文件 {}：{err}", target.display()),
            )
        })?)
    } else {
        None
    };

    let Some(updated) = apply_managed_block_to_text(existing.as_deref(), &exported) else {
        return Ok(MemoryExportToCliResult {
            target_path: target.display().to_string(),
            backup_path: None,
            exported_count: exported.len(),
        });
    };

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|err| {
            RpcError::new(
                ErrorCode::IoError,
                format!("无法创建目录 {}：{err}", parent.display()),
            )
        })?;
    }

    let backup_path = if target.is_file() {
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let file_name = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("AGENTS.md");
        let backup = target.with_file_name(format!("{file_name}.legato-backup-{ts_ms}"));
        std::fs::copy(&target, &backup).map_err(|err| {
            RpcError::new(
                ErrorCode::IoError,
                format!("写入前备份失败（{}）：{err}", backup.display()),
            )
        })?;
        Some(backup.display().to_string())
    } else {
        None
    };

    std::fs::write(&target, updated).map_err(|err| {
        RpcError::new(
            ErrorCode::IoError,
            format!("无法写入目标文件 {}：{err}", target.display()),
        )
    })?;

    Ok(MemoryExportToCliResult {
        target_path: target.display().to_string(),
        backup_path,
        exported_count: exported.len(),
    })
}

fn normalize_candidate_text(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use legato_protocol::{IsolationMode, MemoryStorage, MemoryUpsertParams, WorkspaceMode};

    #[test]
    fn agents_md_managed_block_preserves_outside_bytes_verbatim_and_is_idempotent()
    -> Result<(), Box<dyn std::error::Error>> {
        let prefix = "# Team Hand-Written Guide\r\n\r\nKeep  exact   spacing!\n  > Quoted note\n\n";
        let suffix = "\n\n## Footer\nDo NOT touch\tthis\ttabbed\tline.\r\n";
        let initial = format!(
            "{prefix}{LEGATO_BLOCK_BEGIN_LINE}\n- Old rule 1\n{LEGATO_BLOCK_END_LINE}{suffix}"
        );

        let rules = vec![
            "使用 pnpm，不要使用 npm".to_owned(),
            "v2 分支不要修改 runtime/".to_owned(),
        ];
        let updated = apply_managed_block_to_text(Some(&initial), &rules)
            .ok_or("expected updated text")?;
        assert!(updated.starts_with(prefix), "prefix bytes must be identical");
        assert!(updated.ends_with(suffix), "suffix bytes must be identical");
        assert_eq!(parse_managed_block(&updated), Some(rules.clone()));

        // Idempotent second write produces None (zero diff!)
        assert_eq!(apply_managed_block_to_text(Some(&updated), &rules), None);
        Ok(())
    }

    #[test]
    fn agents_md_not_created_when_empty_and_created_on_first_shared_rule()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let changed_empty = write_shared_rules_to_agents_md(dir.path(), &[])?;
        assert!(!changed_empty);
        assert!(!dir.path().join("AGENTS.md").exists());

        let rules = vec!["Always run cargo test".to_owned()];
        let changed = write_shared_rules_to_agents_md(dir.path(), &rules)?;
        assert!(changed);
        assert!(dir.path().join("AGENTS.md").exists());

        // Second call with identical rules does nothing
        assert!(!write_shared_rules_to_agents_md(dir.path(), &rules)?);
        Ok(())
    }

    #[test]
    fn external_edit_to_agents_md_syncs_back_to_store() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = Store::open_in_memory()?;
        let ws = store.create_workspace(
            "Repo",
            &dir.path().display().to_string(),
            WorkspaceMode::Engineering,
            IsolationMode::DirectSnapshot,
        )?;
        store.upsert_memory_item(
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws.id.clone()),
                kind: MemoryKind::Rule,
                storage: Some(MemoryStorage::SharedAgentsMd),
                content_md: "Initial shared rule".to_owned(),
                source: None,
            },
            "user",
        )?;
        flush_workspace_shared_rules_to_disk(&store, &ws.id)?;

        // Simulate user / git pull editing the managed block directly on disk
        let agents_path = dir.path().join("AGENTS.md");
        let hand_edited = format!(
            "# Custom Header\n\n{LEGATO_BLOCK_BEGIN_LINE}\n- Initial shared rule\n- Added via git pull\n{LEGATO_BLOCK_END_LINE}\n"
        );
        std::fs::write(&agents_path, &hand_edited)?;

        let changed = sync_workspace_from_agents_md(&store, &ws.id, dir.path())?;
        assert!(changed);
        let shared = store.list_shared_agents_md_rules(&ws.id)?;
        assert_eq!(shared.len(), 2);
        assert!(shared.iter().any(|r| r.content_md == "Added via git pull"));

        // Second sync without external change is a no-op
        assert!(!sync_workspace_from_agents_md(&store, &ws.id, dir.path())?);
        Ok(())
    }

    #[test]
    fn first_run_import_scan_reads_all_sources_without_mutating_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let ws_dir = dir.path().join("repo");
        let home_dir = dir.path().join("fake_home");
        std::fs::create_dir_all(ws_dir.join(".cursor/rules"))?;
        std::fs::create_dir_all(home_dir.join(".claude"))?;
        std::fs::create_dir_all(home_dir.join(".codex"))?;

        let agents_text = format!(
            "# Repo Rules\n- Use pnpm workspaces\n\n{LEGATO_BLOCK_BEGIN_LINE}\n- Already managed by Legato\n{LEGATO_BLOCK_END_LINE}\n"
        );
        let claude_text = "# Claude\n- Keep commits small and focused\n";
        let cursor_text = "---\ndescription: Rust style\n---\n- Never use unwrap in production crates\n";
        let home_claude = "- Always reply in Chinese\n";
        let home_codex = "- Prefer concise bullet summaries\n";

        std::fs::write(ws_dir.join("AGENTS.md"), &agents_text)?;
        std::fs::write(ws_dir.join("CLAUDE.md"), claude_text)?;
        std::fs::write(ws_dir.join(".cursor/rules/rust.mdc"), cursor_text)?;
        std::fs::write(home_dir.join(".claude/CLAUDE.md"), home_claude)?;
        std::fs::write(home_dir.join(".codex/AGENTS.md"), home_codex)?;

        let store = Store::open_in_memory()?;
        let ws = store.create_workspace(
            "Repo",
            &ws_dir.display().to_string(),
            WorkspaceMode::Engineering,
            IsolationMode::DirectSnapshot,
        )?;
        // Pre-import one item to verify `already_imported` detection
        store.upsert_memory_item(
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws.id.clone()),
                kind: MemoryKind::Rule,
                storage: Some(MemoryStorage::Local),
                content_md: "Use pnpm workspaces".to_owned(),
                source: None,
            },
            "user",
        )?;

        let candidates =
            scan_import_candidates(&store, Some(&ws.id), Some(&ws_dir), Some(&home_dir))?;
        // Managed block entry MUST NOT be re-suggested as external import
        assert!(
            !candidates
                .iter()
                .any(|c| c.content_md.contains("Already managed by Legato"))
        );
        assert!(
            candidates
                .iter()
                .any(|c| c.content_md == "Use pnpm workspaces" && c.already_imported)
        );
        assert!(
            candidates
                .iter()
                .any(|c| c.content_md == "Keep commits small and focused" && !c.already_imported)
        );
        assert!(
            candidates
                .iter()
                .any(|c| c.content_md == "Never use unwrap in production crates"
                    && c.source_label == ".cursor/rules/rust.mdc")
        );
        assert!(
            candidates
                .iter()
                .any(|c| c.content_md == "Always reply in Chinese"
                    && c.scope == MemoryScope::Personal)
        );
        assert!(
            candidates
                .iter()
                .any(|c| c.content_md == "Prefer concise bullet summaries"
                    && c.scope == MemoryScope::Personal)
        );

        // Verify ZERO mutation on every scanned source file!
        assert_eq!(std::fs::read_to_string(ws_dir.join("AGENTS.md"))?, agents_text);
        assert_eq!(std::fs::read_to_string(ws_dir.join("CLAUDE.md"))?, claude_text);
        assert_eq!(
            std::fs::read_to_string(ws_dir.join(".cursor/rules/rust.mdc"))?,
            cursor_text
        );
        assert_eq!(
            std::fs::read_to_string(home_dir.join(".claude/CLAUDE.md"))?,
            home_claude
        );
        assert_eq!(
            std::fs::read_to_string(home_dir.join(".codex/AGENTS.md"))?,
            home_codex
        );
        Ok(())
    }

    #[test]
    fn export_memory_to_cli_backs_up_existing_file_preserves_outside_bytes_and_is_idempotent()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let fake_home = dir.path().join("home");
        let claude_dir = fake_home.join(".claude");
        std::fs::create_dir_all(&claude_dir)?;
        let claude_md = claude_dir.join("CLAUDE.md");
        let original = "# My Personal Claude Notes\n\nKeep this untouched!\n";
        std::fs::write(&claude_md, original)?;

        let store = Store::open_in_memory()?;
        store.upsert_memory_item(
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Personal,
                workspace_id: None,
                kind: MemoryKind::Rule,
                storage: Some(MemoryStorage::Local),
                content_md: "始终使用中文回复".to_owned(),
                source: None,
            },
            "user",
        )?;
        store.upsert_memory_item(
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Personal,
                workspace_id: None,
                kind: MemoryKind::Memory,
                storage: Some(MemoryStorage::Local),
                content_md: "偏好简洁分点输出".to_owned(),
                source: None,
            },
            "user",
        )?;

        let res = export_memory_to_cli(
            &store,
            &MemoryExportToCliParams {
                agent_id: "claude".to_owned(),
                scope: MemoryScope::Personal,
                workspace_id: None,
            },
            Some(&fake_home),
        )?;
        assert_eq!(res.exported_count, 2);
        assert_eq!(res.target_path, claude_md.display().to_string());
        let backup = res.backup_path.ok_or("expected backup path before mutating existing file")?;
        assert_eq!(
            std::fs::read_to_string(&backup)?,
            original,
            "backup must preserve original file byte-for-byte"
        );

        let written = std::fs::read_to_string(&claude_md)?;
        assert!(
            written.starts_with(original),
            "existing user notes outside managed block must stay untouched"
        );
        assert_eq!(
            parse_managed_block(&written),
            Some(vec![
                "始终使用中文回复".to_owned(),
                "偏好简洁分点输出".to_owned(),
            ])
        );

        // Re-exporting identical items is a no-op (no duplicate backup, file unchanged)
        let second = export_memory_to_cli(
            &store,
            &MemoryExportToCliParams {
                agent_id: "claude".to_owned(),
                scope: MemoryScope::Personal,
                workspace_id: None,
            },
            Some(&fake_home),
        )?;
        assert_eq!(second.exported_count, 2);
        assert!(second.backup_path.is_none());
        assert_eq!(std::fs::read_to_string(&claude_md)?, written);
        Ok(())
    }

    #[test]
    fn export_memory_to_cli_covers_all_seven_harnesses_inside_temp_home()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let fake_home = dir.path().join("home");
        let store = Store::open_in_memory()?;
        store.upsert_memory_item(
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Personal,
                workspace_id: None,
                kind: MemoryKind::Rule,
                storage: Some(MemoryStorage::Local),
                content_md: "Never leak secrets".to_owned(),
                source: None,
            },
            "user",
        )?;

        for (agent, expected_rel) in [
            ("claude", ".claude/CLAUDE.md"),
            ("codex", ".codex/AGENTS.md"),
            ("agy", ".gemini/GEMINI.md"),
            ("kimi", ".kimi/AGENTS.md"),
            ("opencode", ".config/opencode/AGENTS.md"),
            ("dsh", ".dsh/AGENTS.md"),
            ("pi", ".pi/AGENTS.md"),
        ] {
            let res = export_memory_to_cli(
                &store,
                &MemoryExportToCliParams {
                    agent_id: agent.to_owned(),
                    scope: MemoryScope::Personal,
                    workspace_id: None,
                },
                Some(&fake_home),
            )?;
            let expected_path = fake_home.join(expected_rel);
            assert_eq!(res.target_path, expected_path.display().to_string());
            assert_eq!(res.exported_count, 1);
            assert!(expected_path.is_file(), "expected {agent} target file to exist");
        }
        Ok(())
    }
}
