use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use chrono::Utc;
use legato_protocol::{
    CapabilitySyncState, McpCapabilityScope, SkillRevisionView, SkillSourceKind, SkillView,
};
use serde::{Deserialize, Serialize};

use super::frontmatter::dir_total_bytes;
pub use super::frontmatter::{
    InspectedSkillDir, copy_dir_contents, extract_zip_safely, inspect_skill_dir, locate_skill_root,
    normalize_git_source, parse_and_validate_skill_md, read_skill_text_file,
    render_starter_skill_md, replace_skill_dir_readonly, resolve_safe_relative_path,
    sanitize_skill_slug, set_tree_readonly, set_tree_writable,
};

const SKILLS_INDEX_VERSION: u32 = 1;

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
#[derive(Debug, Clone)]
pub struct SkillConfigStore {
    index_path: PathBuf,
    skills_root: PathBuf,
    history_root: PathBuf,
    doc: Arc<RwLock<SkillIndexDocument>>,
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
            doc: Arc::new(RwLock::new(doc)),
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
            guard
                .skills
                .iter()
                .any(|s| s.slug.eq_ignore_ascii_case(cand) && ignore_id != Some(s.id.as_str()))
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
        let rev_id = format!(
            "rev_{next_num:04}_{}",
            &uuid::Uuid::new_v4().simple().to_string()[..6]
        );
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
            crate::infra::sandbox::safe_remove_managed_skill_dir(&hist_dir)?;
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
        let scripts = inspected
            .as_ref()
            .map(|i| i.scripts.clone())
            .unwrap_or_default();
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

        let symlink_health = compute_skill_symlink_health(&dir, source_diverged);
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
            symlink_health,
            validation_warnings,
            created_at: rec.created_at,
            updated_at: rec.updated_at,
        }
    }
}

fn compute_skill_symlink_health(dir: &Path, source_diverged: bool) -> Option<String> {
    if !dir.exists() {
        return Some("broken".to_owned());
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if let Ok(meta) = fs::symlink_metadata(&p)
                && meta.file_type().is_symlink()
                && !p.exists()
            {
                return Some("broken".to_owned());
            }
        }
    }
    if source_diverged {
        Some("diverged".to_owned())
    } else {
        Some("ok".to_owned())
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
