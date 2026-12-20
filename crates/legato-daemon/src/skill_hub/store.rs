use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::RwLock;

use chrono::Utc;
use legato_protocol::{
    CapabilitySyncState, McpCapabilityScope, SkillFileEntry, SkillRevisionView, SkillScriptInfo,
    SkillSourceKind, SkillValidationIssue, SkillView,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const SKILLS_INDEX_VERSION: u32 = 1;
const MAX_PREVIEW_FILE_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillRecord {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub source_kind: SkillSourceKind,
    #[serde(default)]
    pub source_harness: Option<String>,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub git_url: Option<String>,
    #[serde(default)]
    pub git_ref: Option<String>,
    #[serde(default)]
    pub git_subdir: Option<String>,
    #[serde(default)]
    pub git_commit: Option<String>,
    pub content_hash: String,
    #[serde(default)]
    pub scope: McpCapabilityScope,
    #[serde(default)]
    pub workspace_ids: Vec<String>,
    #[serde(default)]
    pub harnesses: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SkillIndexDocument {
    #[serde(default = "default_index_version")]
    version: u32,
    #[serde(default)]
    skills: Vec<SkillRecord>,
}

const fn default_index_version() -> u32 {
    SKILLS_INDEX_VERSION
}

impl Default for SkillIndexDocument {
    fn default() -> Self {
        Self {
            version: SKILLS_INDEX_VERSION,
            skills: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct SkillRevisionIndex {
    #[serde(default)]
    revisions: Vec<SkillRevisionView>,
}

/// Persistent storage for Legato-managed Skills under `<legato_home>/capabilities/`.
///
/// Layout:
/// - `<legato_home>/capabilities/skills.json` — atomic metadata index
/// - `<legato_home>/capabilities/skills/<slug>/` — read-only managed Skill directory
/// - `<legato_home>/capabilities/skills-history/<skill_id>/` — immutable revision snapshots
#[derive(Debug)]
pub struct SkillConfigStore {
    index_path: PathBuf,
    skills_root: PathBuf,
    history_root: PathBuf,
    doc: RwLock<SkillIndexDocument>,
}

impl SkillConfigStore {
    pub fn open(legato_home: &Path) -> std::io::Result<Self> {
        let cap_dir = legato_home.join("capabilities");
        let skills_root = cap_dir.join("skills");
        let history_root = cap_dir.join("skills-history");
        fs::create_dir_all(&skills_root)?;
        fs::create_dir_all(&history_root)?;
        let index_path = cap_dir.join("skills.json");

        let doc = if index_path.is_file() {
            let raw = fs::read_to_string(&index_path)?;
            serde_json::from_str::<SkillIndexDocument>(&raw).unwrap_or_default()
        } else {
            SkillIndexDocument::default()
        };

        Ok(Self {
            index_path,
            skills_root,
            history_root,
            doc: RwLock::new(doc),
        })
    }

    pub fn index_path(&self) -> &Path {
        &self.index_path
    }

    pub fn skills_root(&self) -> &Path {
        &self.skills_root
    }

    pub fn skill_dir(&self, slug: &str) -> PathBuf {
        self.skills_root.join(slug)
    }

    pub fn history_dir(&self, skill_id: &str) -> PathBuf {
        self.history_root.join(skill_id)
    }

    pub fn list_records(&self) -> Vec<SkillRecord> {
        self.doc
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .skills
            .clone()
    }

    pub fn get_record(&self, skill_id: &str) -> Option<SkillRecord> {
        self.doc
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .skills
            .iter()
            .find(|s| s.id == skill_id)
            .cloned()
    }

    pub fn get_by_slug(&self, slug: &str) -> Option<SkillRecord> {
        self.doc
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .skills
            .iter()
            .find(|s| s.slug.eq_ignore_ascii_case(slug))
            .cloned()
    }

    pub fn allocate_unique_slug(&self, desired: &str, ignore_id: Option<&str>) -> String {
        let base = sanitize_skill_slug(desired);
        let guard = self.doc.read().unwrap_or_else(|e| e.into_inner());
        let in_use = |cand: &str| {
            guard.skills.iter().any(|s| {
                s.slug.eq_ignore_ascii_case(cand) && ignore_id != Some(s.id.as_str())
            })
        };
        if !in_use(&base) {
            return base;
        }
        for idx in 2..=999 {
            let candidate = format!("{base}-{idx}");
            if !in_use(&candidate) {
                return candidate;
            }
        }
        format!("{base}-{}", uuid::Uuid::new_v4().simple())
    }

    pub fn upsert_record(&self, record: SkillRecord) -> std::io::Result<SkillRecord> {
        let mut guard = self.doc.write().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = guard.skills.iter().position(|s| s.id == record.id) {
            guard.skills[pos] = record.clone();
        } else {
            guard.skills.push(record.clone());
        }
        persist_atomic(&self.index_path, &*guard)?;
        Ok(record)
    }

    pub fn remove_record(&self, skill_id: &str) -> std::io::Result<Option<SkillRecord>> {
        let mut guard = self.doc.write().unwrap_or_else(|e| e.into_inner());
        let Some(pos) = guard.skills.iter().position(|s| s.id == skill_id) else {
            return Ok(None);
        };
        let removed = guard.skills.remove(pos);
        persist_atomic(&self.index_path, &*guard)?;
        Ok(Some(removed))
    }

    // -----------------------------------------------------------------------
    // Revision History Snapshots & Rollback Storage
    // -----------------------------------------------------------------------

    pub fn record_revision(
        &self,
        skill_id: &str,
        skill_dir: &Path,
        note: &str,
        content_hash: &str,
        source_commit: Option<String>,
    ) -> std::io::Result<SkillRevisionView> {
        let hist_dir = self.history_dir(skill_id);
        fs::create_dir_all(&hist_dir)?;
        let rev_index_path = hist_dir.join("revisions.json");
        let mut rev_index = if rev_index_path.is_file() {
            let raw = fs::read_to_string(&rev_index_path)?;
            serde_json::from_str::<SkillRevisionIndex>(&raw).unwrap_or_default()
        } else {
            SkillRevisionIndex::default()
        };

        let next_num = rev_index.revisions.len() + 1;
        let rev_id = format!("rev_{next_num:04}_{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
        let snap_dir = hist_dir.join(&rev_id);
        copy_dir_contents(skill_dir, &snap_dir)?;
        let size_bytes = dir_total_bytes(&snap_dir);

        let rev = SkillRevisionView {
            revision_id: rev_id,
            created_at: Utc::now().timestamp_millis(),
            note: note.to_owned(),
            content_hash: content_hash.to_owned(),
            source_commit,
            size_bytes,
        };
        rev_index.revisions.push(rev.clone());
        persist_atomic(&rev_index_path, &rev_index)?;
        Ok(rev)
    }

    pub fn list_revisions(&self, skill_id: &str) -> Vec<SkillRevisionView> {
        let rev_index_path = self.history_dir(skill_id).join("revisions.json");
        let Ok(raw) = fs::read_to_string(rev_index_path) else {
            return Vec::new();
        };
        let mut revs = serde_json::from_str::<SkillRevisionIndex>(&raw)
            .map(|r| r.revisions)
            .unwrap_or_default();
        revs.reverse();
        revs
    }

    pub fn revision_dir(&self, skill_id: &str, revision_id: &str) -> Option<PathBuf> {
        if revision_id.is_empty()
            || revision_id.contains('/')
            || revision_id.contains('\\')
            || revision_id.contains("..")
        {
            return None;
        }
        let dir = self.history_dir(skill_id).join(revision_id);
        dir.is_dir().then_some(dir)
    }

    pub fn remove_history(&self, skill_id: &str) -> std::io::Result<usize> {
        let count = self.list_revisions(skill_id).len();
        let hist_dir = self.history_dir(skill_id);
        if hist_dir.exists() {
            set_tree_writable(&hist_dir);
            fs::remove_dir_all(&hist_dir)?;
        }
        Ok(count)
    }

    /// Build a full public `SkillView` inspecting on-disk files, scripts, validation warnings,
    /// revision count, and live source divergence.
    pub fn build_view(
        &self,
        rec: &SkillRecord,
        sync_state: CapabilitySyncState,
        source_diverged: bool,
    ) -> SkillView {
        let dir = self.skill_dir(&rec.slug);
        let skill_md_path = dir.join("SKILL.md");
        let inspected = inspect_skill_dir(&dir).ok();
        let scripts = inspected.as_ref().map(|i| i.scripts.clone()).unwrap_or_default();
        let files_count = inspected.as_ref().map(|i| i.files.len()).unwrap_or(0);
        let validation_warnings = inspected
            .map(|i| {
                i.issues
                    .into_iter()
                    .map(|iss| iss.message)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let revision_count = self.list_revisions(&rec.id).len();

        SkillView {
            id: rec.id.clone(),
            slug: rec.slug.clone(),
            name: rec.name.clone(),
            description: rec.description.clone(),
            root_path: dir.display().to_string(),
            skill_md_path: skill_md_path.display().to_string(),
            source_kind: rec.source_kind,
            source_harness: rec.source_harness.clone(),
            source_path: rec.source_path.clone(),
            git_url: rec.git_url.clone(),
            git_ref: rec.git_ref.clone(),
            git_subdir: rec.git_subdir.clone(),
            git_commit: rec.git_commit.clone(),
            content_hash: rec.content_hash.clone(),
            scope: rec.scope,
            workspace_ids: rec.workspace_ids.clone(),
            harnesses: rec.harnesses.clone(),
            enabled: rec.enabled,
            scripts,
            files_count,
            revision_count,
            sync_state,
            source_diverged,
            validation_warnings,
            created_at: rec.created_at,
            updated_at: rec.updated_at,
        }
    }
}

fn persist_atomic<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", uuid::Uuid::new_v4().simple()));
    let encoded = serde_json::to_string_pretty(value)
        .map_err(|e| std::io::Error::other(format!("serialize json failed: {e}")))?;
    fs::write(&tmp, encoded)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Frontmatter Parsing, Validation, Script Scanning & Canonical Hashing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ParsedSkillFrontmatter {
    pub name: Option<String>,
    pub description: Option<String>,
    pub body: String,
    pub issues: Vec<SkillValidationIssue>,
}

#[derive(Debug, Clone)]
pub struct InspectedSkillDir {
    pub name: String,
    pub description: String,
    pub slug: String,
    pub content_hash: String,
    pub scripts: Vec<SkillScriptInfo>,
    pub files: Vec<SkillFileEntry>,
    pub issues: Vec<SkillValidationIssue>,
    pub valid: bool,
}

/// Parse YAML frontmatter from `SKILL.md` and validate required `name` & `description` fields.
pub fn parse_and_validate_skill_md(raw: &str) -> ParsedSkillFrontmatter {
    let normalized = raw.replace("\r\n", "\n");
    let mut issues = Vec::new();
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut body = normalized.clone();

    let trimmed_start = normalized.trim_start_matches('\u{feff}');
    if let Some(rest) = trimmed_start
        .strip_prefix("---\n")
        .or_else(|| trimmed_start.strip_prefix("---\r\n"))
    {
        let mut end_offset = None;
        let mut offset = 0usize;
        for line in rest.split_inclusive('\n') {
            let bare = line.trim_end_matches(['\r', '\n']).trim();
            if bare == "---" || bare == "..." {
                end_offset = Some((offset, offset + line.len()));
                break;
            }
            offset += line.len();
        }
        if let Some((fm_end, body_start)) = end_offset {
            let fm_yaml = &rest[..fm_end];
            body = rest[body_start..].to_owned();
            match serde_saphyr::from_str::<serde_json::Value>(fm_yaml) {
                Ok(serde_json::Value::Object(map)) => {
                    name = map
                        .get("name")
                        .and_then(serde_json::Value::as_str)
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty());
                    description = map
                        .get("description")
                        .and_then(serde_json::Value::as_str)
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty());
                }
                Ok(_) => {
                    issues.push(SkillValidationIssue {
                        severity: "error".to_owned(),
                        field: Some("frontmatter".to_owned()),
                        message: "SKILL.md frontmatter must be a YAML mapping containing `name` and `description`."
                            .to_owned(),
                    });
                }
                Err(err) => {
                    issues.push(SkillValidationIssue {
                        severity: "error".to_owned(),
                        field: Some("frontmatter".to_owned()),
                        message: format!("Invalid YAML frontmatter in SKILL.md: {err}"),
                    });
                }
            }
        } else {
            issues.push(SkillValidationIssue {
                severity: "error".to_owned(),
                field: Some("frontmatter".to_owned()),
                message: "SKILL.md opens YAML frontmatter with `---` but never closes it with `---`."
                    .to_owned(),
            });
        }
    } else {
        issues.push(SkillValidationIssue {
            severity: "error".to_owned(),
            field: Some("frontmatter".to_owned()),
            message: "SKILL.md is missing YAML frontmatter (`---` ... `---`) with `name` and `description`."
                .to_owned(),
        });
    }

    if name.is_none() {
        issues.push(SkillValidationIssue {
            severity: "error".to_owned(),
            field: Some("name".to_owned()),
            message: "Frontmatter is missing required field `name`.".to_owned(),
        });
    }
    if let Some(ref desc) = description {
        if desc.chars().count() < 8 {
            issues.push(SkillValidationIssue {
                severity: "warning".to_owned(),
                field: Some("description".to_owned()),
                message: "Frontmatter `description` is very short; state both what the skill does and when to trigger it."
                    .to_owned(),
            });
        }
    } else {
        issues.push(SkillValidationIssue {
            severity: "error".to_owned(),
            field: Some("description".to_owned()),
            message: "Frontmatter is missing required field `description`.".to_owned(),
        });
    }

    if body.trim().is_empty() {
        issues.push(SkillValidationIssue {
            severity: "warning".to_owned(),
            field: Some("body".to_owned()),
            message: "SKILL.md has empty instruction body after frontmatter.".to_owned(),
        });
    }

    ParsedSkillFrontmatter {
        name,
        description,
        body,
        issues,
    }
}

/// Inspect a Skill directory: validate `SKILL.md`, detect all executable scripts, list files,
/// and compute deterministic canonical SHA-256 `content_hash`.
pub fn inspect_skill_dir(dir: &Path) -> std::io::Result<InspectedSkillDir> {
    let skill_md_path = dir.join("SKILL.md");
    let raw_md = if skill_md_path.is_file() {
        fs::read_to_string(&skill_md_path)?
    } else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("SKILL.md not found in {}", dir.display()),
        ));
    };

    let parsed = parse_and_validate_skill_md(&raw_md);
    let mut issues = parsed.issues;

    let fallback_name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("skill")
        .to_owned();
    let name = parsed.name.unwrap_or_else(|| fallback_name.clone());
    let description = parsed.description.unwrap_or_default();
    let slug = sanitize_skill_slug(&name);

    let mut entries = Vec::new();
    collect_skill_files(dir, dir, &mut entries)?;
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = Sha256::new();
    let mut files = Vec::with_capacity(entries.len());
    let mut scripts = Vec::new();

    for (rel, abs) in entries {
        let bytes = fs::read(&abs)?;
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
        hasher.update([0xffu8]);

        let executable = is_file_executable(&abs);
        let script_kind = detect_script_kind(&rel, &bytes, executable);
        let is_script = script_kind.is_some();
        let is_binary = is_likely_binary(&bytes);

        if let Some(kind) = script_kind {
            scripts.push(SkillScriptInfo {
                relative_path: rel.clone(),
                absolute_path: abs.display().to_string(),
                kind,
                size_bytes: bytes.len() as u64,
                executable,
            });
        }
        files.push(SkillFileEntry {
            relative_path: rel,
            absolute_path: abs.display().to_string(),
            size_bytes: bytes.len() as u64,
            is_script,
            is_binary,
        });
    }

    if !scripts.is_empty() {
        let list = scripts
            .iter()
            .map(|s| s.relative_path.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        issues.push(SkillValidationIssue {
            severity: "warning".to_owned(),
            field: Some("scripts".to_owned()),
            message: format!(
                "Contains {} executable script(s) that Harnesses may run via shell: {list}",
                scripts.len()
            ),
        });
    }

    let valid = !issues.iter().any(|i| i.severity == "error");
    let content_hash = format!("{:x}", hasher.finalize());

    Ok(InspectedSkillDir {
        name,
        description,
        slug,
        content_hash,
        scripts,
        files,
        issues,
        valid,
    })
}

/// Sanitize a Skill name into a URL/filesystem/tool-safe lowercase slug (`a-z0-9-_`).
pub fn sanitize_skill_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace() || ch == '/' || ch == '.')
            && !out.is_empty()
            && !prev_sep
        {
            out.push('-');
            prev_sep = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "skill".to_owned()
    } else {
        out
    }
}

/// Render a clean starter `SKILL.md` for creating a Skill directly inside Legato.
pub fn render_starter_skill_md(name: &str, description: &str, body: Option<&str>) -> String {
    let safe_name = name.trim().replace('\n', " ");
    let safe_desc = description.trim().replace('\n', " ");
    let body_txt = body
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "# {safe_name}\n\n## When to use\n\n{safe_desc}\n\n## Instructions\n\n1. Inspect relevant workspace files first.\n2. Follow the workflow defined here carefully.\n"
            )
        });
    format!("---\nname: {safe_name}\ndescription: {safe_desc}\n---\n\n{body_txt}\n")
}

