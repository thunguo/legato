//! Layer 1 (`ThreadLedger`): Git-style versioned working memory scoped strictly to a single thread.
//!
//! Strictly lives in `L1 execution/` — may depend on `L0 infra` (`SmallModel`, `sandbox`) and
//! `legato-db` / `legato-protocol`, NEVER on `L2 services`.

use std::collections::HashSet;
use std::path::Path;
use std::time::UNIX_EPOCH;

use chrono::Utc;
use legato_db::Store;
use legato_protocol::{
    DecisionPacket, LedgerAnchor, LedgerConstraint, LedgerDecision, RunShape, ThreadLedger,
    WorkspaceFingerprint,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::execution::isolation::{git_diff_stat, git_dirty_paths, git_head_sha};
use crate::infra::SmallModel;
use crate::infra::sandbox::is_safe_workspace_rel_path;

const MAX_DECISIONS: usize = 16;
const MAX_CONSTRAINTS: usize = 20;
const MAX_ANCHORS: usize = 16;
const MAX_CHANGES: usize = 16;

/// Fast (<10ms) workspace fingerprint used before each turn to detect external human edits or
/// branch switches (G8).
#[must_use]
pub fn compute_workspace_fingerprint(cwd: &Path) -> WorkspaceFingerprint {
    if !cwd.is_dir() {
        return WorkspaceFingerprint::default();
    }
    let git_head = git_head_sha(cwd);
    let mut dirty_files: Vec<String> = git_dirty_paths(cwd)
        .into_iter()
        .filter(|p| is_safe_workspace_rel_path(Path::new(p)))
        .take(64)
        .collect();
    dirty_files.sort();

    let mut hasher = Sha256::new();
    if let Some(ref h) = git_head {
        hasher.update(h.as_bytes());
    }
    for rel in &dirty_files {
        hasher.update(b"\n");
        hasher.update(rel.as_bytes());
        let full = cwd.join(rel);
        if let Ok(meta) = std::fs::metadata(&full) {
            hasher.update(meta.len().to_le_bytes());
            if let Ok(modified) = meta.modified()
                && let Ok(dur) = modified.duration_since(UNIX_EPOCH)
            {
                hasher.update(dur.as_millis().to_le_bytes());
            }
        }
    }
    let digest = hasher.finalize();
    let mut dirty_hash = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut dirty_hash, "{b:02x}");
    }

    WorkspaceFingerprint {
        git_head,
        dirty_hash,
        dirty_files,
    }
}

