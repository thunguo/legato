use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use legato_protocol::{CapabilitySyncState, SkillDetectedNativeEntry};

use crate::skill_hub::store::{SkillRecord, inspect_skill_dir};

fn resolve_home(override_home: Option<&Path>) -> Option<PathBuf> {
    if let Some(h) = override_home {
        return Some(h.to_path_buf());
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// Global Skill root directories for all 7 Harnesses (+ shared `~/.agents/skills` standard).
fn global_skill_roots(home: &Path) -> Vec<(&'static str, PathBuf)> {
    vec![
        ("claude", home.join(".claude").join("skills")),
        ("codex", home.join(".codex").join("skills")),
        ("agents", home.join(".agents").join("skills")),
        ("agy", home.join(".gemini").join("config").join("skills")),
        (
            "agy",
            home.join(".gemini").join("antigravity-cli").join("skills"),
        ),
        ("kimi", home.join(".kimi-code").join("skills")),
        ("kimi", home.join(".kimi").join("skills")),
        ("opencode", home.join(".config").join("opencode").join("skills")),
        ("pi", home.join(".pi").join("agent").join("skills")),
        ("dsh", home.join(".dsh").join("skills")),
    ]
}

/// Project-level Skill root directories inside a workspace root.
fn project_skill_roots(ws: &Path) -> Vec<(&'static str, PathBuf)> {
    vec![
        ("claude", ws.join(".claude").join("skills")),
        ("codex", ws.join(".codex").join("skills")),
        ("agents", ws.join(".agents").join("skills")),
        ("agy", ws.join(".gemini").join("skills")),
        ("kimi", ws.join(".kimi-code").join("skills")),
        ("kimi", ws.join(".kimi").join("skills")),
        ("opencode", ws.join(".opencode").join("skills")),
        ("pi", ws.join(".pi").join("skills")),
        ("dsh", ws.join(".dsh").join("skills")),
        ("project", ws.join("skills")),
    ]
}

/// Read-only scan of all 7 Harnesses' global Skill dirs and optional project Skill dirs.
/// Never writes or modifies any external file.
pub fn scan_native_skills(
    legato_records: &[SkillRecord],
    workspace_root: Option<&Path>,
    user_home_override: Option<&Path>,
) -> Vec<SkillDetectedNativeEntry> {
    let mut found: Vec<SkillDetectedNativeEntry> = Vec::new();
    let mut seen_keys: HashSet<(String, String)> = HashSet::new();

    if let Some(home) = resolve_home(user_home_override) {
        for (harness_id, root) in global_skill_roots(&home) {
            scan_skill_root_dir(
                &root,
                harness_id,
                false,
                legato_records,
                &mut seen_keys,
                &mut found,
            );
        }
    }

    if let Some(ws) = workspace_root {
        for (harness_id, root) in project_skill_roots(ws) {
            scan_skill_root_dir(
                &root,
                harness_id,
                true,
                legato_records,
                &mut seen_keys,
                &mut found,
            );
        }
    }

    found.sort_by(|a, b| {
        a.is_project_level
            .cmp(&b.is_project_level)
            .then_with(|| a.harness_id.cmp(&b.harness_id))
            .then_with(|| a.slug.cmp(&b.slug))
    });
    found
}

fn scan_skill_root_dir(
    root: &Path,
    harness_id: &str,
    is_project_level: bool,
    legato_records: &[SkillRecord],
    seen_keys: &mut HashSet<(String, String)>,
    out: &mut Vec<SkillDetectedNativeEntry>,
) {
    let Ok(rd) = fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let dir_path = entry.path();
        let name_str = entry.file_name().to_string_lossy().to_string();
        if name_str.starts_with('.') {
            continue;
        }
        // Follow symlinks safely when inspecting a skill directory.
        let Ok(meta) = fs::metadata(&dir_path) else {
            continue;
        };
        if !meta.is_dir() || !dir_path.join("SKILL.md").is_file() {
            continue;
        }
        let Ok(inspected) = inspect_skill_dir(&dir_path) else {
            continue;
        };
        let path_str = dir_path.display().to_string();
        if !seen_keys.insert((harness_id.to_owned(), path_str.clone())) {
            continue;
        }

        let matched = find_matching_legato_skill(legato_records, &inspected.slug, &inspected.name, &path_str);
        let (sync_state, legato_skill_id) = match matched {
            Some(rec) if rec.content_hash == inspected.content_hash => {
                (CapabilitySyncState::BothSynced, Some(rec.id.clone()))
            }
            Some(rec) => (CapabilitySyncState::BothDiverged, Some(rec.id.clone())),
            None => (CapabilitySyncState::NativeOnly, None),
        };

        out.push(SkillDetectedNativeEntry {
            slug: inspected.slug,
            name: inspected.name,
            description: inspected.description,
            harness_id: harness_id.to_owned(),
            source_path: path_str,
            is_project_level,
            sync_state,
            legato_skill_id,
            content_hash: inspected.content_hash,
            scripts: inspected.scripts,
            validation_issues: inspected.issues,
        });
    }
}

fn find_matching_legato_skill<'a>(
    records: &'a [SkillRecord],
    slug: &str,
    name: &str,
    source_path: &str,
) -> Option<&'a SkillRecord> {
    records
        .iter()
        .find(|r| r.source_path.as_deref() == Some(source_path))
        .or_else(|| {
            records.iter().find(|r| {
                r.slug.eq_ignore_ascii_case(slug) || r.name.eq_ignore_ascii_case(name)
            })
        })
}