/// Safely resolve a relative path inside `root` without allowing traversal (`..`), absolute paths,
/// or symlink escapes outside `root`.
pub fn resolve_safe_relative_path(root: &Path, relative_path: &str) -> Result<PathBuf, String> {
    let trimmed = relative_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("relative path must not be empty".to_owned());
    }
    let rel = Path::new(trimmed);
    if rel.is_absolute() {
        return Err("absolute paths are not permitted inside skill directory".to_owned());
    }
    let mut clean = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("path traversal is not permitted: '{relative_path}'"));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err("relative path must point to a file".to_owned());
    }
    let joined = root.join(&clean);
    if let (Ok(canon_root), Ok(canon_target)) = (fs::canonicalize(root), fs::canonicalize(&joined))
        && !canon_target.starts_with(&canon_root)
    {
        return Err(format!(
            "resolved path escapes skill directory: '{relative_path}'"
        ));
    }
    Ok(joined)
}

/// Read a text file safely from a Skill directory with size and binary checks.
pub fn read_skill_text_file(root: &Path, relative_path: &str) -> Result<String, String> {
    let target = resolve_safe_relative_path(root, relative_path)?;
    let meta = fs::metadata(&target).map_err(|e| format!("cannot read '{relative_path}': {e}"))?;
    if !meta.is_file() {
        return Err(format!("'{relative_path}' is not a regular file"));
    }
    if meta.len() > MAX_PREVIEW_FILE_BYTES {
        return Err(format!(
            "'{relative_path}' exceeds {} KB read limit ({} bytes)",
            MAX_PREVIEW_FILE_BYTES / 1024,
            meta.len()
        ));
    }
    let bytes = fs::read(&target).map_err(|e| format!("failed to read '{relative_path}': {e}"))?;
    if is_likely_binary(&bytes) {
        return Err(format!("'{relative_path}' is a binary file"));
    }
    String::from_utf8(bytes).map_err(|_| format!("'{relative_path}' is not valid UTF-8 text"))
}

