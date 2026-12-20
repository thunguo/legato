use legato_protocol::{IsolationMode, MemoryStorage, MemoryUpsertParams, WorkspaceMode};

use super::*;
use crate::infra::memory_support::agents_md::{
    LEGATO_BLOCK_BEGIN_LINE, LEGATO_BLOCK_END_LINE, flush_workspace_shared_rules_to_disk,
    parse_managed_block, sync_workspace_from_agents_md, write_shared_rules_to_agents_md,
};

#[test]
fn agents_md_managed_block_preserves_outside_bytes_verbatim_and_is_idempotent()
-> Result<(), Box<dyn std::error::Error>> {
    let prefix = "# Team Hand-Written Guide\r\n\r\nKeep  exact   spacing!\n  > Quoted note\n\n";
    let suffix = "\n\n## Footer\nDo NOT touch\tthis\ttabbed\tline.\r\n";
    let initial =
        format!("{prefix}{LEGATO_BLOCK_BEGIN_LINE}\n- Old rule 1\n{LEGATO_BLOCK_END_LINE}{suffix}");

    let rules = vec![
        "使用 pnpm，不要使用 npm".to_owned(),
        "v2 分支不要修改 runtime/".to_owned(),
    ];
    let updated =
        apply_managed_block_to_text(Some(&initial), &rules).ok_or("expected updated text")?;
    assert!(
        updated.starts_with(prefix),
        "prefix bytes must be identical"
    );
    assert!(updated.ends_with(suffix), "suffix bytes must be identical");
    assert_eq!(parse_managed_block(&updated), Some(rules.clone()));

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
    let cursor_text =
        "---\ndescription: Rust style\n---\n- Never use unwrap in production crates\n";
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

    let candidates = scan_import_candidates(&store, Some(&ws.id), Some(&ws_dir), Some(&home_dir))?;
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
            .any(|c| c.content_md == "Always reply in Chinese" && c.scope == MemoryScope::Personal)
    );
    assert!(
        candidates
            .iter()
            .any(|c| c.content_md == "Prefer concise bullet summaries"
                && c.scope == MemoryScope::Personal)
    );

    assert_eq!(
        std::fs::read_to_string(ws_dir.join("AGENTS.md"))?,
        agents_text
    );
    assert_eq!(
        std::fs::read_to_string(ws_dir.join("CLAUDE.md"))?,
        claude_text
    );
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
    let backup = res
        .backup_path
        .ok_or("expected backup path before mutating existing file")?;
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
        assert!(
            expected_path.is_file(),
            "expected {agent} target file to exist"
        );
    }
    Ok(())
}