/// Return `(slug_or_name, content_hash)` fingerprints of Skills natively loaded by `agent_id`
/// (including shared `~/.agents/skills` / `.agents/skills` for Agent Skills-compatible Harnesses)
/// so Legato's default overlay mode can deduplicate identical skills without double injection.
pub fn native_skill_fingerprints_for_harness(
    agent_id: &str,
    workspace_root: Option<&Path>,
    user_home_override: Option<&Path>,
) -> Vec<(String, String, String)> {
    let mut dirs = Vec::new();
    let uses_agents_standard = matches!(
        agent_id,
        "codex" | "agy" | "kimi" | "opencode" | "pi" | "dsh"
    );

    if let Some(home) = resolve_home(user_home_override) {
        for (hid, p) in global_skill_roots(&home) {
            if hid == agent_id || (uses_agents_standard && hid == "agents") {
                dirs.push(p);
            }
        }
    }
    if let Some(ws) = workspace_root {
        for (hid, p) in project_skill_roots(ws) {
            if hid == agent_id || (uses_agents_standard && hid == "agents") {
                dirs.push(p);
            }
        }
    }

    let mut out = Vec::new();
    for root in dirs {
        let Ok(rd) = fs::read_dir(&root) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if fs::metadata(&p).map(|m| m.is_dir()).unwrap_or(false)
                && p.join("SKILL.md").is_file()
                && let Ok(inspected) = inspect_skill_dir(&p)
            {
                out.push((inspected.slug, inspected.name, inspected.content_hash));
            }
        }
    }
    out
}

/// Compute sync state & source divergence for one Legato-managed Skill against detected native
/// skills and its own recorded `source_path` (if local/native/project-sourced).
pub fn classify_legato_skill_sync(
    rec: &SkillRecord,
    native_entries: &[SkillDetectedNativeEntry],
) -> (CapabilitySyncState, bool) {
    // 1. Check direct source path divergence (local dir / local file / native import / project skill).
    let mut source_diverged = false;
    if let Some(src) = rec.source_path.as_deref() {
        let src_path = Path::new(src);
        let dir_to_check = if src_path.is_file() {
            src_path.parent()
        } else {
            Some(src_path)
        };
        if let Some(d) = dir_to_check
            && d.join("SKILL.md").is_file()
            && let Ok(inspected) = inspect_skill_dir(d)
            && inspected.content_hash != rec.content_hash
        {
            source_diverged = true;
        }
    }

    // 2. Match against native detected entries across Harnesses.
    let matches: Vec<&SkillDetectedNativeEntry> = native_entries
        .iter()
        .filter(|e| {
            e.legato_skill_id.as_deref() == Some(rec.id.as_str())
                || e.slug.eq_ignore_ascii_case(&rec.slug)
                || e.name.eq_ignore_ascii_case(&rec.name)
        })
        .collect();

    if matches.is_empty() {
        (CapabilitySyncState::LegatoOnly, source_diverged)
    } else if matches.iter().any(|e| e.content_hash != rec.content_hash) || source_diverged {
        (CapabilitySyncState::BothDiverged, true)
    } else {
        (CapabilitySyncState::BothSynced, false)
    }
}
