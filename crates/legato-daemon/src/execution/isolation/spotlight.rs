use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::Utc;
use legato_protocol::{ErrorCode, RpcError, SpotlightStatus};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::infra::sandbox::{safe_remove_dir_within, stays_within_workspace};

const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".nuxt",
    "dist",
    "build",
];
const MAX_SPOTLIGHT_FILE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SpotlightManifest {
    workspace_id: String,
    main_root: String,
    lease_id: Option<String>,
    source_worktree_path: String,
    source_label: Option<String>,
    backup_ref: Option<String>,
    enabled_at: i64,
    /// Files that existed in `main_root` prior to spotlighting and were overwritten or removed;
    /// their exact original bytes are stored under `<backup_dir>/<rel_path>`.
    backed_up_files: Vec<String>,
    /// Files that did NOT exist in `main_root` before spotlighting and were created by mirroring;
    /// deleted cleanly upon `disable_spotlight`.
    added_files: Vec<String>,
}

fn spotlights_root(home_dir: &Path) -> PathBuf {
    home_dir.join("spotlights")
}

fn safe_ws_key(workspace_id: &str) -> String {
    let clean: String = workspace_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(64)
        .collect();
    if clean.is_empty() {
        "default".to_owned()
    } else {
        clean
    }
}

fn manifest_path(home_dir: &Path, workspace_id: &str) -> PathBuf {
    spotlights_root(home_dir).join(format!("{}.json", safe_ws_key(workspace_id)))
}

fn backup_dir_path(home_dir: &Path, workspace_id: &str) -> PathBuf {
    spotlights_root(home_dir).join(format!("{}_backup", safe_ws_key(workspace_id)))
}

/// Inspect whether Worktree Spotlight mirror is currently active for `workspace_id`.
#[must_use]
pub fn spotlight_status(home_dir: &Path, workspace_id: &str) -> SpotlightStatus {
    let mp = manifest_path(home_dir, workspace_id);
    let Ok(raw) = std::fs::read_to_string(&mp) else {
        return SpotlightStatus {
            active: false,
            workspace_id: workspace_id.to_owned(),
            ..Default::default()
        };
    };
    let Ok(manifest) = serde_json::from_str::<SpotlightManifest>(&raw) else {
        return SpotlightStatus {
            active: false,
            workspace_id: workspace_id.to_owned(),
            ..Default::default()
        };
    };
    SpotlightStatus {
        active: true,
        workspace_id: manifest.workspace_id,
        lease_id: manifest.lease_id,
        source_worktree_path: Some(manifest.source_worktree_path),
        source_label: manifest.source_label,
        mirrored_files: manifest.backed_up_files.len() + manifest.added_files.len(),
        backup_ref: manifest.backup_ref,
        enabled_at: Some(manifest.enabled_at),
    }
}