/// Copy all non-VCS files from `src` to `dst`, replacing `dst` cleanly.
pub fn copy_dir_contents(src: &Path, dst: &Path) -> std::io::Result<()> {
    if dst.exists() {
        set_tree_writable(dst);
        fs::remove_dir_all(dst)?;
    }
    fs::create_dir_all(dst)?;
    let mut entries = Vec::new();
    collect_skill_files(src, src, &mut entries)?;
    for (rel, abs_src) in entries {
        let abs_dst = dst.join(&rel);
        if let Some(parent) = abs_dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&abs_src, &abs_dst)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = fs::metadata(&abs_src) {
                let mode = meta.permissions().mode();
                if mode & 0o111 != 0 {
                    let _ = fs::set_permissions(&abs_dst, fs::Permissions::from_mode(0o755));
                }
            }
        }
    }
    Ok(())
}

/// Mark a managed Skill directory read-only (`0o444` for files, `0o555` for scripts & dirs)
/// so Harnesses can read and execute scripts by absolute path without modifying Legato's library.
pub fn set_tree_readonly(root: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut dirs = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            dirs.push(dir.clone());
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                let p = entry.path();
                if p.is_symlink() {
                    continue;
                }
                if p.is_dir() {
                    stack.push(p);
                } else if p.is_file() {
                    let is_exec = fs::metadata(&p)
                        .map(|m| m.permissions().mode() & 0o111 != 0)
                        .unwrap_or(false);
                    let mode = if is_exec { 0o555 } else { 0o444 };
                    let _ = fs::set_permissions(&p, fs::Permissions::from_mode(mode));
                }
            }
        }
        // Apply directory permissions bottom-up so children are set first.
        for dir in dirs.into_iter().rev() {
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o555));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = root;
    }
}

