pub mod fs_ops;
pub mod patch_apply;
pub mod pool;
pub mod snapshot;
pub mod spotlight;
pub mod turn_ref;
pub mod worktree;

#[cfg(test)]
mod tests;

pub use fs_ops::{
    open_in_external_editor, read_safe_workspace_file_with_meta,
    write_safe_workspace_file_checked,
};
#[allow(unused_imports)]
pub use patch_apply::{
    apply_patch_elastic, apply_patch_hunks_to_workspace, apply_patch_to_workspace,
    apply_raw_diff_elastic, revert_patch_in_workspace, run_verify_command_in_dir,
    two_stage_clean_merge_worktree, verify_diff_in_staging_worktree, verify_patch_command,
};
#[allow(unused_imports)]
pub use pool::{WorktreePool, global_worktree_pool};
pub use snapshot::{
    SnapshotManifest, capture_snapshot, diff_workspace_against_manifest, restore_snapshot,
    unified_diff_file,
};
pub use spotlight::{disable_spotlight, enable_spotlight, spotlight_status};
pub use turn_ref::{capture_private_turn_ref, compute_turn_or_session_diff};
#[allow(unused_imports)]
pub use worktree::{
    WorktreeLease, allocate_worktree_port_base, cleanup_worktree, cleanup_worktree_path,
    git_diff_stat, git_dirty_paths, git_head_sha, prepare_isolated_slot, prepare_worktree,
    prepare_worktree_from_snapshot, reconcile_orphan_worktree_dirs, shared_worktree_env,
    shared_worktree_env_for_slot,
};
