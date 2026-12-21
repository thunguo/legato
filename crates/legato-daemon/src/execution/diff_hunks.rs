use std::collections::HashSet;

use legato_protocol::{DiffFile, DiffHunk, PatchFileSummary};

/// Parse a standard unified diff into structured `DiffFile` + `DiffHunk` records
/// with deterministic `hunk_id`s (`<file_path>#<hunk_index>`).
#[must_use]
pub fn parse_unified_diff(diff_text: &str) -> Vec<DiffFile> {
    let sections = split_file_sections(diff_text);
    let mut files = Vec::with_capacity(sections.len());

    for sec in sections {
        let mut hunks = Vec::new();
        let mut total_add = 0u32;
        let mut total_del = 0u32;
        let mut current_hunk: Option<DiffHunk> = None;

        for line in &sec.body_lines {
            if line.starts_with("@@ ") {
                if let Some(finished) = current_hunk.take() {
                    total_add += finished.additions;
                    total_del += finished.deletions;
                    hunks.push(finished);
                }
                let (old_start, old_lines, new_start, new_lines) = parse_hunk_header(line);
                let hunk_id = format!("{}#{}", sec.path, hunks.len());
                current_hunk = Some(DiffHunk {
                    hunk_id,
                    file_path: sec.path.clone(),
                    header: (*line).to_owned(),
                    old_start,
                    old_lines,
                    new_start,
                    new_lines,
                    additions: 0,
                    deletions: 0,
                    lines: Vec::new(),
                });
            } else if let Some(hunk) = current_hunk.as_mut() {
                if line.starts_with('+') && !line.starts_with("+++") {
                    hunk.additions += 1;
                } else if line.starts_with('-') && !line.starts_with("---") {
                    hunk.deletions += 1;
                }
                hunk.lines.push((*line).to_owned());
            }
        }

        if let Some(finished) = current_hunk.take() {
            total_add += finished.additions;
            total_del += finished.deletions;
            hunks.push(finished);
        }

        files.push(DiffFile {
            path: sec.path,
            status: sec.status,
            additions: total_add,
            deletions: total_del,
            hunks,
        });
    }

    files
}

/// Filter a unified diff to keep ONLY hunks whose `hunk_id` is in `selected_hunk_ids`.
/// Produces a valid unified patch suitable for `git apply`.
#[must_use]
pub fn filter_unified_diff_by_hunks(diff_text: &str, selected_hunk_ids: &[String]) -> String {
    let wanted: HashSet<&str> = selected_hunk_ids.iter().map(String::as_str).collect();
    if wanted.is_empty() {
        return String::new();
    }

    let sections = split_file_sections(diff_text);
    let mut out = String::new();

    for sec in sections {
        let mut kept_hunk_blocks: Vec<String> = Vec::new();
        let mut hunk_index = 0usize;
        let mut skipped_delta: i64 = 0;
        let mut current_block: Option<(String, bool, u32, u32)> = None;

        for line in &sec.body_lines {
            if line.starts_with("@@ ") {
                if let Some((block, keep, old_lines, new_lines)) = current_block.take() {
                    if keep {
                        kept_hunk_blocks.push(block);
                    } else {
                        skipped_delta += i64::from(new_lines) - i64::from(old_lines);
                    }
                }
                let id = format!("{}#{hunk_index}", sec.path);
                hunk_index += 1;
                let keep = wanted.contains(id.as_str());
                let (old_start, old_lines, new_start, new_lines) = parse_hunk_header(line);
                let mut block = String::new();
                if keep && skipped_delta != 0 {
                    let min_new = if new_lines == 0 { 0i64 } else { 1i64 };
                    let adjusted_new = (i64::from(new_start) - skipped_delta).max(min_new);
                    let trailing = line
                        .find(" @@")
                        .map(|idx| &line[idx + 3..])
                        .unwrap_or("");
                    block.push_str(&format!(
                        "@@ -{old_start},{old_lines} +{adjusted_new},{new_lines} @@{trailing}\n"
                    ));
                } else {
                    block.push_str(line);
                    block.push('\n');
                }
                current_block = Some((block, keep, old_lines, new_lines));
            } else if let Some((block, _, _, _)) = current_block.as_mut() {
                block.push_str(line);
                block.push('\n');
            }
        }

        if let Some((block, keep, _, _)) = current_block.take()
            && keep
        {
            kept_hunk_blocks.push(block);
        }

        if !kept_hunk_blocks.is_empty() {
            for hdr in &sec.header_lines {
                out.push_str(hdr);
                out.push('\n');
            }
            for block in kept_hunk_blocks {
                out.push_str(&block);
            }
        }
    }

    out
}

