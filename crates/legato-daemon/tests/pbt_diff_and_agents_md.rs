//! Property-based tests (Suite #1):
//! 1. `AGENTS.md` managed block updates preserve every byte outside `LEGATO:BEGIN..END`
//!    (including arbitrary UTF-8, CRLF, and files with/without trailing newline).
//! 2. Unified diff parsing, arbitrary Hunk subset filtering, elastic apply, and snapshot rollback
//!    restore the workspace byte-for-byte (including UTF-8 / CRLF / no trailing newline).

use legato_daemon::test_support::{
    LEGATO_BLOCK_BEGIN_LINE, LEGATO_BLOCK_END_LINE, apply_raw_diff_elastic, capture_snapshot,
    diff_workspace_against_manifest, filter_unified_diff_by_hunks, parse_unified_diff,
    restore_snapshot, write_shared_rules_to_agents_md,
};
use legato_db::Store;
use legato_protocol::{IsolationMode, WorkspaceMode};
use proptest::prelude::*;
use tempfile::TempDir;

fn pbt_config() -> ProptestConfig {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(128);
    ProptestConfig {
        cases,
        ..ProptestConfig::default()
    }
}

/// Safe prose generator that never accidentally contains Legato's sentinel markers.
fn arb_prose_block() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            "[a-zA-Z0-9 _.,:;!?/#()-]{0,40}",
            "[\u{4e00}-\u{4e50}a-z0-9 _-]{1,20}",
        ],
        0..6,
    )
    .prop_flat_map(|lines| {
        any::<bool>().prop_map(move |use_crlf| {
            let sep = if use_crlf { "\r\n" } else { "\n" };
            lines.join(sep)
        })
    })
}

fn arb_rule_list() -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec("[a-zA-Z0-9\u{4e00}-\u{4e20} _.,-]{3,32}", 0..5)
}

