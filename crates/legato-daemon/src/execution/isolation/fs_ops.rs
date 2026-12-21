use std::path::Path;
use std::process::Command;
use std::time::UNIX_EPOCH;

use legato_protocol::{ErrorCode, ExternalEditor, RpcError};

use crate::infra::sandbox::{is_safe_workspace_rel_path, stays_within_workspace};

fn file_mtime_ms(path: &Path) -> Option<i64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let dur = modified.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(dur.as_millis()).ok()
}

pub fn read_safe_workspace_file_with_meta(
    base_root: &Path,
    rel_path: &str,
) -> Result<(String, Option<i64>), RpcError> {
    let rel = Path::new(rel_path);
    if !is_safe_workspace_rel_path(rel) {
        return Err(RpcError::new(
            ErrorCode::Unauthorized,
            format!("path '{rel_path}' is blocked by workspace safety policy"),
        ));
    }
    let full = base_root.join(rel);
    if !full.is_file() {
        return Err(RpcError::new(
            ErrorCode::NotFound,
            format!("file not found: {rel_path}"),
        ));
    }
    if !stays_within_workspace(base_root, &full) {
        return Err(RpcError::new(
            ErrorCode::Unauthorized,
            format!("path '{rel_path}' escapes workspace boundary"),
        ));
    }
    let mtime_ms = file_mtime_ms(&full);
    let content = std::fs::read_to_string(&full)
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
    Ok((content, mtime_ms))
}

#[allow(dead_code)]
pub fn read_safe_workspace_file(base_root: &Path, rel_path: &str) -> Result<String, RpcError> {
    read_safe_workspace_file_with_meta(base_root, rel_path).map(|(content, _)| content)
}

/// Write a workspace (or worktree) file after strict sandbox validation and optional optimistic
/// `expected_mtime_ms` concurrency check (preventing silent overwrite of external edits).
pub fn write_safe_workspace_file_checked(
    base_root: &Path,
    rel_path: &str,
    content: &str,
    expected_mtime_ms: Option<i64>,
) -> Result<(usize, Option<i64>), RpcError> {
    let rel = Path::new(rel_path);
    if !is_safe_workspace_rel_path(rel) {
        return Err(RpcError::new(
            ErrorCode::Unauthorized,
            format!("path '{rel_path}' is blocked by workspace safety policy"),
        ));
    }
    let full = base_root.join(rel);
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
    }
    // Verify parent stays inside workspace before writing.
    if let Some(parent) = full.parent()
        && !stays_within_workspace(base_root, parent)
    {
        return Err(RpcError::new(
            ErrorCode::Unauthorized,
            format!("path '{rel_path}' escapes workspace boundary"),
        ));
    }
    if let Some(expected) = expected_mtime_ms
        && full.is_file()
        && let Some(actual) = file_mtime_ms(&full)
        && actual != expected
    {
        return Err(RpcError::new(
            ErrorCode::Conflict,
            format!(
                "file '{rel_path}' was modified externally on disk (expected mtime {expected}, actual {actual})"
            ),
        ));
    }
    std::fs::write(&full, content.as_bytes())
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;
    Ok((content.len(), file_mtime_ms(&full)))
}

/// Write a workspace (or worktree) file after strict sandbox validation (for light inline edit + Cmd+S).
#[allow(dead_code)]
pub fn write_safe_workspace_file(
    base_root: &Path,
    rel_path: &str,
    content: &str,
) -> Result<usize, RpcError> {
    write_safe_workspace_file_checked(base_root, rel_path, content, None).map(|(n, _)| n)
}

/// Open a workspace or worktree file in Cursor, VS Code, Zed, or Finder at an optional line number.
pub fn open_in_external_editor(
    editor: ExternalEditor,
    target_path: &Path,
    line: Option<u32>,
) -> Result<bool, RpcError> {
    let path_str = target_path.display().to_string();
    let with_line = match line {
        Some(ln) if ln > 0 => format!("{path_str}:{ln}"),
        _ => path_str.clone(),
    };

    let launched = match editor {
        ExternalEditor::Cursor => Command::new("cursor")
            .args(["-g", &with_line])
            .spawn()
            .or_else(|_| {
                Command::new("open")
                    .args(["-a", "Cursor", &path_str])
                    .spawn()
            })
            .is_ok(),
        ExternalEditor::Vscode => Command::new("code")
            .args(["-g", &with_line])
            .spawn()
            .or_else(|_| {
                Command::new("open")
                    .args(["-a", "Visual Studio Code", &path_str])
                    .spawn()
            })
            .is_ok(),
        ExternalEditor::Zed => Command::new("zed")
            .arg(&with_line)
            .spawn()
            .or_else(|_| Command::new("open").args(["-a", "Zed", &path_str]).spawn())
            .is_ok(),
        ExternalEditor::Finder => Command::new("open").args(["-R", &path_str]).spawn().is_ok(),
    };

    Ok(launched)
}