/// Restore owner-writable bits recursively before Legato edits, updates, rolls back, or deletes a Skill.
pub fn set_tree_writable(root: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o755));
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                let p = entry.path();
                if p.is_symlink() {
                    continue;
                }
                if p.is_dir() {
                    stack.push(p);
                } else if p.is_file() {
                    let is_exec = fs::metadata(&p)
                        .map(|m| m.permissions().mode() & 0o111 != 0)
                        .unwrap_or(false);
                    let mode = if is_exec { 0o755 } else { 0o644 };
                    let _ = fs::set_permissions(&p, fs::Permissions::from_mode(mode));
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = root;
    }
}

/// Replace `dst` atomically from `staged_src` and enforce read-only permissions on `dst`.
pub fn replace_skill_dir_readonly(staged_src: &Path, dst: &Path) -> std::io::Result<()> {
    copy_dir_contents(staged_src, dst)?;
    set_tree_readonly(dst);
    Ok(())
}

/// Locate the canonical directory containing `SKILL.md` inside an extracted archive or repo subdir.
pub fn locate_skill_root(dir: &Path) -> Result<PathBuf, String> {
    if dir.join("SKILL.md").is_file() {
        return Ok(dir.to_path_buf());
    }
    // Common case for zips: single top-level wrapper folder `<skill-name>/SKILL.md`!
    let mut subdirs = Vec::new();
    let rd = fs::read_dir(dir).map_err(|e| format!("failed to read {}: {e}", dir.display()))?;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "__MACOSX" {
            continue;
        }
        let p = entry.path();
        if p.is_dir() {
            subdirs.push(p);
        }
    }
    if subdirs.len() == 1 && subdirs[0].join("SKILL.md").is_file() {
        return Ok(subdirs.remove(0));
    }
    // Check if exactly one direct child directory has SKILL.md
    let matching: Vec<PathBuf> = subdirs
        .into_iter()
        .filter(|d| d.join("SKILL.md").is_file())
        .collect();
    if matching.len() == 1 {
        return Ok(matching[0].clone());
    }
    Err(format!(
        "No SKILL.md found in '{}' (specify `git_subdir` if the skill lives in a subdirectory)",
        dir.display()
    ))
}