/// Compare the previous persisted `ThreadLedger` workspace fingerprint against the current disk
/// fingerprint (G8). Returns a concise markdown summary ONLY when external drift occurred.
#[must_use]
pub fn detect_external_workspace_drift(
    prev: Option<&WorkspaceFingerprint>,
    current: &WorkspaceFingerprint,
    cwd: &Path,
) -> Option<String> {
    let prev = prev?;
    if prev.git_head == current.git_head && prev.dirty_hash == current.dirty_hash {
        return None;
    }

    let mut lines = Vec::new();
    if prev.git_head != current.git_head {
        lines.push(format!(
            "- Git HEAD changed externally: `{}` -> `{}`",
            prev.git_head.as_deref().unwrap_or("none"),
            current.git_head.as_deref().unwrap_or("none"),
        ));
    }

    let prev_set: HashSet<&str> = prev.dirty_files.iter().map(String::as_str).collect();
    let cur_set: HashSet<&str> = current.dirty_files.iter().map(String::as_str).collect();
    let added: Vec<&str> = cur_set.difference(&prev_set).copied().collect();
    let cleaned: Vec<&str> = prev_set.difference(&cur_set).copied().collect();

    if !added.is_empty() {
        lines.push(format!(
            "- Newly modified files on disk: {}",
            added.into_iter().take(8).collect::<Vec<_>>().join(", ")
        ));
    }
    if !cleaned.is_empty() {
        lines.push(format!(
            "- Files committed/reverted externally: {}",
            cleaned.into_iter().take(8).collect::<Vec<_>>().join(", ")
        ));
    }
    if prev.dirty_files == current.dirty_files && prev.dirty_hash != current.dirty_hash {
        lines.push(format!(
            "- Content changed in working tree files: {}",
            current
                .dirty_files
                .iter()
                .take(8)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    let (count, stat) = git_diff_stat(cwd);
    if count > 0 && !stat.is_empty() {
        let clipped: String = stat.chars().take(600).collect();
        lines.push(format!("```text\n{clipped}\n```"));
    }

    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

#[derive(Debug, Deserialize)]
struct SmallModelLedgerDelta {
    #[serde(default)]
    goal_md: Option<String>,
    #[serde(default)]
    new_decisions: Vec<String>,
    #[serde(default)]
    new_constraints: Vec<String>,
    #[serde(default)]
    open_questions: Vec<String>,
}

/// Incrementally advance `ThreadLedger` after a Single/Workflow/Adopted turn.
/// Attempts `SmallModel` structured distillation when configured, with instant deterministic
/// fallback so turns never stall or fail when no SmallModel provider is configured.
#[allow(clippy::too_many_arguments)]
pub async fn advance_thread_ledger(
    store: &Store,
    small_model: Option<&SmallModel>,
    thread_id: &str,
    run_id: &str,
    shape: RunShape,
    prompt: &str,
    output_summary: &str,
    changed_files: &[String],
    cwd: &Path,
) -> Option<ThreadLedger> {
    let tid = thread_id.to_owned();
    let prev = store
        .run_read(move |s| s.get_latest_thread_ledger(&tid))
        .await
        .ok()
        .flatten();

    let cwd_owned = cwd.to_path_buf();
    let fingerprint =
        tokio::task::spawn_blocking(move || compute_workspace_fingerprint(&cwd_owned))
            .await
            .ok();

    let now = Utc::now().timestamp_millis();
    let parent_rev = prev.as_ref().map(|l| l.rev);
    let mut goal_md = prev
        .as_ref()
        .map(|l| l.goal_md.clone())
        .filter(|g| !g.trim().is_empty())
        .unwrap_or_else(|| truncate_one_line(prompt, 160));
    let mut decisions = prev
        .as_ref()
        .map(|l| l.decisions.clone())
        .unwrap_or_default();
    let mut constraints = prev
        .as_ref()
        .map(|l| l.constraints.clone())
        .unwrap_or_default();
    let mut verified_anchors = prev
        .as_ref()
        .map(|l| l.verified_anchors.clone())
        .unwrap_or_default();
    let mut changes_digest = prev
        .as_ref()
        .map(|l| l.changes_digest.clone())
        .unwrap_or_default();
    let mut open_questions = prev
        .as_ref()
        .map(|l| l.open_questions.clone())
        .unwrap_or_default();

    // Try fast SmallModel JSON distillation (strictly bounded input).
    if let Some(sm) = small_model {
        let prompt_clip: String = prompt.chars().take(600).collect();
        let output_clip: String = output_summary.chars().take(1200).collect();
        let files_clip = changed_files.join(", ");
        let sm_input = format!(
            "Current goal: {goal_md}\nUser prompt: {prompt_clip}\nTurn outcome: {output_clip}\nChanged files: {files_clip}"
        );
        let instruction = "Distill this completed turn into compact JSON with optional fields: \
            goal_md (string, updated concise goal if changed), \
            new_decisions (string[], max 2 concrete decisions made), \
            new_constraints (string[], max 2 hard constraints or pitfalls to avoid), \
            open_questions (string[], max 2 unresolved questions). Omit fluff.";
        if let Ok(delta) = sm
            .generate_json::<SmallModelLedgerDelta>(instruction, &sm_input)
            .await
        {
            if let Some(g) = delta
                .goal_md
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            {
                goal_md = truncate_one_line(&g, 180);
            }
            for d in delta.new_decisions.into_iter().take(2) {
                push_unique_decision(&mut decisions, &d, run_id, now);
            }
            for c in delta.new_constraints.into_iter().take(2) {
                push_unique_constraint(&mut constraints, &c, false, run_id, now);
            }
            if !delta.open_questions.is_empty() {
                open_questions = delta
                    .open_questions
                    .into_iter()
                    .map(|q| truncate_one_line(&q, 140))
                    .filter(|q| !q.is_empty())
                    .take(5)
                    .collect();
            }
        }
    }

    // Deterministic extraction of file:line anchors and concise turn decision if SmallModel was unavailable.
    for anchor in extract_file_line_anchors(output_summary, cwd) {
        if !verified_anchors
            .iter()
            .any(|a| a.path == anchor.path && a.line == anchor.line)
        {
            verified_anchors.push(anchor);
        }
    }
    if decisions.len() == prev.as_ref().map_or(0, |l| l.decisions.len())
        && !output_summary.trim().is_empty()
    {
        let fallback_line = first_meaningful_sentence(output_summary, 160);
        if !fallback_line.is_empty() {
            push_unique_decision(&mut decisions, &fallback_line, run_id, now);
        }
    }
    for f in changed_files {
        if !changes_digest.contains(f) {
            changes_digest.push(f.clone());
        }
    }

    trim_tail(&mut decisions, MAX_DECISIONS);
    trim_tail(&mut constraints, MAX_CONSTRAINTS);
    trim_tail(&mut verified_anchors, MAX_ANCHORS);
    trim_tail(&mut changes_digest, MAX_CHANGES);

    let next_ledger = ThreadLedger {
        thread_id: thread_id.to_owned(),
        rev: 0,
        parent_rev,
        source_run_id: Some(run_id.to_owned()),
        source_shape: Some(shape),
        goal_md,
        // commit_thread_turn inherits the latest criteria and blocker under the writer lock.
        acceptance_criteria: Vec::new(),
        blocked_reason: None,
        decisions,
        constraints,
        verified_anchors,
        changes_digest,
        open_questions,
        workspace_fingerprint: fingerprint,
        created_at: now,
    };

    store
        .run_write(move |s| s.commit_thread_turn(next_ledger))
        .await
        .ok()
}

/// Non-blocking post-commit enrichment of an existing `ThreadLedger` revision using `SmallModel`.
/// Never creates a duplicate revision and never overwrites a newer revision if Turn N+1 has already committed.
#[allow(clippy::too_many_arguments)]
pub async fn enrich_thread_ledger_in_place(
    store: &Store,
    small_model: &SmallModel,
    thread_id: &str,
    expected_rev: i64,
    run_id: &str,
    prompt: &str,
    output_summary: &str,
    changed_files: &[String],
) -> Option<ThreadLedger> {
    let tid = thread_id.to_owned();
    let current = store
        .run_read(move |s| s.get_latest_thread_ledger(&tid))
        .await
        .ok()
        .flatten()?;
    if current.rev != expected_rev || current.source_run_id.as_deref() != Some(run_id) {
        return None;
    }

    let prompt_clip: String = prompt.chars().take(600).collect();
    let output_clip: String = output_summary.chars().take(1200).collect();
    let files_clip = changed_files.join(", ");
    let sm_input = format!(
        "Current goal: {}\nUser prompt: {prompt_clip}\nTurn outcome: {output_clip}\nChanged files: {files_clip}",
        current.goal_md
    );
    let instruction = "Distill this completed turn into compact JSON with optional fields: \
        goal_md (string, updated concise goal if changed), \
        new_decisions (string[], max 2 concrete decisions made), \
        new_constraints (string[], max 2 hard constraints or pitfalls to avoid), \
        open_questions (string[], max 2 unresolved questions). Omit fluff.";
    let delta = small_model
        .generate_json::<SmallModelLedgerDelta>(instruction, &sm_input)
        .await
        .ok()?;

    // The writer compares the entire original revision before applying enrichment.
    let mut latest = current.clone();

    let now = Utc::now().timestamp_millis();
    let mut changed = false;
    if let Some(g) = delta
        .goal_md
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        let next_goal = truncate_one_line(&g, 180);
        if next_goal != latest.goal_md {
            latest.goal_md = next_goal;
            changed = true;
        }
    }
    for d in delta.new_decisions.into_iter().take(2) {
        let before = latest.decisions.len();
        push_unique_decision(&mut latest.decisions, &d, run_id, now);
        if latest.decisions.len() != before {
            changed = true;
        }
    }
    for c in delta.new_constraints.into_iter().take(2) {
        let before = latest.constraints.len();
        push_unique_constraint(&mut latest.constraints, &c, false, run_id, now);
        if latest.constraints.len() != before {
            changed = true;
        }
    }
    if !delta.open_questions.is_empty() {
        let next_qs: Vec<String> = delta
            .open_questions
            .into_iter()
            .map(|q| truncate_one_line(&q, 140))
            .filter(|q| !q.is_empty())
            .take(5)
            .collect();
        if !next_qs.is_empty() && next_qs != latest.open_questions {
            latest.open_questions = next_qs;
            changed = true;
        }
    }
    if !changed {
        return None;
    }

    trim_tail(&mut latest.decisions, MAX_DECISIONS);
    trim_tail(&mut latest.constraints, MAX_CONSTRAINTS);
    store
        .run_write(move |s| s.enrich_thread_turn(&current, &latest))
        .await
        .ok()
}

/// Commit a Discuss room's structured `DecisionPacket` cleanly into `ThreadLedger` (G3):
/// preserves ONLY consensus decisions, rejected pitfalls (negative constraints), verified anchors,
/// and open trade-offs — zero conversational chatter.
pub async fn commit_decision_packet_to_ledger(
    store: &Store,
    thread_id: &str,
    run_id: &str,
    packet: &DecisionPacket,
    cwd: &Path,
) -> Option<ThreadLedger> {
    let tid = thread_id.to_owned();
    let prev = store
        .run_read(move |s| s.get_latest_thread_ledger(&tid))
        .await
        .ok()
        .flatten();
    let cwd_owned = cwd.to_path_buf();
    let fingerprint =
        tokio::task::spawn_blocking(move || compute_workspace_fingerprint(&cwd_owned))
            .await
            .ok();

    let now = Utc::now().timestamp_millis();
    let parent_rev = prev.as_ref().map(|l| l.rev);
    let goal_md = prev
        .as_ref()
        .map(|l| l.goal_md.clone())
        .filter(|g| !g.trim().is_empty())
        .unwrap_or_else(|| truncate_one_line(&packet.summary_md, 160));
    let mut decisions = prev
        .as_ref()
        .map(|l| l.decisions.clone())
        .unwrap_or_default();
    let mut constraints = prev
        .as_ref()
        .map(|l| l.constraints.clone())
        .unwrap_or_default();
    let mut verified_anchors = prev
        .as_ref()
        .map(|l| l.verified_anchors.clone())
        .unwrap_or_default();
    let changes_digest = prev
        .as_ref()
        .map(|l| l.changes_digest.clone())
        .unwrap_or_default();

    for c in &packet.consensus {
        push_unique_decision(&mut decisions, c, run_id, now);
    }
    for pitfall in &packet.rejected_pitfalls {
        push_unique_constraint(&mut constraints, pitfall, true, run_id, now);
    }
    for raw_ref in &packet.evidence_anchors {
        if let Some(anchor) = parse_single_anchor(raw_ref)
            && !verified_anchors
                .iter()
                .any(|a| a.path == anchor.path && a.line == anchor.line)
        {
            verified_anchors.push(anchor);
        }
    }
    let open_questions: Vec<String> = packet
        .open_tradeoffs
        .iter()
        .filter(|t| t.chosen_option_id.is_none())
        .map(|t| t.question.clone())
        .collect();

    trim_tail(&mut decisions, MAX_DECISIONS);
    trim_tail(&mut constraints, MAX_CONSTRAINTS);
    trim_tail(&mut verified_anchors, MAX_ANCHORS);

    let next_ledger = ThreadLedger {
        thread_id: thread_id.to_owned(),
        rev: 0,
        parent_rev,
        source_run_id: Some(run_id.to_owned()),
        source_shape: Some(RunShape::Discuss),
        goal_md,
        // commit_thread_turn inherits the latest criteria and blocker under the writer lock.
        acceptance_criteria: Vec::new(),
        blocked_reason: None,
        decisions,
        constraints,
        verified_anchors,
        changes_digest,
        open_questions,
        workspace_fingerprint: fingerprint,
        created_at: now,
    };

    store
        .run_write(move |s| s.commit_thread_turn(next_ledger))
        .await
        .ok()
}

/// Commit an adopted or fused Compare outcome to `ThreadLedger` (Fast-Forward / Verified Merge;
/// discarded candidates are GC'd and NEVER enter the ledger).
pub async fn commit_compare_outcome_to_ledger(
    store: &Store,
    thread_id: &str,
    run_id: &str,
    decision_line: &str,
    changed_files: &[String],
    cwd: &Path,
) -> Option<ThreadLedger> {
    let tid = thread_id.to_owned();
    let prev = store
        .run_read(move |s| s.get_latest_thread_ledger(&tid))
        .await
        .ok()
        .flatten();
    let cwd_owned = cwd.to_path_buf();
    let fingerprint =
        tokio::task::spawn_blocking(move || compute_workspace_fingerprint(&cwd_owned))
            .await
            .ok();

    let now = Utc::now().timestamp_millis();
    let parent_rev = prev.as_ref().map(|l| l.rev);
    let goal_md = prev
        .as_ref()
        .map(|l| l.goal_md.clone())
        .filter(|g| !g.trim().is_empty())
        .unwrap_or_else(|| truncate_one_line(decision_line, 160));
    let mut decisions = prev
        .as_ref()
        .map(|l| l.decisions.clone())
        .unwrap_or_default();
    let constraints = prev
        .as_ref()
        .map(|l| l.constraints.clone())
        .unwrap_or_default();
    let verified_anchors = prev
        .as_ref()
        .map(|l| l.verified_anchors.clone())
        .unwrap_or_default();
    let mut changes_digest = prev
        .as_ref()
        .map(|l| l.changes_digest.clone())
        .unwrap_or_default();
    let open_questions = prev
        .as_ref()
        .map(|l| l.open_questions.clone())
        .unwrap_or_default();

    push_unique_decision(&mut decisions, decision_line, run_id, now);
    for f in changed_files {
        if !changes_digest.contains(f) {
            changes_digest.push(f.clone());
        }
    }
    trim_tail(&mut decisions, MAX_DECISIONS);
    trim_tail(&mut changes_digest, MAX_CHANGES);

    let next_ledger = ThreadLedger {
        thread_id: thread_id.to_owned(),
        rev: 0,
        parent_rev,
        source_run_id: Some(run_id.to_owned()),
        source_shape: Some(RunShape::Compare),
        goal_md,
        // commit_thread_turn inherits the latest criteria and blocker under the writer lock.
        acceptance_criteria: Vec::new(),
        blocked_reason: None,
        decisions,
        constraints,
        verified_anchors,
        changes_digest,
        open_questions,
        workspace_fingerprint: fingerprint,
        created_at: now,
    };

    store
        .run_write(move |s| s.commit_thread_turn(next_ledger))
        .await
        .ok()
}

/// Append a concise negative lesson constraint when discarding a Compare round or rolling back
/// code-only (`CodeOnlyKeepMemory` in D13).
pub async fn append_negative_lesson_to_ledger(
    store: &Store,
    thread_id: &str,
    run_id: &str,
    lesson: &str,
    cwd: &Path,
) -> Option<ThreadLedger> {
    let tid = thread_id.to_owned();
    let prev = store
        .run_read(move |s| s.get_latest_thread_ledger(&tid))
        .await
        .ok()
        .flatten();
    let cwd_owned = cwd.to_path_buf();
    let fingerprint =
        tokio::task::spawn_blocking(move || compute_workspace_fingerprint(&cwd_owned))
            .await
            .ok();

    let now = Utc::now().timestamp_millis();
    let parent_rev = prev.as_ref().map(|l| l.rev);
    let goal_md = prev.as_ref().map(|l| l.goal_md.clone()).unwrap_or_default();
    let decisions = prev
        .as_ref()
        .map(|l| l.decisions.clone())
        .unwrap_or_default();
    let mut constraints = prev
        .as_ref()
        .map(|l| l.constraints.clone())
        .unwrap_or_default();
    let verified_anchors = prev
        .as_ref()
        .map(|l| l.verified_anchors.clone())
        .unwrap_or_default();
    let changes_digest = prev
        .as_ref()
        .map(|l| l.changes_digest.clone())
        .unwrap_or_default();
    let open_questions = prev
        .as_ref()
        .map(|l| l.open_questions.clone())
        .unwrap_or_default();

    push_unique_constraint(&mut constraints, lesson, true, run_id, now);
    trim_tail(&mut constraints, MAX_CONSTRAINTS);

    let next_ledger = ThreadLedger {
        thread_id: thread_id.to_owned(),
        rev: 0,
        parent_rev,
        source_run_id: Some(run_id.to_owned()),
        source_shape: None,
        goal_md,
        // commit_thread_turn inherits the latest criteria and blocker under the writer lock.
        acceptance_criteria: Vec::new(),
        blocked_reason: None,
        decisions,
        constraints,
        verified_anchors,
        changes_digest,
        open_questions,
        workspace_fingerprint: fingerprint,
        created_at: now,
    };

    store
        .run_write(move |s| s.commit_thread_turn(next_ledger))
        .await
        .ok()
}

/// Format the current `ThreadLedger` as compact structured markdown for Cross-Agent Handoff (`A -> B`).
#[must_use]
pub fn format_ledger_markdown(ledger: &ThreadLedger) -> String {
    let mut out = format!("## Thread Ledger (rev {})\n", ledger.rev);
    if !ledger.goal_md.trim().is_empty() {
        out.push_str(&format!("- **Goal**: {}\n", ledger.goal_md.trim()));
    }
    if !ledger.acceptance_criteria.is_empty() {
        out.push_str("- **Acceptance Criteria**:\n");
        for criterion in &ledger.acceptance_criteria {
            out.push_str(&format!("  - {criterion}\n"));
        }
    }
    if let Some(reason) = &ledger.blocked_reason {
        out.push_str(&format!("- **Blocked**: {reason}\n"));
    }
    if !ledger.decisions.is_empty() {
        out.push_str("- **Decisions**:\n");
        for d in ledger.decisions.iter().rev().take(6).rev() {
            out.push_str(&format!("  - {}\n", d.title));
        }
    }
    if !ledger.constraints.is_empty() {
        out.push_str("- **Constraints & Avoided Pitfalls**:\n");
        for c in ledger.constraints.iter().rev().take(8).rev() {
            let prefix = if c.negative_lesson { "[Avoid] " } else { "" };
            out.push_str(&format!("  - {prefix}{}\n", c.rule));
        }
    }
    if !ledger.verified_anchors.is_empty() {
        out.push_str("- **Verified Code Anchors**: ");
        let formatted: Vec<String> = ledger
            .verified_anchors
            .iter()
            .take(8)
            .map(|a| match a.line {
                Some(ln) => format!("`{}:{ln}`", a.path),
                None => format!("`{}`", a.path),
            })
            .collect();
        out.push_str(&formatted.join(", "));
        out.push('\n');
    }
    if !ledger.changes_digest.is_empty() {
        out.push_str(&format!(
            "- **Recent Changes**: {}\n",
            ledger
                .changes_digest
                .iter()
                .rev()
                .take(8)
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !ledger.open_questions.is_empty() {
        out.push_str("- **Open Questions**:\n");
        for q in &ledger.open_questions {
            out.push_str(&format!("  - {q}\n"));
        }
    }
    out.push('\n');
    out
}

/// Format compact `Away-Delta` for `A -> B -> A` HotResume when `binding_ledger_rev < current.rev`.
/// Only includes decisions, constraints, anchors, and changes introduced while agent A was away.
#[must_use]
pub fn format_away_delta_markdown(
    store: &Store,
    thread_id: &str,
    from_rev: i64,
    current: &ThreadLedger,
) -> Option<String> {
    if current.rev <= from_rev {
        return None;
    }
    let prev = if from_rev > 0 {
        store
            .get_thread_ledger_at_rev(thread_id, from_rev)
            .ok()
            .flatten()
    } else {
        None
    };

    let prev_decisions: HashSet<&str> = prev
        .as_ref()
        .map(|l| l.decisions.iter().map(|d| d.title.as_str()).collect())
        .unwrap_or_default();
    let prev_constraints: HashSet<&str> = prev
        .as_ref()
        .map(|l| l.constraints.iter().map(|c| c.rule.as_str()).collect())
        .unwrap_or_default();
    let prev_changes: HashSet<&str> = prev
        .as_ref()
        .map(|l| l.changes_digest.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let prev_anchors: HashSet<(&str, Option<u32>)> = prev
        .as_ref()
        .map(|l| {
            l.verified_anchors
                .iter()
                .map(|a| (a.path.as_str(), a.line))
                .collect()
        })
        .unwrap_or_default();
    let prev_questions: HashSet<&str> = prev
        .as_ref()
        .map(|l| l.open_questions.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let goal_changed = !current.goal_md.trim().is_empty()
        && prev
            .as_ref()
            .is_none_or(|p| p.goal_md.trim() != current.goal_md.trim());

    let new_decisions: Vec<&LedgerDecision> = current
        .decisions
        .iter()
        .filter(|d| !prev_decisions.contains(d.title.as_str()))
        .collect();
    let new_constraints: Vec<&LedgerConstraint> = current
        .constraints
        .iter()
        .filter(|c| !prev_constraints.contains(c.rule.as_str()))
        .collect();
    let new_changes: Vec<&String> = current
        .changes_digest
        .iter()
        .filter(|c| !prev_changes.contains(c.as_str()))
        .collect();
    let new_anchors: Vec<&LedgerAnchor> = current
        .verified_anchors
        .iter()
        .filter(|a| !prev_anchors.contains(&(a.path.as_str(), a.line)))
        .collect();
    let new_questions: Vec<&String> = current
        .open_questions
        .iter()
        .filter(|q| !prev_questions.contains(q.as_str()))
        .collect();

    let criteria_changed = prev
        .as_ref()
        .map(|p| p.acceptance_criteria.as_slice())
        .unwrap_or_default()
        != current.acceptance_criteria;
    let blocker_changed =
        prev.as_ref().and_then(|p| p.blocked_reason.as_ref()) != current.blocked_reason.as_ref();
    if !goal_changed
        && !criteria_changed
        && !blocker_changed
        && new_decisions.is_empty()
        && new_constraints.is_empty()
        && new_changes.is_empty()
        && new_anchors.is_empty()
        && new_questions.is_empty()
    {
        return None;
    }

    let mut out = format!(
        "# Away-Delta (Changes While You Were Away: ledger rev {} -> {})\n",
        from_rev, current.rev
    );
    if goal_changed {
        out.push_str(&format!("## Updated Goal\n- {}\n", current.goal_md.trim()));
    }
    if criteria_changed {
        out.push_str("## Updated Acceptance Criteria\n");
        if current.acceptance_criteria.is_empty() {
            out.push_str("- Criteria cleared\n");
        }
        for criterion in &current.acceptance_criteria {
            out.push_str(&format!("- {criterion}\n"));
        }
    }
    if blocker_changed {
        let reason = current
            .blocked_reason
            .as_deref()
            .unwrap_or("Blocker cleared");
        out.push_str(&format!("## Blocking Status\n- {reason}\n"));
    }
    if !new_decisions.is_empty() {
        out.push_str("## New Decisions\n");
        for d in new_decisions.iter().take(6) {
            out.push_str(&format!("- {}\n", d.title));
        }
    }
    if !new_constraints.is_empty() {
        out.push_str("## New Constraints / Pitfalls to Avoid\n");
        for c in new_constraints.iter().take(6) {
            let tag = if c.negative_lesson { "[Avoid] " } else { "" };
            out.push_str(&format!("- {tag}{}\n", c.rule));
        }
    }
    if !new_anchors.is_empty() {
        out.push_str("## New Verified Code Anchors\n");
        for a in new_anchors.iter().take(8) {
            match a.line {
                Some(ln) => out.push_str(&format!("- `{}:{ln}`\n", a.path)),
                None => out.push_str(&format!("- `{}`\n", a.path)),
            }
        }
    }
    if !new_changes.is_empty() {
        out.push_str("## Files Modified While You Were Away\n");
        for ch in new_changes.iter().take(8) {
            out.push_str(&format!("- {ch}\n"));
        }
    }
    if !new_questions.is_empty() {
        out.push_str("## Open Questions\n");
        for q in new_questions.iter().take(5) {
            out.push_str(&format!("- {q}\n"));
        }
    }
    out.push('\n');
    Some(out)
}

fn push_unique_decision(list: &mut Vec<LedgerDecision>, text: &str, run_id: &str, now: i64) {
    let clean = truncate_one_line(text, 180);
    if clean.is_empty() {
        return;
    }
    let lower = clean.to_lowercase();
    if list.iter().any(|d| d.title.to_lowercase() == lower) {
        return;
    }
    list.push(LedgerDecision {
        id: format!("dec_{}_{}", now, list.len()),
        title: clean,
        rationale: String::new(),
        source_run_id: Some(run_id.to_owned()),
        created_at: now,
    });
}

fn push_unique_constraint(
    list: &mut Vec<LedgerConstraint>,
    text: &str,
    negative_lesson: bool,
    run_id: &str,
    now: i64,
) {
    let clean = truncate_one_line(text, 180);
    if clean.is_empty() {
        return;
    }
    let lower = clean.to_lowercase();
    if list.iter().any(|c| c.rule.to_lowercase() == lower) {
        return;
    }
    list.push(LedgerConstraint {
        id: format!("con_{}_{}", now, list.len()),
        rule: clean,
        negative_lesson,
        source_run_id: Some(run_id.to_owned()),
        created_at: now,
    });
}

fn trim_tail<T>(vec: &mut Vec<T>, max_len: usize) {
    if vec.len() > max_len {
        let drain_count = vec.len() - max_len;
        vec.drain(0..drain_count);
    }
}

fn truncate_one_line(raw: &str, max_chars: usize) -> String {
    let single = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let clipped: String = single.chars().take(max_chars).collect();
    clipped.trim().to_owned()
}

fn first_meaningful_sentence(raw: &str, max_chars: usize) -> String {
    for line in raw.lines() {
        let trimmed = line
            .trim()
            .trim_start_matches('#')
            .trim_start_matches('-')
            .trim();
        if trimmed.chars().count() >= 8 && !trimmed.starts_with("```") {
            return truncate_one_line(trimmed, max_chars);
        }
    }
    truncate_one_line(raw, max_chars)
}

/// Extract verified `path:line` code anchors that actually exist inside `cwd`.
#[must_use]
pub fn extract_file_line_anchors(text: &str, cwd: &Path) -> Vec<LedgerAnchor> {
    let mut anchors = Vec::new();
    for raw_token in text.split_whitespace() {
        let token = raw_token.trim_matches(|c: char| {
            matches!(
                c,
                '`' | '\'' | '"' | '(' | ')' | '[' | ']' | ',' | ';' | '.'
            )
        });
        if let Some(anchor) = parse_single_anchor(token) {
            let rel = Path::new(&anchor.path);
            if is_safe_workspace_rel_path(rel) && cwd.join(rel).is_file() {
                if !anchors
                    .iter()
                    .any(|a: &LedgerAnchor| a.path == anchor.path && a.line == anchor.line)
                {
                    anchors.push(anchor);
                }
                if anchors.len() >= 8 {
                    break;
                }
            }
        }
    }
    anchors
}

fn parse_single_anchor(token: &str) -> Option<LedgerAnchor> {
    let (path_part, line_part) = token.rsplit_once(':')?;
    if !path_part.contains('.') || path_part.starts_with("http") {
        return None;
    }
    let line_num = line_part
        .split(['-', '#'])
        .next()
        .and_then(|s| s.parse::<u32>().ok())?;
    if line_num == 0 {
        return None;
    }
    Some(LedgerAnchor {
        path: path_part.to_owned(),
        line: Some(line_num),
        symbol: None,
        note: String::new(),
    })
}
