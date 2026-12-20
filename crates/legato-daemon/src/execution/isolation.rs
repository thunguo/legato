pub mod fs_ops;
pub mod patch_apply;
pub mod snapshot;
pub mod worktree;

#[cfg(test)]
mod tests;

pub use fs_ops::{open_in_external_editor, read_safe_workspace_file, write_safe_workspace_file};
pub use patch_apply::{
    apply_patch_hunks_to_workspace, apply_patch_to_workspace, revert_patch_in_workspace,
    verify_patch_command,
};
pub use snapshot::{
    SnapshotManifest, capture_snapshot, diff_workspace_against_manifest, restore_snapshot,
};
pub use worktree::{WorktreeLease, git_diff_stat, git_head_sha, prepare_isolated_slot};
#[cfg(test)]
pub use worktree::{cleanup_worktree, prepare_worktree};