/// Explicitly opt-in to mirror a candidate worktree's edits onto `main_root` so local dev servers
/// and browsers can live-preview the candidate without switching ports or branches.
///
/// Guarantees:
/// - Rejects nested spotlighting while another spotlight is already active (must disable first).
/// - Saves a private Git ref backup (when Git repo) AND exact byte-for-byte pre-spotlight copies
///   of every overwritten/deleted file under `<home_dir>/spotlights/<ws>_backup`.
/// - `disable_spotlight` restores `main_root` byte-for-byte to its exact pre-spotlight state.
pub fn enable_spotlight(
    home_dir: &Path,
    workspace_id: &str,
    main_root: &Path,
    worktree_path: &Path,
    lease_id: Option<&str>,
    label: Option<&str>,
) -> Result<SpotlightStatus, RpcError> {
    if !main_root.is_dir() {
        return Err(RpcError::new(
            ErrorCode::NotFound,
            format!("main workspace directory not found: {}", main_root.display()),
        ));
    }
    if !worktree_path.is_dir() {
        return Err(RpcError::new(
            ErrorCode::NotFound,
            format!("candidate worktree not found: {}", worktree_path.display()),
        ));
    }
    let mp = manifest_path(home_dir, workspace_id);
    if mp.exists() {
        return Err(RpcError::new(
            ErrorCode::Conflict,
            "Worktree Spotlight is already active on this workspace; disable the current Spotlight before switching.",
        ));
    }

    let main_canon = main_root
        .canonicalize()
        .unwrap_or_else(|_| main_root.to_path_buf());
    let wt_canon = worktree_path
        .canonicalize()
        .unwrap_or_else(|_| worktree_path.to_path_buf());
    if main_canon == wt_canon {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "cannot spotlight main checkout onto itself",
        ));
    }

    let root_dir = spotlights_root(home_dir);
    std::fs::create_dir_all(&root_dir)
        .map_err(|e| RpcError::new(ErrorCode::IoError, e.to_string()))?;
    let bdir = backup_dir_path(home_dir, workspace_id);
    if bdir.exists() {
        safe_remove_dir_within(&root_dir, &bdir)
            .map_err(|e| RpcError::new(ErrorCode::IoError, e.to_string()))?;
    }
    std::fs::create_dir_all(&bdir)
        .map_err(|e| RpcError::new(ErrorCode::IoError, e.to_string()))?;

    // Optional private Git ref safety net (non-fatal on non-Git dirs).
    let backup_ref =
        super::turn_ref::capture_private_turn_ref(main_root, &format!("spotlight/{}/pre", safe_ws_key(workspace_id)));

    let main_files = scan_workspace_hashes(main_root);
    let wt_files = scan_workspace_hashes(worktree_path);

    let all_keys: BTreeSet<String> = main_files
        .keys()
        .chain(wt_files.keys())
        .cloned()
        .collect();

    let mut backed_up_files = Vec::new();
    let mut added_files = Vec::new();

    for rel in all_keys {
        let in_main = main_files.get(&rel);
        let in_wt = wt_files.get(&rel);
        if in_main == in_wt {
            continue;
        }
        let main_target = main_root.join(&rel);
        if !path_safe_under_root(main_root, &main_target) {
            continue;
        }
        match (in_main, in_wt) {
            (Some(_), Some(_)) => {
                // File modified in candidate worktree: back up original main bytes, then copy candidate.
                copy_to_backup(&bdir, &rel, &main_target)?;
                backed_up_files.push(rel.clone());
                let src = worktree_path.join(&rel);
                if let Some(parent) = main_target.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::copy(&src, &main_target)
                    .map_err(|e| RpcError::new(ErrorCode::IoError, e.to_string()))?;
            }
            (None, Some(_)) => {
                // File added in candidate worktree: track as added so disable removes it cleanly.
                let src = worktree_path.join(&rel);
                if let Some(parent) = main_target.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::copy(&src, &main_target)
                    .map_err(|e| RpcError::new(ErrorCode::IoError, e.to_string()))?;
                added_files.push(rel);
            }
            (Some(_), None) => {
                // File deleted in candidate worktree: back up original main bytes, then remove from main.
                copy_to_backup(&bdir, &rel, &main_target)?;
                backed_up_files.push(rel);
                let _ = std::fs::remove_file(&main_target);
            }
            (None, None) => {}
        }
    }

    let enabled_at = Utc::now().timestamp_millis();
    let manifest = SpotlightManifest {
        workspace_id: workspace_id.to_owned(),
        main_root: main_root.display().to_string(),
        lease_id: lease_id.map(str::to_owned),
        source_worktree_path: worktree_path.display().to_string(),
        source_label: label.map(str::to_owned),
        backup_ref: backup_ref.clone(),
        enabled_at,
        backed_up_files,
        added_files,
    };

    let tmp_mp = mp.with_extension("json.tmp");
    let json_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;
    std::fs::write(&tmp_mp, json_bytes)
        .map_err(|e| RpcError::new(ErrorCode::IoError, e.to_string()))?;
    std::fs::rename(&tmp_mp, &mp)
        .map_err(|e| RpcError::new(ErrorCode::IoError, e.to_string()))?;

    Ok(SpotlightStatus {
        active: true,
        workspace_id: workspace_id.to_owned(),
        lease_id: manifest.lease_id,
        source_worktree_path: Some(manifest.source_worktree_path),
        source_label: manifest.source_label,
        mirrored_files: manifest.backed_up_files.len() + manifest.added_files.len(),
        backup_ref,
        enabled_at: Some(enabled_at),
    })
}

/// Turn off Worktree Spotlight mirror and restore `main_root` byte-for-byte to its exact
/// pre-spotlight working tree state.
pub fn disable_spotlight(
    home_dir: &Path,
    workspace_id: &str,
    main_root: &Path,
) -> Result<SpotlightStatus, RpcError> {
    let mp = manifest_path(home_dir, workspace_id);
    if !mp.exists() {
        return Ok(SpotlightStatus {
            active: false,
            workspace_id: workspace_id.to_owned(),
            ..Default::default()
        });
    }
    let raw = std::fs::read_to_string(&mp)
        .map_err(|e| RpcError::new(ErrorCode::IoError, e.to_string()))?;
    let manifest: SpotlightManifest = serde_json::from_str(&raw)
        .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;

    let root_dir = spotlights_root(home_dir);
    let bdir = backup_dir_path(home_dir, workspace_id);

    // 1. Remove files that were added only by the mirrored worktree.
    for rel in &manifest.added_files {
        let target = main_root.join(rel);
        if path_safe_under_root(main_root, &target) && target.is_file() {
            let _ = std::fs::remove_file(&target);
            prune_empty_parents(target.parent(), main_root);
        }
    }

    // 2. Restore exact pre-spotlight bytes for all modified or removed files.
    for rel in &manifest.backed_up_files {
        let backup_src = bdir.join(rel);
        let target = main_root.join(rel);
        if backup_src.is_file() && path_safe_under_root(main_root, &target) {
            if let Some(parent) = target.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::copy(&backup_src, &target)
                .map_err(|e| RpcError::new(ErrorCode::IoError, e.to_string()))?;
        }
    }

    let _ = std::fs::remove_file(&mp);
    if bdir.exists() {
        let _ = safe_remove_dir_within(&root_dir, &bdir);
    }

    Ok(SpotlightStatus {
        active: false,
        workspace_id: workspace_id.to_owned(),
        ..Default::default()
    })
}