/// Extract the exact raw unified diff section + file summary for one `target_path`
/// from a candidate patch (used by `FuseStrategy::MixByFile`).
#[must_use]
pub fn extract_file_diff_section(
    diff_text: &str,
    target_path: &str,
) -> Option<(String, PatchFileSummary)> {
    let sections = split_file_sections(diff_text);
    let sec = sections.into_iter().find(|s| s.path == target_path)?;

    let mut raw = String::new();
    for hdr in &sec.header_lines {
        raw.push_str(hdr);
        raw.push('\n');
    }
    let mut additions = 0u32;
    let mut deletions = 0u32;
    for line in &sec.body_lines {
        if line.starts_with('+') && !line.starts_with("+++") {
            additions += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            deletions += 1;
        }
        raw.push_str(line);
        raw.push('\n');
    }

    Some((
        raw,
        PatchFileSummary {
            path: sec.path,
            additions,
            deletions,
            status: sec.status,
        },
    ))
}

#[derive(Debug)]
struct FileSection<'a> {
    path: String,
    status: String,
    header_lines: Vec<&'a str>,
    body_lines: Vec<&'a str>,
}

/// Split strictly on `'\n'` (preserving any trailing `'\r'` on CRLF patch body lines so
/// `filter_unified_diff_by_hunks` and `extract_file_diff_section` remain byte-exact for `git apply`).
fn split_lf_preserving_cr(text: &str) -> impl Iterator<Item = &str> {
    let trimmed = text.strip_suffix('\n').unwrap_or(text);
    let is_empty = text.is_empty();
    trimmed.split('\n').filter(move |_| !is_empty)
}

fn split_file_sections(diff_text: &str) -> Vec<FileSection<'_>> {
    let mut sections: Vec<FileSection<'_>> = Vec::new();
    let mut current_headers: Vec<&str> = Vec::new();
    let mut current_body: Vec<&str> = Vec::new();
    let mut in_body = false;

    for line in split_lf_preserving_cr(diff_text) {
        if line.starts_with("diff --git ")
            || (line.starts_with("--- ") && current_headers.is_empty())
        {
            flush_section(&mut sections, &mut current_headers, &mut current_body);
            current_headers.push(line);
            in_body = false;
        } else if line.starts_with("@@ ") {
            in_body = true;
            current_body.push(line);
        } else if in_body {
            current_body.push(line);
        } else {
            current_headers.push(line);
        }
    }
    flush_section(&mut sections, &mut current_headers, &mut current_body);

    sections
}

fn flush_section<'a>(
    sections: &mut Vec<FileSection<'a>>,
    headers: &mut Vec<&'a str>,
    body: &mut Vec<&'a str>,
) {
    if headers.is_empty() && body.is_empty() {
        return;
    }
    let (path, status) = infer_path_and_status(headers);
    if !path.is_empty() {
        sections.push(FileSection {
            path,
            status,
            header_lines: std::mem::take(headers),
            body_lines: std::mem::take(body),
        });
    } else {
        headers.clear();
        body.clear();
    }
}