/// Parse GitHub/GitLab tree URLs like `https://github.com/org/repo/tree/main/skills/foo`
/// into `(repo_url, Some(ref), Some(subdir))` while preserving plain Git URLs untouched.
pub fn normalize_git_source(
    raw_url: &str,
    explicit_ref: Option<&str>,
    explicit_subdir: Option<&str>,
) -> (String, Option<String>, Option<String>) {
    let trimmed = raw_url.trim().trim_end_matches('/');
    let mut repo_url = trimmed.to_owned();
    let mut git_ref = explicit_ref
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let mut subdir = explicit_subdir
        .map(|s| s.trim().trim_matches('/').to_owned())
        .filter(|s| !s.is_empty());

    // Handle `https://github.com/<owner>/<repo>/tree/<branch>/<subdir...>`
    if let Some((prefix, tail)) = trimmed.split_once("/tree/")
        && (prefix.starts_with("https://") || prefix.starts_with("http://"))
    {
        let mut parts = tail.splitn(2, '/');
        if let Some(branch) = parts.next().filter(|s| !s.is_empty()) {
            repo_url = format!("{prefix}.git");
            if git_ref.is_none() {
                git_ref = Some(branch.to_owned());
            }
            if subdir.is_none()
                && let Some(sub) = parts.next().map(|s| s.trim_matches('/')).filter(|s| !s.is_empty())
            {
                subdir = Some(sub.to_owned());
            }
        }
    }

    (repo_url, git_ref, subdir)
}