proptest! {
    #![proptest_config(pbt_config())]

    #[test]
    fn agents_md_outside_managed_block_is_byte_identical(
        prefix in arb_prose_block(),
        suffix in arb_prose_block(),
        trailing_nl in any::<bool>(),
        rules_v1 in arb_rule_list(),
        rules_v2 in arb_rule_list(),
    ) {
        let tmp = TempDir::new().map_err(|e| TestCaseError::fail(e.to_string()))?;
        let agents_path = tmp.path().join("AGENTS.md");

        // Build initial AGENTS.md with arbitrary prefix + existing managed block + arbitrary suffix.
        let mut initial = String::new();
        initial.push_str(&prefix);
        if !initial.is_empty() && !initial.ends_with('\n') {
            initial.push('\n');
        }
        let prefix_exact = initial.clone();
        initial.push_str(LEGATO_BLOCK_BEGIN_LINE);
        initial.push('\n');
        initial.push_str("- legacy rule\n");
        initial.push_str(LEGATO_BLOCK_END_LINE);
        if !suffix.is_empty() {
            initial.push('\n');
            initial.push_str(&suffix);
        }
        if trailing_nl && !initial.ends_with('\n') {
            initial.push('\n');
        }
        let suffix_exact = if !suffix.is_empty() {
            let mut s = format!("\n{suffix}");
            if trailing_nl && !s.ends_with('\n') {
                s.push('\n');
            }
            s
        } else if trailing_nl {
            "\n".to_owned()
        } else {
            String::new()
        };

        std::fs::write(&agents_path, initial.as_bytes())
            .map_err(|e| TestCaseError::fail(e.to_string()))?;

        // Update twice with different rule sets (including empty!).
        for rules in [&rules_v1, &rules_v2] {
            write_shared_rules_to_agents_md(tmp.path(), rules)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            let after = std::fs::read_to_string(&agents_path)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;

            if rules.is_empty() {
                // When rules are empty, block is cleanly removed or emptied without corrupting user prose.
                if !prefix.trim().is_empty() {
                    prop_assert!(after.contains(prefix.trim()));
                }
                if !suffix.trim().is_empty() {
                    prop_assert!(after.contains(suffix.trim()));
                }
            } else {
                let begin_idx = after.find(LEGATO_BLOCK_BEGIN_LINE);
                let end_idx = after.find(LEGATO_BLOCK_END_LINE);
                prop_assert!(begin_idx.is_some() && end_idx.is_some());
                if let (Some(b), Some(e)) = (begin_idx, end_idx) {
                    let observed_prefix = &after[..b];
                    let observed_suffix = &after[e + LEGATO_BLOCK_END_LINE.len()..];
                    prop_assert_eq!(
                        observed_prefix.as_bytes(),
                        prefix_exact.as_bytes(),
                        "prefix outside managed block mutated"
                    );
                    prop_assert_eq!(
                        observed_suffix.trim_start_matches('\n').as_bytes(),
                        suffix_exact.trim_start_matches('\n').as_bytes(),
                        "suffix outside managed block mutated"
                    );
                }
            }
        }
    }

    #[test]
    fn hunk_subset_filter_apply_and_snapshot_rollback_restore_exact_bytes(
        a_val in "[a-zA-Z0-9\u{4e00}-\u{4e20}_]{1,16}",
        b_val in "[a-zA-Z0-9\u{4e00}-\u{4e20}_]{1,16}",
        c_val in "[a-zA-Z0-9\u{4e00}-\u{4e20}_]{1,16}",
        pick_mask in 1u8..8u8,
        use_crlf in any::<bool>(),
        no_trailing_nl in any::<bool>(),
    ) {
        let tmp = TempDir::new().map_err(|e| TestCaseError::fail(e.to_string()))?;
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).map_err(|e| TestCaseError::fail(e.to_string()))?;
        let init_ok = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert!(init_ok.success());

        let eol = if use_crlf { "\r\n" } else { "\n" };
        // Separate 3 distant sections by >= 8 unchanged lines so git/unified diff emits 3 distinct hunks.
        let make_content = |v1: &str, v2: &str, v3: &str| {
            let lines = [
                format!("sec1 = {v1}"),
                "pad_a1".to_owned(),
                "pad_a2".to_owned(),
                "pad_a3".to_owned(),
                "pad_a4".to_owned(),
                "pad_a5".to_owned(),
                "pad_a6".to_owned(),
                "pad_a7".to_owned(),
                "pad_a8".to_owned(),
                format!("sec2 = {v2}"),
                "pad_b1".to_owned(),
                "pad_b2".to_owned(),
                "pad_b3".to_owned(),
                "pad_b4".to_owned(),
                "pad_b5".to_owned(),
                "pad_b6".to_owned(),
                "pad_b7".to_owned(),
                "pad_b8".to_owned(),
                format!("sec3 = {v3}"),
            ];
            let mut joined = lines.join(eol);
            if !no_trailing_nl {
                joined.push_str(eol);
            }
            joined
        };

        let orig_text = make_content("orig_one", "orig_two", "orig_three");
        let modified_text = make_content(
            &format!("new1_{a_val}"),
            &format!("new2_{b_val}"),
            &format!("new3_{c_val}"),
        );
        let file_path = repo.join("config.txt");
        std::fs::write(&file_path, orig_text.as_bytes())
            .map_err(|e| TestCaseError::fail(e.to_string()))?;

        let store = Store::open(tmp.path().join("legato.sqlite"))
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let ws = store
            .create_workspace(
                "DiffWS",
                &repo.display().to_string(),
                WorkspaceMode::Engineering,
                IsolationMode::DirectSnapshot,
            )
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let thr = store
            .create_thread(&ws.id, None, "DiffThread", WorkspaceMode::Engineering)
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let (snap_id, before_manifest) = capture_snapshot(&store, &repo, &thr.id, None, "before")
            .map_err(|e| TestCaseError::fail(e.detail))?;

        // Modify file and compute unified diff against snapshot
        std::fs::write(&file_path, modified_text.as_bytes())
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let computed = diff_workspace_against_manifest(&store, &repo, &before_manifest)
            .map_err(|e| TestCaseError::fail(e.detail))?;
        let parsed = parse_unified_diff(&computed.diff_text);
        prop_assert_eq!(parsed.len(), 1);
        let hunks = &parsed[0].hunks;
        prop_assert!(!hunks.is_empty());

        // Restore original bytes cleanly first, then apply ONLY the chosen hunk subset!
        restore_snapshot(&store, &snap_id)
            .map_err(|e| TestCaseError::fail(e.detail))?;
        let after_restore_1 = std::fs::read(&file_path)
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(after_restore_1, orig_text.as_bytes());

        let mut selected_ids = Vec::new();
        for (idx, h) in hunks.iter().enumerate() {
            if (pick_mask & (1u8 << (idx % 3))) != 0 {
                selected_ids.push(h.hunk_id.clone());
            }
        }
        if selected_ids.is_empty() {
            selected_ids.push(hunks[0].hunk_id.clone());
        }
        let filtered_diff = filter_unified_diff_by_hunks(&computed.diff_text, &selected_ids);
        prop_assert!(!filtered_diff.is_empty());

        apply_raw_diff_elastic("pbt_hunk", filtered_diff.as_bytes(), &repo)
            .map_err(|e| TestCaseError::fail(e.detail))?;

        // Rollback via snapshot MUST restore exact original bytes (including CRLF / UTF-8 / no trailing newline).
        restore_snapshot(&store, &snap_id)
            .map_err(|e| TestCaseError::fail(e.detail))?;
        let final_bytes = std::fs::read(&file_path)
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(final_bytes, orig_text.as_bytes());
    }
}