fn path_safe_under_root(root: &Path, candidate: &Path) -> bool {
    if candidate
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    if candidate.exists() {
        return stays_within_workspace(root, candidate);
    }
    let Ok(root_canon) = root.canonicalize() else {
        return false;
    };
    let mut anc = candidate.parent();
    while let Some(dir) = anc {
        if dir.exists() {
            return dir
                .canonicalize()
                .is_ok_and(|d| d.starts_with(&root_canon));
        }
        anc = dir.parent();
    }
    false
}

fn copy_to_backup(backup_dir: &Path, rel: &str, src: &Path) -> Result<(), RpcError> {
    let dest = backup_dir.join(rel);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| RpcError::new(ErrorCode::IoError, e.to_string()))?;
    }
    std::fs::copy(src, &dest).map_err(|e| RpcError::new(ErrorCode::IoError, e.to_string()))?;
    Ok(())
}

fn prune_empty_parents(mut dir: Option<&Path>, stop_at: &Path) {
    while let Some(d) = dir {
        if d == stop_at || !d.starts_with(stop_at) {
            break;
        }
        let is_empty = std::fs::read_dir(d)
            .ok()
            .is_some_and(|mut it| it.next().is_none());
        if !is_empty {
            break;
        }
        if std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

fn scan_workspace_hashes(root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    walk_hash_dir(root, root, &mut out);
    out
}

fn walk_hash_dir(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            walk_hash_dir(root, &path, out);
        } else if meta.is_file() && meta.len() <= MAX_SPOTLIGHT_FILE_BYTES {
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let mut hasher = Sha256::new();
            hasher.update(&bytes);
            let digest = hasher.finalize();
            let mut hash = String::with_capacity(digest.len() * 2);
            for b in digest {
                use std::fmt::Write;
                let _ = write!(&mut hash, "{b:02x}");
            }
            out.insert(rel.to_string_lossy().replace('\\', "/"), hash);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotlight_mirrors_candidate_and_restores_main_byte_for_byte()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path().join("home");
        let main_dir = tmp.path().join("main");
        let cand_dir = tmp.path().join("cand_a");
        std::fs::create_dir_all(&home)?;
        std::fs::create_dir_all(main_dir.join("src"))?;
        std::fs::create_dir_all(cand_dir.join("src"))?;

        // Original main files (including an uncommitted local edit + a file candidate deletes)
        std::fs::write(main_dir.join("src/app.ts"), "export const v = 'main-dirty';\n")?;
        std::fs::write(main_dir.join("src/keep.ts"), "original-keep\n")?;

        // Candidate modifies app.ts, deletes keep.ts, and adds feature.ts
        std::fs::write(cand_dir.join("src/app.ts"), "export const v = 'candidate-a';\n")?;
        std::fs::write(cand_dir.join("src/feature.ts"), "export const feat = 42;\n")?;

        let st = enable_spotlight(
            &home,
            "ws_1",
            &main_dir,
            &cand_dir,
            Some("lease_a"),
            Some("Candidate A"),
        )?;
        assert!(st.active);
        assert_eq!(st.mirrored_files, 3);
        assert_eq!(
            std::fs::read_to_string(main_dir.join("src/app.ts"))?,
            "export const v = 'candidate-a';\n"
        );
        assert_eq!(
            std::fs::read_to_string(main_dir.join("src/feature.ts"))?,
            "export const feat = 42;\n"
        );
        assert!(!main_dir.join("src/keep.ts").exists());

        // Nested spotlight MUST be rejected cleanly!
        let nested = enable_spotlight(&home, "ws_1", &main_dir, &cand_dir, None, None);
        assert!(nested.is_err());

        // Disable restores exact original bytes and removes candidate-added file!
        let off = disable_spotlight(&home, "ws_1", &main_dir)?;
        assert!(!off.active);
        assert_eq!(
            std::fs::read_to_string(main_dir.join("src/app.ts"))?,
            "export const v = 'main-dirty';\n"
        );
        assert_eq!(
            std::fs::read_to_string(main_dir.join("src/keep.ts"))?,
            "original-keep\n"
        );
        assert!(!main_dir.join("src/feature.ts").exists());
        Ok(())
    }
}