fn collect_skill_files(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, PathBuf)>,
) -> std::io::Result<()> {
    let rd = fs::read_dir(dir)?;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if matches!(name.as_str(), ".git" | ".DS_Store" | "__MACOSX" | "node_modules") {
            continue;
        }
        let path = entry.path();
        let meta = fs::metadata(&path)?;
        if meta.is_dir() {
            collect_skill_files(root, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, path));
        }
    }
    Ok(())
}

fn dir_total_bytes(root: &Path) -> u64 {
    let mut entries = Vec::new();
    if collect_skill_files(root, root, &mut entries).is_err() {
        return 0;
    }
    entries
        .into_iter()
        .filter_map(|(_, p)| fs::metadata(p).ok().map(|m| m.len()))
        .sum()
}

fn is_file_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

fn detect_script_kind(rel_path: &str, bytes: &[u8], executable: bool) -> Option<String> {
    let lower = rel_path.to_ascii_lowercase();
    if lower == "skill.md" || lower.ends_with(".md") || lower.ends_with(".txt") || lower.ends_with(".json") {
        return None;
    }
    let ext = Path::new(&lower)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    match ext {
        "sh" | "bash" | "zsh" | "fish" | "ksh" => return Some("shell".to_owned()),
        "py" => return Some("python".to_owned()),
        "js" | "mjs" | "cjs" | "ts" | "mts" => return Some("node".to_owned()),
        "rb" => return Some("ruby".to_owned()),
        "pl" => return Some("perl".to_owned()),
        "ps1" | "bat" | "cmd" => return Some("powershell".to_owned()),
        _ => {}
    }
    if bytes.starts_with(b"#!") {
        let first_line = bytes
            .split(|b| *b == b'\n')
            .next()
            .and_then(|s| std::str::from_utf8(s).ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if first_line.contains("python") {
            return Some("python".to_owned());
        }
        if first_line.contains("node") || first_line.contains("bun") || first_line.contains("deno") {
            return Some("node".to_owned());
        }
        return Some("shell".to_owned());
    }
    if executable {
        return Some("executable".to_owned());
    }
    None
}

fn is_likely_binary(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(4096)];
    sample.contains(&0u8)
}