fn infer_path_and_status(headers: &[&str]) -> (String, String) {
    let mut old_path = None;
    let mut new_path = None;
    let mut git_path = None;

    for &line in headers {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let mut parts = rest.split_whitespace();
            let _a = parts.next();
            if let Some(b) = parts.next() {
                git_path = Some(b.trim_start_matches("b/").to_owned());
            }
        } else if let Some(rest) = line.strip_prefix("--- ") {
            old_path = Some(rest.trim());
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            new_path = Some(rest.trim());
        }
    }

    let status = match (old_path, new_path) {
        (Some("/dev/null"), _) => "added",
        (_, Some("/dev/null")) => "deleted",
        _ => "modified",
    }
    .to_owned();

    // Prefer `+++ b/...` and `--- a/...` over `diff --git` whitespace splitting so
    // filenames containing spaces (e.g. `docs/My Notes.md`) are preserved intact.
    let strip_diff_prefix = |raw: &str, prefix: &str| -> String {
        let trimmed = raw.trim_matches('"');
        trimmed.strip_prefix(prefix).unwrap_or(trimmed).to_owned()
    };
    let path = new_path
        .filter(|&p| p != "/dev/null")
        .map(|p| strip_diff_prefix(p, "b/"))
        .or_else(|| {
            old_path
                .filter(|&p| p != "/dev/null")
                .map(|p| strip_diff_prefix(p, "a/"))
        })
        .or(git_path)
        .unwrap_or_default();

    (path, status)
}

fn parse_hunk_header(header: &str) -> (u32, u32, u32, u32) {
    // Format: `@@ -old_start,old_lines +new_start,new_lines @@`
    let mut old_start = 1u32;
    let mut old_lines = 1u32;
    let mut new_start = 1u32;
    let mut new_lines = 1u32;

    for token in header.split_whitespace() {
        if let Some(rest) = token.strip_prefix('-') {
            let (s, c) = parse_range(rest);
            old_start = s;
            old_lines = c;
        } else if let Some(rest) = token.strip_prefix('+') {
            let (s, c) = parse_range(rest);
            new_start = s;
            new_lines = c;
        }
    }
    (old_start, old_lines, new_start, new_lines)
}

fn parse_range(raw: &str) -> (u32, u32) {
    if let Some((a, b)) = raw.split_once(',') {
        (a.parse().unwrap_or(1), b.parse().unwrap_or(1))
    } else {
        (raw.parse().unwrap_or(1), 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_DIFF: &str = "\
diff --git a/src/a.rs b/src/a.rs
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,3 +1,3 @@
 fn one() {
-    println!(\"old1\");
+    println!(\"new1\");
 }
@@ -10,3 +10,3 @@
 fn two() {
-    println!(\"old2\");
+    println!(\"new2\");
 }
diff --git a/src/b.rs b/src/b.rs
--- /dev/null
+++ b/src/b.rs
@@ -0,0 +1,2 @@
+pub fn added() -> bool { true }
+// end
";

    #[test]
    fn parses_hunks_filters_selectively_and_extracts_file_section() -> Result<(), &'static str> {
        let files = parse_unified_diff(SAMPLE_DIFF);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].path, "src/a.rs");
        assert_eq!(files[0].hunks.len(), 2);
        assert_eq!(files[0].hunks[0].hunk_id, "src/a.rs#0");
        assert_eq!(files[0].hunks[1].hunk_id, "src/a.rs#1");
        assert_eq!(files[1].status, "added");
        assert_eq!(files[1].additions, 2);

        // Keep ONLY hunk #1 of src/a.rs
        let filtered = filter_unified_diff_by_hunks(SAMPLE_DIFF, &["src/a.rs#1".to_owned()]);
        assert!(filtered.contains("println!(\"new2\")"));
        assert!(!filtered.contains("println!(\"new1\")"));
        assert!(!filtered.contains("src/b.rs"));

        // Extract src/b.rs for MixByFile fusion
        let (sec_diff, summary) =
            extract_file_diff_section(SAMPLE_DIFF, "src/b.rs").ok_or("missing src/b.rs section")?;
        assert_eq!(summary.path, "src/b.rs");
        assert_eq!(summary.additions, 2);
        assert!(sec_diff.contains("pub fn added()"));
        Ok(())
    }
}
