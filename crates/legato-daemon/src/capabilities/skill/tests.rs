use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command as StdCommand;
use std::sync::Arc;
use std::time::Duration;

use legato_protocol::{
    CapabilityConflictAction, CapabilityImportParams, CapabilityKind, CapabilityMcpImportItem,
    CapabilityScanParams, CapabilityScopeSetParams, CapabilitySkillImportItem, CapabilitySyncState,
    IsolationMode, McpCapabilityScope, McpSetStrictModeParams, SkillDeleteParams,
    SkillHistoryParams, SkillInstallParams, SkillListParams, SkillPreviewParams, SkillReadParams,
    SkillRollbackParams, SkillSaveParams, SkillSetScopeParams, SkillSourceKind, SkillUpdateParams,
    WorkspaceMode,
};
use serde_json::Value;
use tempfile::tempdir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::app::{DaemonConfig, DaemonHandle};
use crate::capabilities::mcp::RunMcpRegistration;
use crate::start_server;

async fn boot_skill_test_daemon(home: &Path) -> Result<DaemonHandle, Box<dyn std::error::Error>> {
    let cfg = DaemonConfig {
        home_dir: home.to_path_buf(),
        socket_path: home.join("legatod.sock"),
        db_path: home.join("legato.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::from_millis(1),
    };
    let handle = start_server(cfg).await?;
    Ok(handle)
}

fn write_executable_script(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

fn create_zip_file(
    zip_path: &Path,
    entries: &[(&str, &[u8], Option<u32>)],
) -> Result<(), Box<dyn std::error::Error>> {
    let file = fs::File::create(zip_path)?;
    let mut writer = zip::ZipWriter::new(file);
    for (name, bytes, mode) in entries {
        let mut opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        if let Some(m) = mode {
            opts = opts.unix_permissions(*m);
        }
        writer.start_file(*name, opts)?;
        writer.write_all(bytes)?;
    }
    writer.finish()?;
    Ok(())
}

fn run_git(cwd: &Path, args: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
    let out = StdCommand::new("git")
        .current_dir(cwd)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Legato Test")
        .env("GIT_AUTHOR_EMAIL", "test@legato.local")
        .env("GIT_COMMITTER_NAME", "Legato Test")
        .env("GIT_COMMITTER_EMAIL", "test@legato.local")
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(())
}

#[tokio::test]
async fn skill_lifecycle_all_six_sources_validation_scripts_editor_history_rollback_git_update_and_clean_uninstall()
-> Result<(), Box<dyn std::error::Error>> {
    let home = tempdir()?;
    let fixtures = tempdir()?;
    let handle = boot_skill_test_daemon(home.path()).await?;
    let state = Arc::clone(&handle.state);
    let hub = Arc::clone(&state.skill_hub);

    // 1. Validation: broken/missing frontmatter MUST fail cleanly on preview & install!
    let bad_prev = hub
        .preview(SkillPreviewParams {
            source_kind: SkillSourceKind::CreatedInLegato,
            path: None,
            zip_path: None,
            git_url: None,
            git_ref: None,
            git_subdir: None,
            name: None,
            description: None,
            content_md: Some("# No frontmatter at all\nJust body.".to_owned()),
        })
        .await?;
    assert!(!bad_prev.valid, "missing frontmatter must fail validation");
    assert!(bad_prev.issues.iter().any(|i| i.severity == "error"));

    let bad_install = hub
        .install(
            SkillInstallParams {
                source_kind: SkillSourceKind::CreatedInLegato,
                path: None,
                zip_path: None,
                git_url: None,
                git_ref: None,
                git_subdir: None,
                name: None,
                description: None,
                content_md: Some("---\nname: only-name\n---\nMissing description.".to_owned()),
                scope: None,
                workspace_id: None,
                harnesses: None,
                enabled: None,
                source_harness: None,
                overwrite_skill_id: None,
            },
            Some(fixtures.path()),
        )
        .await;
    assert!(bad_install.is_err(), "missing description must be rejected");

    // 2. Source 1: CreatedInLegato (starter template + read-only library enforcement)
    let created = hub
        .install(
            SkillInstallParams {
                source_kind: SkillSourceKind::CreatedInLegato,
                path: None,
                zip_path: None,
                git_url: None,
                git_ref: None,
                git_subdir: None,
                name: Some("Release Notes Writer".to_owned()),
                description: Some("Drafts concise release notes from git commits.".to_owned()),
                content_md: None,
                scope: Some(McpCapabilityScope::Global),
                workspace_id: None,
                harnesses: None,
                enabled: Some(true),
                source_harness: None,
                overwrite_skill_id: None,
            },
            Some(fixtures.path()),
        )
        .await?;
    assert_eq!(created.skill.slug, "release-notes-writer");
    assert_eq!(created.skill.revision_count, 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let md_mode = fs::metadata(&created.skill.skill_md_path)?
            .permissions()
            .mode();
        assert_eq!(md_mode & 0o222, 0, "managed SKILL.md should be read-only");
    }

    // 3. Source 2: LocalFile (single SKILL.md)
    let single_md = fixtures.path().join("single_SKILL.md");
    fs::write(
        &single_md,
        "---\nname: single-file-skill\ndescription: Imported from a standalone SKILL.md file.\n---\n\n# Single File\nFollow steps.\n",
    )?;
    let from_file = hub
        .install(
            SkillInstallParams {
                source_kind: SkillSourceKind::LocalFile,
                path: Some(single_md.display().to_string()),
                zip_path: None,
                git_url: None,
                git_ref: None,
                git_subdir: None,
                name: None,
                description: None,
                content_md: None,
                scope: Some(McpCapabilityScope::Global),
                workspace_id: None,
                harnesses: None,
                enabled: Some(true),
                source_harness: None,
                overwrite_skill_id: None,
            },
            Some(fixtures.path()),
        )
        .await?;
    assert_eq!(from_file.skill.slug, "single-file-skill");

    // 4. Source 3: LocalDir with executable scripts -> preview & install flag scripts + editor + history + rollback
    let local_dir = fixtures.path().join("deploy-helper");
    fs::create_dir_all(local_dir.join("references"))?;
    fs::write(
        local_dir.join("SKILL.md"),
        "---\nname: deploy-helper\ndescription: Runs pre-deploy safety checks and smoke scripts.\n---\n\n# Deploy Helper\nVersion 1 instructions.\n",
    )?;
    fs::write(
        local_dir.join("references").join("checklist.md"),
        "# Checklist\n- Build\n- Test\n",
    )?;
    write_executable_script(
        &local_dir.join("scripts").join("check.sh"),
        "#!/bin/sh\necho DEPLOY_CHECK_OK\n",
    )?;
    fs::write(
        local_dir.join("scripts").join("lint.py"),
        "#!/usr/bin/env python3\nprint('LINT_OK')\n",
    )?;

    let dir_prev = hub
        .preview(SkillPreviewParams {
            source_kind: SkillSourceKind::LocalDir,
            path: Some(local_dir.display().to_string()),
            zip_path: None,
            git_url: None,
            git_ref: None,
            git_subdir: None,
            name: None,
            description: None,
            content_md: None,
        })
        .await?;
    assert!(dir_prev.valid);
    assert_eq!(
        dir_prev.scripts.len(),
        2,
        "must detect both check.sh and lint.py"
    );
    assert!(
        dir_prev
            .issues
            .iter()
            .any(|i| i.severity == "warning" && i.field.as_deref() == Some("scripts")),
        "must emit risk warning for executable scripts"
    );

    let dir_inst = hub
        .install(
            SkillInstallParams {
                source_kind: SkillSourceKind::LocalDir,
                path: Some(local_dir.display().to_string()),
                zip_path: None,
                git_url: None,
                git_ref: None,
                git_subdir: None,
                name: None,
                description: None,
                content_md: None,
                scope: Some(McpCapabilityScope::Global),
                workspace_id: None,
                harnesses: None,
                enabled: Some(true),
                source_harness: None,
                overwrite_skill_id: None,
            },
            Some(fixtures.path()),
        )
        .await?;
    assert_eq!(dir_inst.skill.scripts.len(), 2);
    assert!(!dir_inst.warnings.is_empty());

    // Built-in editor read + path traversal block
    let read_ok = hub
        .read(
            SkillReadParams {
                skill_id: dir_inst.skill.id.clone(),
                relative_path: Some("references/checklist.md".to_owned()),
            },
            Some(fixtures.path()),
        )
        .await?;
    assert!(read_ok.skill_md.contains("Version 1 instructions."));
    assert!(
        read_ok
            .file_content
            .as_deref()
            .unwrap_or("")
            .contains("Checklist")
    );
    let traversal = hub
        .read(
            SkillReadParams {
                skill_id: dir_inst.skill.id.clone(),
                relative_path: Some("../../etc/passwd".to_owned()),
            },
            Some(fixtures.path()),
        )
        .await;
    assert!(traversal.is_err(), "path traversal must be blocked");

    // Save v2 via built-in editor -> invalid save rejected without corrupting v1, valid save records rev 2
    let bad_save = hub
        .save(
            SkillSaveParams {
                skill_id: dir_inst.skill.id.clone(),
                content_md: "broken frontmatter".to_owned(),
                relative_path: None,
                note: None,
            },
            Some(fixtures.path()),
        )
        .await;
    assert!(bad_save.is_err());

    let saved_v2 = hub
        .save(
            SkillSaveParams {
                skill_id: dir_inst.skill.id.clone(),
                content_md: "---\nname: deploy-helper\ndescription: Runs pre-deploy safety checks v2.\n---\n\n# Deploy Helper\nVersion 2 edited instructions.\n".to_owned(),
                relative_path: None,
                note: Some("Clarified v2 checklist".to_owned()),
            },
            Some(fixtures.path()),
        )
        .await?;
    assert_ne!(saved_v2.skill.content_hash, dir_inst.skill.content_hash);
    assert_eq!(saved_v2.skill.revision_count, 2);

    let hist = hub
        .history(SkillHistoryParams {
            skill_id: dir_inst.skill.id.clone(),
        })
        .await?;
    assert_eq!(hist.revisions.len(), 2);
    let rev1_id = hist.revisions[1].revision_id.clone();

    // Rollback to rev 1 -> restores exact v1 content & hash!
    let rolled = hub
        .rollback(
            SkillRollbackParams {
                skill_id: dir_inst.skill.id.clone(),
                revision_id: rev1_id,
            },
            Some(fixtures.path()),
        )
        .await?;
    assert_eq!(rolled.skill.content_hash, dir_inst.skill.content_hash);
    assert_eq!(rolled.skill.revision_count, 3);
    let after_rb = hub
        .read(
            SkillReadParams {
                skill_id: dir_inst.skill.id.clone(),
                relative_path: None,
            },
            Some(fixtures.path()),
        )
        .await?;
    assert!(after_rb.skill_md.contains("Version 1 instructions."));

    // 5. Source 4: Zip archive (Zip-Slip rejected + valid wrapper zip installed!)
    let evil_zip = fixtures.path().join("evil.zip");
    create_zip_file(&evil_zip, &[("../pwn.txt", b"boom", None)])?;
    let evil_res = hub
        .install(
            SkillInstallParams {
                source_kind: SkillSourceKind::Zip,
                path: None,
                zip_path: Some(evil_zip.display().to_string()),
                git_url: None,
                git_ref: None,
                git_subdir: None,
                name: None,
                description: None,
                content_md: None,
                scope: None,
                workspace_id: None,
                harnesses: None,
                enabled: None,
                source_harness: None,
                overwrite_skill_id: None,
            },
            Some(fixtures.path()),
        )
        .await;
    assert!(evil_res.is_err(), "Zip-Slip archive must be rejected");

    let good_zip = fixtures.path().join("good_skill.zip");
    create_zip_file(
        &good_zip,
        &[
            (
                "zip-bundle/SKILL.md",
                b"---\nname: zip-analyzer\ndescription: Analyzes bundle artifacts from zip.\n---\n\n# Zip Analyzer\n",
                None,
            ),
            (
                "zip-bundle/scripts/run.sh",
                b"#!/bin/sh\necho ZIP_RUN_OK\n",
                Some(0o755),
            ),
        ],
    )?;
    let from_zip = hub
        .install(
            SkillInstallParams {
                source_kind: SkillSourceKind::Zip,
                path: None,
                zip_path: Some(good_zip.display().to_string()),
                git_url: None,
                git_ref: None,
                git_subdir: None,
                name: None,
                description: None,
                content_md: None,
                scope: Some(McpCapabilityScope::Global),
                workspace_id: None,
                harnesses: None,
                enabled: Some(true),
                source_harness: None,
                overwrite_skill_id: None,
            },
            Some(fixtures.path()),
        )
        .await?;
    assert_eq!(from_zip.skill.slug, "zip-analyzer");
    assert_eq!(from_zip.skill.scripts.len(), 1);

    // 6. Source 5: Git repository URL with subdirectory + pull update + rollback!
    let remote_bare = fixtures.path().join("skills-remote.git");
    let work_repo = fixtures.path().join("skills-work");
    fs::create_dir_all(&remote_bare)?;
    fs::create_dir_all(&work_repo)?;
    run_git(&remote_bare, &["init", "--bare"])?;
    run_git(&work_repo, &["init"])?;
    run_git(&work_repo, &["checkout", "-b", "main"])?;
    let sub_skill = work_repo.join("skills").join("git-auditor");
    fs::create_dir_all(&sub_skill)?;
    fs::write(
        sub_skill.join("SKILL.md"),
        "---\nname: git-auditor\ndescription: Audits git history and commit hygiene v1.\n---\n\n# Git Auditor v1\n",
    )?;
    run_git(&work_repo, &["add", "."])?;
    run_git(&work_repo, &["commit", "-m", "v1"])?;
    run_git(
        &work_repo,
        &[
            "remote",
            "add",
            "origin",
            &remote_bare.display().to_string(),
        ],
    )?;
    run_git(&work_repo, &["push", "-u", "origin", "main"])?;

    let from_git = hub
        .install(
            SkillInstallParams {
                source_kind: SkillSourceKind::Git,
                path: None,
                zip_path: None,
                git_url: Some(remote_bare.display().to_string()),
                git_ref: Some("main".to_owned()),
                git_subdir: Some("skills/git-auditor".to_owned()),
                name: None,
                description: None,
                content_md: None,
                scope: Some(McpCapabilityScope::Global),
                workspace_id: None,
                harnesses: None,
                enabled: Some(true),
                source_harness: None,
                overwrite_skill_id: None,
            },
            Some(fixtures.path()),
        )
        .await?;
    assert_eq!(from_git.skill.slug, "git-auditor");
    assert!(from_git.skill.git_commit.is_some());

    // Update when remote unchanged -> updated == false
    let noop_upd = hub
        .update(
            SkillUpdateParams {
                skill_id: from_git.skill.id.clone(),
            },
            Some(fixtures.path()),
        )
        .await?;
    assert!(!noop_upd.updated);

    // Push v2 commit to remote repo -> update pulls v2 + new script + records revision!
    fs::write(
        sub_skill.join("SKILL.md"),
        "---\nname: git-auditor\ndescription: Audits git history and commit hygiene v2.\n---\n\n# Git Auditor v2\n",
    )?;
    write_executable_script(
        &sub_skill.join("scripts").join("audit.sh"),
        "#!/bin/sh\necho GIT_AUDIT_V2\n",
    )?;
    run_git(&work_repo, &["add", "."])?;
    run_git(&work_repo, &["commit", "-m", "v2"])?;
    run_git(&work_repo, &["push", "origin", "main"])?;

    let pulled = hub
        .update(
            SkillUpdateParams {
                skill_id: from_git.skill.id.clone(),
            },
            Some(fixtures.path()),
        )
        .await?;
    assert!(pulled.updated);
    assert_ne!(pulled.previous_hash, pulled.new_hash);
    assert_eq!(pulled.skill.scripts.len(), 1);
    assert_eq!(pulled.skill.revision_count, 2);

    // 7. Uninstall workflow reference warning + complete cleanup (never mutating original files!)
    let ws = state.store.create_workspace(
        "SkillWS",
        &fixtures.path().display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    state.store.save_workflow(
        None,
        Some(&ws.id),
        "Release Flow",
        "Uses $deploy-helper before tagging",
        "name: Release Flow\nnodes:\n  - id: check\n    kind: agent\n    prompt: Run $deploy-helper\n",
        None,
        false,
    )?;

    let pre_del = hub
        .delete(SkillDeleteParams {
            skill_id: dir_inst.skill.id.clone(),
            force: false,
        })
        .await?;
    assert!(
        !pre_del.deleted,
        "must warn before deleting workflow-referenced skill"
    );
    assert_eq!(pre_del.warnings.len(), 1);
    assert_eq!(pre_del.warnings[0].workflow_name, "Release Flow");

    let forced = hub
        .delete(SkillDeleteParams {
            skill_id: dir_inst.skill.id.clone(),
            force: true,
        })
        .await?;
    assert!(forced.deleted);
    assert_eq!(forced.removed_revisions, 3);
    assert!(!Path::new(&dir_inst.skill.root_path).exists());
    // Original local directory MUST remain untouched!
    assert!(local_dir.join("SKILL.md").is_file());
    assert!(local_dir.join("scripts").join("check.sh").is_file());

    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn unified_capability_scan_and_batch_import_across_all_seven_harnesses_with_diff_detection()
-> Result<(), Box<dyn std::error::Error>> {
    let legato_home = tempdir()?;
    let fake_user_home = tempdir()?;
    let ws_dir = tempdir()?;
    let handle = boot_skill_test_daemon(legato_home.path()).await?;
    let state = Arc::clone(&handle.state);

    let ws = state.store.create_workspace(
        "ScanWS",
        &ws_dir.path().display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;

    // Seed native Skills across ALL 7 Harnesses (+ ~/.agents/skills + project .claude/skills)!
    let native_skill_specs = [
        (
            fake_user_home.path().join(".claude/skills/claude-review"),
            "claude-review",
            "Reviews Claude PRs.",
        ),
        (
            fake_user_home.path().join(".codex/skills/codex-perf"),
            "codex-perf",
            "Profiles Codex builds.",
        ),
        (
            fake_user_home.path().join(".agents/skills/shared-design"),
            "shared-design",
            "Shared design system rules.",
        ),
        (
            fake_user_home.path().join(".gemini/config/skills/agy-ui"),
            "agy-ui",
            "Antigravity UI helper.",
        ),
        (
            fake_user_home.path().join(".kimi-code/skills/kimi-docs"),
            "kimi-docs",
            "Kimi doc writer.",
        ),
        (
            fake_user_home
                .path()
                .join(".config/opencode/skills/oc-refactor"),
            "oc-refactor",
            "OpenCode refactoring guide.",
        ),
        (
            fake_user_home.path().join(".pi/agent/skills/pi-debug"),
            "pi-debug",
            "Pi debugging checklist.",
        ),
        (
            fake_user_home.path().join(".dsh/skills/dsh-bench"),
            "dsh-bench",
            "DeepSeek benchmark helper.",
        ),
        (
            ws_dir.path().join(".claude/skills/project-release"),
            "project-release",
            "Workspace-specific release steps.",
        ),
    ];
    for (dir, name, desc) in &native_skill_specs {
        fs::create_dir_all(dir)?;
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {desc}\n---\n\n# {name}\nBody for {name}.\n"),
        )?;
    }

    // Seed native MCP servers (Claude JSON with secret env + Codex TOML + project .mcp.json)!
    fs::write(
        fake_user_home.path().join(".claude.json"),
        r#"{"mcpServers":{"native_gh":{"command":"npx","args":["-y","@acme/gh-mcp@1.2.0"],"env":{"GITHUB_TOKEN":"ghp_secret_123","ORG":"acme"}}}}"#,
    )?;
    fs::create_dir_all(fake_user_home.path().join(".codex"))?;
    fs::write(
        fake_user_home.path().join(".codex/config.toml"),
        "[mcp_servers.codex_docs]\nurl = \"https://docs.example.com/mcp\"\n",
    )?;
    fs::write(
        ws_dir.path().join(".mcp.json"),
        r#"{"mcpServers":{"proj_db":{"type":"http","url":"https://db.example.com/mcp"}}}"#,
    )?;

    // 1. Unified `capability.scan` detects ALL 9 Skills + ALL 3 MCPs as `NativeOnly`!
    let scan1 = state
        .scan_capabilities(
            CapabilityScanParams {
                workspace_root: Some(ws_dir.path().display().to_string()),
            },
            Some(fake_user_home.path()),
        )
        .await;
    assert_eq!(scan1.skill_entries.len(), 9);
    assert_eq!(scan1.unimported_skill_count, 9);
    assert_eq!(scan1.mcp_entries.len(), 3);
    assert_eq!(scan1.unimported_mcp_count, 3);
    assert_eq!(scan1.diverged_skill_count, 0);

    // 2. Batch import selected MCPs + Skills via `capability.import`!
    let claude_skill_path = fake_user_home
        .path()
        .join(".claude/skills/claude-review")
        .display()
        .to_string();
    let proj_skill_path = ws_dir
        .path()
        .join(".claude/skills/project-release")
        .display()
        .to_string();
    let imp1 = state
        .import_capabilities(
            CapabilityImportParams {
                mcp_items: vec![
                    CapabilityMcpImportItem {
                        name: "native_gh".to_owned(),
                        harness_id: "claude".to_owned(),
                        source_path: fake_user_home
                            .path()
                            .join(".claude.json")
                            .display()
                            .to_string(),
                        is_project_level: false,
                    },
                    CapabilityMcpImportItem {
                        name: "proj_db".to_owned(),
                        harness_id: "project".to_owned(),
                        source_path: ws_dir.path().join(".mcp.json").display().to_string(),
                        is_project_level: true,
                    },
                ],
                skill_items: vec![
                    CapabilitySkillImportItem {
                        source_path: claude_skill_path.clone(),
                        harness_id: "claude".to_owned(),
                        is_project_level: false,
                    },
                    CapabilitySkillImportItem {
                        source_path: proj_skill_path.clone(),
                        harness_id: "claude".to_owned(),
                        is_project_level: true,
                    },
                ],
                scope: None,
                workspace_id: Some(ws.id.clone()),
                confirm_stdio: false,
                conflict_action: CapabilityConflictAction::UpdateLegato,
            },
            Some(fake_user_home.path()),
        )
        .await?;

    assert_eq!(imp1.imported_mcps.len(), 2);
    assert_eq!(imp1.imported_skills.len(), 2);
    // Verify stdio secret went to encrypted vault and stdio requires confirmation when confirm_stdio=false!
    let gh_mcp = imp1
        .imported_mcps
        .iter()
        .find(|m| m.slug == "native_gh")
        .ok_or("missing native_gh")?;
    assert!(!gh_mcp.stdio_confirmed);
    assert_eq!(gh_mcp.secret_env_keys, vec!["GITHUB_TOKEN"]);
    let raw_mcp_json = fs::read_to_string(state.mcp_hub.config_path())?;
    assert!(!raw_mcp_json.contains("ghp_secret_123"));

    // Project skill automatically got Workspace scope!
    let proj_sk = imp1
        .imported_skills
        .iter()
        .find(|s| s.slug == "project-release")
        .ok_or("missing project-release")?;
    assert_eq!(proj_sk.scope, McpCapabilityScope::Workspace);
    assert_eq!(proj_sk.workspace_ids, vec![ws.id.clone()]);

    // Re-scan: 2 skills are BothSynced, 7 remain NativeOnly; 2 MCPs BothSynced, 1 NativeOnly!
    let scan2 = state
        .scan_capabilities(
            CapabilityScanParams {
                workspace_root: Some(ws_dir.path().display().to_string()),
            },
            Some(fake_user_home.path()),
        )
        .await;
    assert_eq!(scan2.unimported_skill_count, 7);
    assert_eq!(scan2.unimported_mcp_count, 1);
    assert!(
        scan2
            .skill_entries
            .iter()
            .any(|e| e.slug == "claude-review" && e.sync_state == CapabilitySyncState::BothSynced)
    );

    // 3. Modify native `~/.claude/skills/claude-review/SKILL.md` -> diff detection marks `BothDiverged`!
    fs::write(
        fake_user_home
            .path()
            .join(".claude/skills/claude-review/SKILL.md"),
        "---\nname: claude-review\ndescription: Reviews Claude PRs with updated rubric.\n---\n\n# Updated Native\n",
    )?;
    let scan3 = state
        .scan_capabilities(
            CapabilityScanParams {
                workspace_root: Some(ws_dir.path().display().to_string()),
            },
            Some(fake_user_home.path()),
        )
        .await;
    assert_eq!(scan3.diverged_skill_count, 1);
    let list_views = state
        .skill_hub
        .list(
            SkillListParams {
                workspace_id: None,
                workspace_root: Some(ws_dir.path().display().to_string()),
            },
            Vec::new(),
            Some(fake_user_home.path()),
        )
        .await;
    let claude_view = list_views
        .skills
        .iter()
        .find(|s| s.slug == "claude-review")
        .ok_or("missing claude-review view")?;
    assert_eq!(claude_view.sync_state, CapabilitySyncState::BothDiverged);
    assert!(claude_view.source_diverged);

    // 4. Conflict policy: `KeepCurrent` leaves Legato untouched; `UpdateLegato` syncs & snapshots!
    let keep_res = state
        .import_capabilities(
            CapabilityImportParams {
                mcp_items: Vec::new(),
                skill_items: vec![CapabilitySkillImportItem {
                    source_path: claude_skill_path.clone(),
                    harness_id: "claude".to_owned(),
                    is_project_level: false,
                }],
                scope: None,
                workspace_id: None,
                confirm_stdio: false,
                conflict_action: CapabilityConflictAction::KeepCurrent,
            },
            Some(fake_user_home.path()),
        )
        .await?;
    assert!(keep_res.imported_skills.is_empty());
    assert_eq!(keep_res.skipped, vec!["skill:claude-review"]);

    let upd_res = state
        .import_capabilities(
            CapabilityImportParams {
                mcp_items: Vec::new(),
                skill_items: vec![CapabilitySkillImportItem {
                    source_path: claude_skill_path,
                    harness_id: "claude".to_owned(),
                    is_project_level: false,
                }],
                scope: None,
                workspace_id: None,
                confirm_stdio: false,
                conflict_action: CapabilityConflictAction::UpdateLegato,
            },
            Some(fake_user_home.path()),
        )
        .await?;
    assert_eq!(upd_res.imported_skills.len(), 1);
    assert_eq!(
        upd_res.imported_skills[0].sync_state,
        CapabilitySyncState::BothSynced
    );
    assert_eq!(upd_res.imported_skills[0].revision_count, 2);

    // 5. Verify `capability.scope_set` via RPC-equivalent helper
    let scoped = state
        .skill_hub
        .set_scope(
            SkillSetScopeParams {
                skill_id: upd_res.imported_skills[0].id.clone(),
                scope: McpCapabilityScope::Workspace,
                workspace_ids: vec![ws.id.clone()],
                harnesses: Some(vec!["claude".to_owned(), "codex".to_owned()]),
                enabled: Some(true),
            },
            Some(fake_user_home.path()),
        )
        .await?;
    assert_eq!(scoped.scope, McpCapabilityScope::Workspace);
    assert_eq!(scoped.harnesses, vec!["claude", "codex"]);

    // Sanity check CapabilityScopeSetParams serialization roundtrip
    let scope_rpc = CapabilityScopeSetParams {
        kind: CapabilityKind::Skill,
        id: scoped.id,
        scope: McpCapabilityScope::Global,
        workspace_ids: Vec::new(),
        harnesses: None,
        enabled: Some(true),
    };
    let encoded = serde_json::to_string(&scope_rpc)?;
    assert!(encoded.contains("\"kind\":\"skill\""));

    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn progressive_disclosure_end_to_end_through_mcp_relay_dedup_strict_mode_and_failover_handoff()
-> Result<(), Box<dyn std::error::Error>> {
    let home = tempdir()?;
    let fake_user_home = tempdir()?;
    let ws1_dir = tempdir()?;
    let ws2_dir = tempdir()?;

    // Boot a REAL UDS daemon (`start_server`) so the real `legatod mcp` binary talks over UDS!
    let daemon = boot_skill_test_daemon(home.path()).await?;
    let state = &daemon.state;

    let ws1 = state.store.create_workspace(
        "ProgWS1",
        &ws1_dir.path().display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let ws2 = state.store.create_workspace(
        "ProgWS2",
        &ws2_dir.path().display().to_string(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let thr = state.store.create_thread(
        &ws1.id,
        None,
        "Progressive Disclosure",
        WorkspaceMode::Engineering,
    )?;

    // 1. Install a Global Skill with detailed body + executable script + reference file!
    let src_audit = home.path().join("src_audit_skill");
    fs::create_dir_all(src_audit.join("references"))?;
    fs::write(
        src_audit.join("SKILL.md"),
        "---\nname: audit-helper\ndescription: Performs deep security audits with bundled script.\n---\n\n# Audit Helper\nDETAILED_INSTRUCTION_BODY_NEVER_IN_SYSTEM_PROMPT\nRun `scripts/run_audit.sh` to verify.\n",
    )?;
    fs::write(
        src_audit.join("references").join("checklist.md"),
        "CHECKLIST_REF_CONTENT_42\n",
    )?;
    write_executable_script(
        &src_audit.join("scripts").join("run_audit.sh"),
        "#!/bin/sh\necho AUDIT_SCRIPT_EXECUTED_OK\n",
    )?;
    state
        .skill_hub
        .install(
            SkillInstallParams {
                source_kind: SkillSourceKind::LocalDir,
                path: Some(src_audit.display().to_string()),
                zip_path: None,
                git_url: None,
                git_ref: None,
                git_subdir: None,
                name: None,
                description: None,
                content_md: None,
                scope: Some(McpCapabilityScope::Global),
                workspace_id: None,
                harnesses: None,
                enabled: Some(true),
                source_harness: None,
                overwrite_skill_id: None,
            },
            Some(fake_user_home.path()),
        )
        .await?;

    // 2. Install a Workspace-1-only Skill!
    state
        .skill_hub
        .install(
            SkillInstallParams {
                source_kind: SkillSourceKind::CreatedInLegato,
                path: None,
                zip_path: None,
                git_url: None,
                git_ref: None,
                git_subdir: None,
                name: Some("ws1-only-skill".to_owned()),
                description: Some("Only active in workspace 1.".to_owned()),
                content_md: None,
                scope: Some(McpCapabilityScope::Workspace),
                workspace_id: Some(ws1.id.clone()),
                harnesses: None,
                enabled: Some(true),
                source_harness: None,
                overwrite_skill_id: None,
            },
            Some(fake_user_home.path()),
        )
        .await?;

    // 3. Install a Skill identical to one already in `~/.claude/skills/native-dup` -> dedup test!
    let native_dup_dir = fake_user_home.path().join(".claude/skills/native-dup");
    fs::create_dir_all(&native_dup_dir)?;
    fs::write(
        native_dup_dir.join("SKILL.md"),
        "---\nname: native-dup\ndescription: Identical skill already in ~/.claude/skills.\n---\n\n# Dup\n",
    )?;
    state
        .skill_hub
        .install(
            SkillInstallParams {
                source_kind: SkillSourceKind::NativeImport,
                path: Some(native_dup_dir.display().to_string()),
                zip_path: None,
                git_url: None,
                git_ref: None,
                git_subdir: None,
                name: None,
                description: None,
                content_md: None,
                scope: Some(McpCapabilityScope::Global),
                workspace_id: None,
                harnesses: None,
                enabled: Some(true),
                source_harness: Some("claude".to_owned()),
                overwrite_skill_id: None,
            },
            Some(fake_user_home.path()),
        )
        .await?;

    let legatod_bin = std::env::current_exe()?
        .ancestors()
        .skip(1)
        .take(6)
        .map(|p| p.join("legatod"))
        .find(|p| p.is_file())
        .or_else(|| {
            let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/legatod");
            p.is_file().then_some(p)
        })
        .ok_or("target/debug/legatod binary not built; run `cargo build -p legato-daemon --bin legatod`")?;

    // 4. Overlay mode (`strict_mode == false`) on Claude + ws1:
    //    - `native-dup` MUST be deduplicated (not injected)
    //    - `audit-helper` and `ws1-only-skill` ARE active
    //    - System context has ONLY name + 1-line description (NEVER full body!)
    let inj_claude = state
        .mcp_hub
        .prepare_run_injection(RunMcpRegistration {
            workspace_id: ws1.id.clone(),
            workspace_name: ws1.name.clone(),
            workspace_root: ws1_dir.path().to_path_buf(),
            thread_id: thr.id.clone(),
            thread_title: thr.title.clone(),
            run_id: "run_skill_1".to_owned(),
            node_id: "node_skill_1".to_owned(),
            agent_id: "claude".to_owned(),
            slot_key: Some("claude::native_official".to_owned()),
            slot_label: Some("Claude Code".to_owned()),
            original_input: "Run security audit".to_owned(),
            gateway_target_id: None,
            gateway_model: None,
            socket_path: daemon.socket_path.clone(),
            hub_binary_override: Some(legatod_bin.clone()),
            user_home_override: Some(fake_user_home.path().to_path_buf()),
            carry_over_grants: None,
        })
        .await;

    let active_claude = state
        .mcp_hub
        .active_skills_for_run(&inj_claude.run_token)
        .await;
    assert!(active_claude.contains(&"audit-helper".to_owned()));
    assert!(active_claude.contains(&"ws1-only-skill".to_owned()));
    assert!(
        !active_claude.contains(&"native-dup".to_owned()),
        "identical native skill must be deduplicated in overlay mode"
    );

    let prompt_sec = inj_claude
        .skill_prompt_section
        .as_deref()
        .ok_or("missing progressive disclosure skill prompt section")?;
    assert!(prompt_sec.contains("audit-helper"));
    assert!(prompt_sec.contains("Performs deep security audits with bundled script."));
    assert!(prompt_sec.contains("skill_read"));
    assert!(
        !prompt_sec.contains("DETAILED_INSTRUCTION_BODY_NEVER_IN_SYSTEM_PROMPT"),
        "system prompt must NEVER leak full SKILL.md body!"
    );

    // 5. Real `legatod mcp --socket <sock> --run <token>` stdio relay E2E test!
    let mut child = tokio::process::Command::new(&inj_claude.hub_command)
        .args(&inj_claude.hub_args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = child.stdin.take().ok_or("stdin")?;
    let stdout = child.stdout.take().ok_or("stdout")?;
    let mut lines = BufReader::new(stdout).lines();

    async fn call_relay(
        stdin: &mut tokio::process::ChildStdin,
        lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
        payload: Value,
    ) -> Result<Value, Box<dyn std::error::Error>> {
        let txt = format!("{payload}\n");
        stdin.write_all(txt.as_bytes()).await?;
        stdin.flush().await?;
        let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
            .await??
            .ok_or("relay closed")?;
        let val: Value = serde_json::from_str(&line)?;
        Ok(val)
    }

    let init = call_relay(
        &mut stdin,
        &mut lines,
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    )
    .await?;
    assert_eq!(
        init.pointer("/result/serverInfo/name")
            .and_then(Value::as_str),
        Some("legato_hub")
    );

    // Verify `tools/list` advertises `skill_list`, `skill_read`, `skill_files`
    let tools = call_relay(
        &mut stdin,
        &mut lines,
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    )
    .await?;
    let tnames: Vec<&str> = tools
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .ok_or("tools array")?
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .collect();
    assert!(tnames.contains(&"skill_list"));
    assert!(tnames.contains(&"skill_read"));
    assert!(tnames.contains(&"skill_files"));

    // Call `skill_list`
    let slist = call_relay(
        &mut stdin,
        &mut lines,
        serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"skill_list","arguments":{}}}),
    )
    .await?;
    let slist_json: Value = serde_json::from_str(
        slist
            .pointer("/result/content/0/text")
            .and_then(Value::as_str)
            .unwrap_or("{}"),
    )?;
    assert_eq!(
        slist_json
            .pointer("/skills")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(2)
    );

    // Call `skill_read` -> returns full SKILL.md body + read-only absolute script path!
    let sread = call_relay(
        &mut stdin,
        &mut lines,
        serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"skill_read","arguments":{"skill":"audit-helper"}}}),
    )
    .await?;
    let sread_json: Value = serde_json::from_str(
        sread
            .pointer("/result/content/0/text")
            .and_then(Value::as_str)
            .unwrap_or("{}"),
    )?;
    assert!(
        sread_json
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .contains("DETAILED_INSTRUCTION_BODY_NEVER_IN_SYSTEM_PROMPT")
    );
    assert_eq!(
        sread_json.get("read_only").and_then(Value::as_bool),
        Some(true)
    );
    let script_abs = sread_json
        .pointer("/scripts/0/absolute_path")
        .and_then(Value::as_str)
        .ok_or("missing script absolute_path")?;
    assert!(Path::new(script_abs).is_absolute());

    // Execute the read-only script path directly via shell (simulating Harness shell execution!)
    let exec_out = StdCommand::new(script_abs).output()?;
    assert!(exec_out.status.success());
    assert!(String::from_utf8_lossy(&exec_out.stdout).contains("AUDIT_SCRIPT_EXECUTED_OK"));
    // Verify the Harness CANNOT overwrite the read-only script in Legato's capability library!
    assert!(
        fs::write(script_abs, "tampered").is_err(),
        "capability library script must be read-only"
    );

    // Call `skill_files` to read supporting reference file & confirm traversal is rejected!
    let sfile = call_relay(
        &mut stdin,
        &mut lines,
        serde_json::json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"skill_files","arguments":{"skill":"audit-helper","path":"references/checklist.md"}}}),
    )
    .await?;
    assert!(
        sfile
            .pointer("/result/content/0/text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .contains("CHECKLIST_REF_CONTENT_42")
    );
    let strav = call_relay(
        &mut stdin,
        &mut lines,
        serde_json::json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"skill_files","arguments":{"skill":"audit-helper","path":"../../etc/passwd"}}}),
    )
    .await?;
    assert!(
        strav.get("error").is_some(),
        "path traversal in skill_files must fail"
    );

    drop(stdin);
    let _ = child.kill().await;

    // 6. Workspace isolation: ws2 MUST NOT see `ws1-only-skill`!
    let inj_ws2 = state
        .mcp_hub
        .prepare_run_injection(RunMcpRegistration {
            workspace_id: ws2.id.clone(),
            workspace_name: ws2.name.clone(),
            workspace_root: ws2_dir.path().to_path_buf(),
            thread_id: thr.id.clone(),
            thread_title: thr.title.clone(),
            run_id: "run_skill_ws2".to_owned(),
            node_id: "node_skill_ws2".to_owned(),
            agent_id: "claude".to_owned(),
            slot_key: None,
            slot_label: None,
            original_input: "ws2".to_owned(),
            gateway_target_id: None,
            gateway_model: None,
            socket_path: daemon.socket_path.clone(),
            hub_binary_override: Some(legatod_bin.clone()),
            user_home_override: Some(fake_user_home.path().to_path_buf()),
            carry_over_grants: None,
        })
        .await;
    let active_ws2 = state
        .mcp_hub
        .active_skills_for_run(&inj_ws2.run_token)
        .await;
    assert!(active_ws2.contains(&"audit-helper".to_owned()));
    assert!(!active_ws2.contains(&"ws1-only-skill".to_owned()));

    // 7. Strict mode on Claude disables native dedup -> `native-dup` IS now supplied by Legato!
    state
        .mcp_hub
        .set_strict_mode(McpSetStrictModeParams {
            harness_id: "claude".to_owned(),
            strict: true,
        })
        .await?;
    let inj_strict = state
        .mcp_hub
        .prepare_run_injection(RunMcpRegistration {
            workspace_id: ws1.id.clone(),
            workspace_name: ws1.name.clone(),
            workspace_root: ws1_dir.path().to_path_buf(),
            thread_id: thr.id.clone(),
            thread_title: thr.title.clone(),
            run_id: "run_skill_strict".to_owned(),
            node_id: "node_skill_strict".to_owned(),
            agent_id: "claude".to_owned(),
            slot_key: None,
            slot_label: None,
            original_input: "strict".to_owned(),
            gateway_target_id: None,
            gateway_model: None,
            socket_path: daemon.socket_path.clone(),
            hub_binary_override: Some(legatod_bin.clone()),
            user_home_override: Some(fake_user_home.path().to_path_buf()),
            carry_over_grants: None,
        })
        .await;
    let active_strict = state
        .mcp_hub
        .active_skills_for_run(&inj_strict.run_token)
        .await;
    assert!(inj_strict.strict_mode);
    assert!(active_strict.contains(&"native-dup".to_owned()));

    // 8. Failover handoff Claude -> Codex: same capability set follows automatically!
    let inj_codex = state
        .mcp_hub
        .prepare_run_injection(RunMcpRegistration {
            workspace_id: ws1.id.clone(),
            workspace_name: ws1.name.clone(),
            workspace_root: ws1_dir.path().to_path_buf(),
            thread_id: thr.id.clone(),
            thread_title: thr.title.clone(),
            run_id: "run_skill_1".to_owned(),
            node_id: "node_skill_codex".to_owned(),
            agent_id: "codex".to_owned(),
            slot_key: Some("codex::native_official".to_owned()),
            slot_label: Some("Codex CLI".to_owned()),
            original_input: "Run security audit".to_owned(),
            gateway_target_id: None,
            gateway_model: None,
            socket_path: daemon.socket_path.clone(),
            hub_binary_override: Some(legatod_bin),
            user_home_override: Some(fake_user_home.path().to_path_buf()),
            carry_over_grants: None,
        })
        .await;
    let active_codex = state
        .mcp_hub
        .active_skills_for_run(&inj_codex.run_token)
        .await;
    assert!(active_codex.contains(&"audit-helper".to_owned()));
    assert!(active_codex.contains(&"ws1-only-skill".to_owned()));
    assert!(active_codex.contains(&"native-dup".to_owned()));
    assert!(
        inj_codex
            .skill_prompt_section
            .as_deref()
            .unwrap_or("")
            .contains("audit-helper")
    );

    // Codex can immediately call `skill_read` through `handle_bridge_rpc`!
    let codex_read = state
        .mcp_hub
        .handle_bridge_rpc(
            Some(&inj_codex.run_token),
            &serde_json::json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"skill_read","arguments":{"skill":"audit-helper"}}}),
        )
        .await
        .ok_or("no codex skill_read resp")?;
    assert!(
        codex_read
            .pointer("/result/content/0/text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .contains("DETAILED_INSTRUCTION_BODY_NEVER_IN_SYSTEM_PROMPT")
    );

    state
        .mcp_hub
        .release_run_session(&inj_claude.run_token)
        .await;
    state.mcp_hub.release_run_session(&inj_ws2.run_token).await;
    state
        .mcp_hub
        .release_run_session(&inj_strict.run_token)
        .await;
    state
        .mcp_hub
        .release_run_session(&inj_codex.run_token)
        .await;
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn uds_rpc_skill_and_capability_routes_roundtrip() -> Result<(), Box<dyn std::error::Error>> {
    use legato_protocol::{
        CapabilityScanResult, CapabilityScopeSetResult, SkillDeleteResult, SkillHistoryResult,
        SkillInstallResult, SkillListResult, SkillReadResult, SkillSaveResult,
    };

    let home = tempdir()?;
    let daemon = boot_skill_test_daemon(home.path()).await?;
    let client = legato_client::DaemonClient::connect(&daemon.socket_path).await?;

    let inst: SkillInstallResult = client
        .call(
            "skill.install",
            &SkillInstallParams {
                source_kind: SkillSourceKind::CreatedInLegato,
                path: None,
                zip_path: None,
                git_url: None,
                git_ref: None,
                git_subdir: None,
                name: Some("uds-rpc-skill".to_owned()),
                description: Some("Verifies UDS RPC routing for Skill Hub.".to_owned()),
                content_md: None,
                scope: Some(McpCapabilityScope::Global),
                workspace_id: None,
                harnesses: None,
                enabled: Some(true),
                source_harness: None,
                overwrite_skill_id: None,
            },
        )
        .await?;
    assert_eq!(inst.skill.slug, "uds-rpc-skill");

    let listed: SkillListResult = client
        .call("skill.list", &SkillListParams::default())
        .await?;
    assert!(listed.skills.iter().any(|s| s.id == inst.skill.id));

    let read: SkillReadResult = client
        .call(
            "skill.read",
            &SkillReadParams {
                skill_id: inst.skill.id.clone(),
                relative_path: None,
            },
        )
        .await?;
    assert!(read.skill_md.contains("uds-rpc-skill"));

    let saved: SkillSaveResult = client
        .call(
            "skill.save",
            &SkillSaveParams {
                skill_id: inst.skill.id.clone(),
                content_md: "---\nname: uds-rpc-skill\ndescription: Updated over UDS RPC.\n---\n\n# Updated\n".to_owned(),
                relative_path: None,
                note: Some("UDS edit".to_owned()),
            },
        )
        .await?;
    assert_eq!(saved.skill.revision_count, 2);

    let hist: SkillHistoryResult = client
        .call(
            "skill.history",
            &SkillHistoryParams {
                skill_id: inst.skill.id.clone(),
            },
        )
        .await?;
    assert_eq!(hist.revisions.len(), 2);

    let scoped: CapabilityScopeSetResult = client
        .call(
            "capability.scope_set",
            &CapabilityScopeSetParams {
                kind: CapabilityKind::Skill,
                id: inst.skill.id.clone(),
                scope: McpCapabilityScope::Global,
                workspace_ids: Vec::new(),
                harnesses: Some(vec!["claude".to_owned()]),
                enabled: Some(true),
            },
        )
        .await?;
    assert_eq!(
        scoped.skill.as_ref().map(|s| s.harnesses.clone()),
        Some(vec!["claude".to_owned()])
    );

    // Read-only real-machine `capability.scan` sanity check (must never panic on symlinks/existing dirs!)
    let scan: CapabilityScanResult = client
        .call("capability.scan", &CapabilityScanParams::default())
        .await?;
    let _ = (scan.unimported_mcp_count, scan.unimported_skill_count);

    let deleted: SkillDeleteResult = client
        .call(
            "skill.delete",
            &SkillDeleteParams {
                skill_id: inst.skill.id,
                force: true,
            },
        )
        .await?;
    assert!(deleted.deleted);

    daemon.shutdown().await;
    Ok(())
}