/// Extract a `.zip` archive safely into `dest_dir`, blocking Zip Slip (`..` / absolute paths),
/// symlinks, and zip bombs (> 25 MB or > 500 entries).
pub fn extract_zip_safely(zip_path: &Path, dest_dir: &Path) -> Result<(), String> {
    const MAX_ENTRIES: usize = 500;
    const MAX_TOTAL_BYTES: u64 = 25 * 1024 * 1024;

    let file = fs::File::open(zip_path)
        .map_err(|e| format!("failed to open zip '{}': {e}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("invalid zip archive '{}': {e}", zip_path.display()))?;

    if archive.len() > MAX_ENTRIES {
        return Err(format!(
            "zip archive contains {} entries (max allowed: {MAX_ENTRIES})",
            archive.len()
        ));
    }

    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("failed to create staging dir: {e}"))?;

    let mut total_written: u64 = 0;
    let mut seen_paths: BTreeMap<String, ()> = BTreeMap::new();

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|e| format!("failed reading zip entry #{idx}: {e}"))?;
        let raw_name = entry
            .name()
            .map_err(|e| format!("invalid zip entry name at #{idx}: {e}"))?
            .into_owned();
        if raw_name.starts_with("__MACOSX/") || raw_name.ends_with("/.DS_Store") || raw_name == ".DS_Store" {
            continue;
        }
        if entry.is_symlink() {
            return Err(format!(
                "zip archive contains disallowed symlink entry: '{raw_name}'"
            ));
        }
        let Some(safe_rel) = entry.enclosed_name() else {
            return Err(format!(
                "zip archive contains unsafe path traversal entry: '{raw_name}'"
            ));
        };
        let target = dest_dir.join(&safe_rel);
        let key = safe_rel.to_string_lossy().to_string();
        if seen_paths.insert(key.clone(), ()).is_some() {
            continue;
        }
        if entry.is_dir() {
            fs::create_dir_all(&target)
                .map_err(|e| format!("failed creating dir '{key}': {e}"))?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("failed creating parent for '{key}': {e}"))?;
            }
            let mut out = fs::File::create(&target)
                .map_err(|e| format!("failed creating file '{key}': {e}"))?;
            let copied = std::io::copy(&mut entry, &mut out)
                .map_err(|e| format!("failed extracting '{key}': {e}"))?;
            total_written = total_written.saturating_add(copied);
            if total_written > MAX_TOTAL_BYTES {
                return Err(format!(
                    "zip archive exceeds maximum unpacked size ({} MB)",
                    MAX_TOTAL_BYTES / (1024 * 1024)
                ));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Some(mode) = entry.unix_mode()
                    && mode & 0o111 != 0
                {
                    let _ = fs::set_permissions(&target, fs::Permissions::from_mode(0o755));
                }
            }
        }
    }
    Ok(())
}
