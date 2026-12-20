pub mod mcp;
pub mod skill;

use std::path::{Path, PathBuf};

use legato_protocol::{
    CapabilityConflictAction, CapabilityImportParams, CapabilityImportResult, CapabilityScanParams,
    CapabilityScanResult, CapabilitySyncState, McpCapabilityScope, McpScanNativeParams, RpcError,
    SkillInstallParams, SkillSourceKind,
};

pub use mcp::McpHub;
pub use skill::SkillHub;

/// Unified read-only capability scan across all 7 Harnesses (global + project) for both MCPs and Skills.
pub async fn scan_capabilities(
    mcp_hub: &McpHub,
    skill_hub: &SkillHub,
    params: CapabilityScanParams,
    user_home_override: Option<&Path>,
) -> CapabilityScanResult {
    let ws_path = params.workspace_root.as_deref().map(Path::new);
    let (mcp_res, skill_entries) = tokio::join!(
        mcp_hub.scan_native(
            McpScanNativeParams {
                workspace_root: params.workspace_root.clone(),
            },
            user_home_override,
        ),
        skill_hub.scan_native(ws_path, user_home_override),
    );
    let mcp_entries = mcp_res.entries;

    let unimported_mcp_count = mcp_entries
        .iter()
        .filter(|e| e.sync_state == CapabilitySyncState::NativeOnly)
        .count();
    let unimported_skill_count = skill_entries
        .iter()
        .filter(|e| e.sync_state == CapabilitySyncState::NativeOnly)
        .count();
    let diverged_mcp_count = mcp_entries
        .iter()
        .filter(|e| e.sync_state == CapabilitySyncState::BothDiverged)
        .count();
    let diverged_skill_count = skill_entries
        .iter()
        .filter(|e| e.sync_state == CapabilitySyncState::BothDiverged)
        .count();

    CapabilityScanResult {
        mcp_entries,
        skill_entries,
        unimported_mcp_count,
        unimported_skill_count,
        diverged_mcp_count,
        diverged_skill_count,
    }
}

/// Unified batch import for selected native/project MCP servers and Skills.
pub async fn import_capabilities(
    mcp_hub: &McpHub,
    skill_hub: &SkillHub,
    params: CapabilityImportParams,
    user_home_override: Option<&Path>,
) -> Result<CapabilityImportResult, RpcError> {
    let mut imported_mcps = Vec::new();
    let mut imported_skills = Vec::new();
    let mut skipped = Vec::new();
    let mut warnings = Vec::new();

    for mcp_item in &params.mcp_items {
        match mcp_hub
            .import_native_item(
                mcp_item,
                params.scope,
                params.workspace_id.clone(),
                params.confirm_stdio,
                params.conflict_action,
            )
            .await
        {
            Ok(Some(view)) => imported_mcps.push(view),
            Ok(None) => skipped.push(format!("mcp:{}", mcp_item.name)),
            Err(err) => warnings.push(format!("mcp:{}: {}", mcp_item.name, err.detail)),
        }
    }

    for skill_item in &params.skill_items {
        let src_path = Path::new(&skill_item.source_path);
        let slug_hint = src_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("skill");
        let existing = skill_hub.find_by_source_or_slug(&skill_item.source_path, slug_hint);

        if let Some(ref prev) = existing {
            let src_for_inspect = PathBuf::from(&skill_item.source_path);
            let inspected = tokio::task::spawn_blocking(move || {
                skill::store::inspect_skill_dir(&src_for_inspect).ok()
            })
            .await
            .ok()
            .flatten();
            if let Some(insp) = inspected
                && (prev.content_hash == insp.content_hash
                    || params.conflict_action == CapabilityConflictAction::KeepCurrent)
            {
                skipped.push(format!("skill:{}", prev.slug));
                continue;
            }
        }

        let target_scope = params.scope.unwrap_or(
            if skill_item.is_project_level && params.workspace_id.is_some() {
                McpCapabilityScope::Workspace
            } else {
                McpCapabilityScope::Global
            },
        );
        let source_kind = if skill_item.is_project_level {
            SkillSourceKind::ProjectSkill
        } else {
            SkillSourceKind::NativeImport
        };

        match skill_hub
            .install(
                SkillInstallParams {
                    source_kind,
                    path: Some(skill_item.source_path.clone()),
                    zip_path: None,
                    git_url: None,
                    git_ref: None,
                    git_subdir: None,
                    name: None,
                    description: None,
                    content_md: None,
                    scope: Some(target_scope),
                    workspace_id: params.workspace_id.clone(),
                    harnesses: None,
                    enabled: Some(true),
                    source_harness: Some(skill_item.harness_id.clone()),
                    overwrite_skill_id: existing.map(|e| e.id),
                },
                user_home_override,
            )
            .await
        {
            Ok(res) => {
                for w in res.warnings {
                    warnings.push(format!("skill:{}: {w}", res.skill.slug));
                }
                imported_skills.push(res.skill);
            }
            Err(err) => warnings.push(format!("skill:{}: {}", skill_item.source_path, err.detail)),
        }
    }

    Ok(CapabilityImportResult {
        imported_mcps,
        imported_skills,
        skipped,
        warnings,
    })
}
