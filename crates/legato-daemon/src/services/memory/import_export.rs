use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use legato_db::Store;
use legato_protocol::{
    MemoryExportToCliParams, MemoryExportToCliResult, MemoryImportCandidate, MemoryKind,
    MemoryListParams, MemoryScope, MemoryState,
};
use sha2::{Digest, Sha256};

use crate::infra::error::MemoryError;
use crate::infra::memory_support::agents_md::{apply_managed_block_to_text, strip_managed_block};
use crate::infra::sandbox::stays_within_workspace;

/// First-run read-only scan of existing rule files (§5.3).
/// NEVER mutates any scanned file on disk!
pub fn scan_import_candidates(
    store: &Store,
    workspace_id: Option<&str>,
    workspace_root: Option<&Path>,
    home_override: Option<&Path>,
) -> Result<Vec<MemoryImportCandidate>, MemoryError> {
    let existing_items = store.list_memory_items(&MemoryListParams {
        scope: None,
        workspace_id: workspace_id.map(str::to_owned),
        kind: None,
        state: None,
        query: None,
    })?;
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

    // 2. Personal (global CLI) sources — READ-ONLY! Driven by canonical `ALL_HARNESSES`.
    let home_dir = home_override
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from));
    if let Some(home) = home_dir {
        for spec in crate::execution::ALL_HARNESSES {
            let full = crate::execution::HarnessSpec::join_rel(&home, spec.global_rules_rel_path);
            let label = spec.global_rules_display_label();
            if full.is_file()
                && let Ok(raw) = std::fs::read_to_string(&full)
            {
                let outside = strip_managed_block(&raw);
                collect_candidates_from_markdown(
                    &outside,
                    MemoryScope::Personal,
                    &full.display().to_string(),
                    &label,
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
    crate::execution::find_harness(agent_id).map(|spec| spec.global_rules_rel_path)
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
) -> Result<MemoryExportToCliResult, MemoryError> {
    let rel_parts = cli_global_rules_relative_path(&params.agent_id)
        .ok_or_else(|| MemoryError::UnknownExportHarness(params.agent_id.clone()))?;
    let home = home_override
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .ok_or(MemoryError::HomeDirUnavailable)?;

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
                .ok_or(MemoryError::MissingWorkspaceId)?;
            Some(wid.to_owned())
        }
    };

    let items = store.list_memory_items(&MemoryListParams {
        scope: Some(params.scope),
        workspace_id: ws_id,
        kind: None,
        state: Some(MemoryState::Active),
        query: None,
    })?;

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
        Some(
            std::fs::read_to_string(&target).map_err(|err| MemoryError::ExportRead {
                path: target.display().to_string(),
                detail: err.to_string(),
            })?,
        )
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
        std::fs::create_dir_all(parent).map_err(|err| MemoryError::ExportCreateDir {
            path: parent.display().to_string(),
            detail: err.to_string(),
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
        std::fs::copy(&target, &backup).map_err(|err| MemoryError::ExportBackup {
            path: backup.display().to_string(),
            detail: err.to_string(),
        })?;
        Some(backup.display().to_string())
    } else {
        None
    };

    std::fs::write(&target, updated).map_err(|err| MemoryError::ExportWrite {
        path: target.display().to_string(),
        detail: err.to_string(),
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
mod tests;
