use std::path::Path;

use legato_protocol::McpCapabilityScope;
use serde_json::{Value, json};

use super::scanner::native_skill_fingerprints_for_harness;
use super::store::{
    inspect_skill_dir, read_skill_text_file, resolve_safe_relative_path, sanitize_skill_slug,
};
use super::{ActiveRunSkill, SkillHub};
use crate::infra::error::McpRpcError;

impl SkillHub {
    // -----------------------------------------------------------------------
    // Progressive Disclosure Dispatch & MCP Hub Built-in Skill Tools
    // -----------------------------------------------------------------------

    /// Resolve the exact set of active Legato-managed Skills for one Harness run, applying:
    /// - Enabled flag, Global/Workspace scope, and Harness allowlist
    /// - Default overlay + dedup when `strict_mode == false` (same name/slug AND content hash skipped)
    pub fn resolve_active_skills_for_run(
        &self,
        agent_id: &str,
        workspace_id: &str,
        workspace_root: &Path,
        strict_mode: bool,
        user_home_override: Option<&Path>,
    ) -> Vec<ActiveRunSkill> {
        let native_fps = if strict_mode {
            Vec::new()
        } else {
            native_skill_fingerprints_for_harness(
                agent_id,
                Some(workspace_root),
                user_home_override,
            )
        };

        let mut out = Vec::new();
        for rec in self.config_store.list_records() {
            if !rec.enabled {
                continue;
            }
            if rec.scope == McpCapabilityScope::Workspace
                && !rec.workspace_ids.iter().any(|w| w == workspace_id)
            {
                continue;
            }
            if !rec.harnesses.is_empty()
                && !rec
                    .harnesses
                    .iter()
                    .any(|h| h.eq_ignore_ascii_case(agent_id))
            {
                continue;
            }
            if !strict_mode
                && native_fps.iter().any(|(nslug, nname, nhash)| {
                    (nslug.eq_ignore_ascii_case(&rec.slug) || nname.eq_ignore_ascii_case(&rec.name))
                        && nhash == &rec.content_hash
                })
            {
                continue;
            }

            let root_path = self.config_store.skill_dir(&rec.slug);
            let skill_md_path = root_path.join("SKILL.md");
            if !skill_md_path.is_file() {
                continue;
            }
            let inspected = inspect_skill_dir(&root_path).ok();
            let scripts = inspected
                .as_ref()
                .map(|i| i.scripts.clone())
                .unwrap_or_default();
            let files_count = inspected.as_ref().map(|i| i.files.len()).unwrap_or(1);

            out.push(ActiveRunSkill {
                id: rec.id,
                slug: rec.slug,
                name: rec.name,
                description: rec.description,
                root_path,
                skill_md_path,
                scripts,
                files_count,
            });
        }
        out
    }

    /// Build the compact progressive-disclosure system prompt block containing ONLY each active
    /// Skill's slug/name and one-line description (NEVER the full `SKILL.md` instructions).
    pub fn build_progressive_disclosure_prompt(skills: &[ActiveRunSkill]) -> Option<String> {
        if skills.is_empty() {
            return None;
        }
        let mut out = String::from(
            "## Legato Managed Skills (Progressive Disclosure)\n\
             The following skills are available for this run. Only their names and one-line summaries are listed below.\n\
             When a task matches a skill, call the MCP Hub tool `skill_read` (with `skill` slug/name) to load its full `SKILL.md` instructions on demand, or `skill_list` / `skill_files` to inspect bundled files.\n\
             For skills with scripts, `skill_read` and `skill_files` return read-only absolute paths inside Legato's capability library that you may execute via your shell.\n\n",
        );
        for sk in skills {
            let one_line = sk
                .description
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let script_badge = if sk.scripts.is_empty() {
                String::new()
            } else {
                format!(" [{} script(s)]", sk.scripts.len())
            };
            out.push_str(&format!(
                "- `{}` ({}){}: {}\n",
                sk.slug, sk.name, script_badge, one_line
            ));
        }
        Some(out)
    }

    /// JSON tool definitions exposed by Legato MCP Hub for progressive Skill disclosure.
    pub fn built_in_skill_tool_defs() -> Vec<Value> {
        vec![
            json!({
                "name": "skill_list",
                "description": "List all Legato-managed Skills active for this run (name, slug, one-line description, read-only directory path, and script summary).",
                "inputSchema": {
                    "type": "object",
                    "properties": {}
                }
            }),
            json!({
                "name": "skill_read",
                "description": "Read the full SKILL.md instructions and metadata (including read-only absolute paths to any bundled executable scripts) for a specific Legato-managed Skill.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "skill": {
                            "type": "string",
                            "description": "Skill slug or name from `skill_list` or the Legato Managed Skills prompt section."
                        }
                    },
                    "required": ["skill"]
                }
            }),
            json!({
                "name": "skill_files",
                "description": "List all supporting files/scripts inside a Legato-managed Skill directory (with read-only absolute paths), or read one supporting text file by relative `path`.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "skill": {
                            "type": "string",
                            "description": "Skill slug or name."
                        },
                        "path": {
                            "type": "string",
                            "description": "Optional relative path inside the skill directory to read as UTF-8 text."
                        }
                    },
                    "required": ["skill"]
                }
            }),
        ]
    }

    /// Execute one of `skill_list` / `skill_read` / `skill_files` scoped strictly to `active_skills`.
    pub fn execute_skill_tool(
        tool_name: &str,
        args: &Value,
        active_skills: &[ActiveRunSkill],
    ) -> Result<Value, McpRpcError> {
        match tool_name {
            "skill_list" => {
                let items: Vec<Value> = active_skills
                    .iter()
                    .map(|sk| {
                        json!({
                            "slug": sk.slug,
                            "name": sk.name,
                            "description": sk.description,
                            "root_path": sk.root_path.display().to_string(),
                            "has_scripts": !sk.scripts.is_empty(),
                            "scripts": sk.scripts.iter().map(|s| json!({
                                "relative_path": s.relative_path,
                                "absolute_path": s.absolute_path,
                                "kind": s.kind,
                                "executable": s.executable
                            })).collect::<Vec<_>>(),
                            "files_count": sk.files_count
                        })
                    })
                    .collect();
                let encoded = serde_json::to_string_pretty(&json!({ "skills": items }))
                    .unwrap_or_else(|_| "{\"skills\":[]}".to_owned());
                Ok(json!({ "content": [{ "type": "text", "text": encoded }] }))
            }
            "skill_read" => {
                let query = args
                    .get("skill")
                    .or_else(|| args.get("name"))
                    .or_else(|| args.get("slug"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        McpRpcError::InvalidParams("missing required argument `skill`".to_owned())
                    })?;
                let sk = find_active_skill(active_skills, query).ok_or_else(|| {
                    McpRpcError::InvalidParams(format!(
                        "skill '{query}' is not active in this run; call `skill_list` first"
                    ))
                })?;
                let body = read_skill_text_file(&sk.root_path, "SKILL.md")
                    .map_err(McpRpcError::UpstreamFailed)?;
                let inspected = inspect_skill_dir(&sk.root_path).ok();
                let payload = json!({
                    "slug": sk.slug,
                    "name": sk.name,
                    "description": sk.description,
                    "root_path": sk.root_path.display().to_string(),
                    "skill_md_path": sk.skill_md_path.display().to_string(),
                    "read_only": true,
                    "scripts": sk.scripts,
                    "files": inspected.map(|i| i.files).unwrap_or_default(),
                    "content": body
                });
                let encoded = serde_json::to_string_pretty(&payload).unwrap_or_default();
                Ok(json!({ "content": [{ "type": "text", "text": encoded }] }))
            }
            "skill_files" => {
                let query = args
                    .get("skill")
                    .or_else(|| args.get("name"))
                    .or_else(|| args.get("slug"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        McpRpcError::InvalidParams("missing required argument `skill`".to_owned())
                    })?;
                let sk = find_active_skill(active_skills, query).ok_or_else(|| {
                    McpRpcError::InvalidParams(format!(
                        "skill '{query}' is not active in this run; call `skill_list` first"
                    ))
                })?;
                if let Some(rel) = args
                    .get("path")
                    .or_else(|| args.get("relative_path"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let abs = resolve_safe_relative_path(&sk.root_path, rel)
                        .map_err(McpRpcError::InvalidParams)?;
                    let content = read_skill_text_file(&sk.root_path, rel)
                        .map_err(McpRpcError::InvalidParams)?;
                    let payload = json!({
                        "skill": sk.slug,
                        "relative_path": rel,
                        "absolute_path": abs.display().to_string(),
                        "read_only": true,
                        "content": content
                    });
                    let encoded = serde_json::to_string_pretty(&payload).unwrap_or_default();
                    Ok(json!({ "content": [{ "type": "text", "text": encoded }] }))
                } else {
                    let inspected = inspect_skill_dir(&sk.root_path).map_err(|e| {
                        McpRpcError::UpstreamFailed(format!("failed listing skill files: {e}"))
                    })?;
                    let payload = json!({
                        "skill": sk.slug,
                        "root_path": sk.root_path.display().to_string(),
                        "read_only": true,
                        "scripts": inspected.scripts,
                        "files": inspected.files
                    });
                    let encoded = serde_json::to_string_pretty(&payload).unwrap_or_default();
                    Ok(json!({ "content": [{ "type": "text", "text": encoded }] }))
                }
            }
            other => Err(McpRpcError::MethodNotFound(format!(
                "unknown built-in skill tool '{other}'"
            ))),
        }
    }

    /// Expose all globally enabled skills when `legato mcp` runs standalone without `--run`.
    pub fn global_active_skills(&self) -> Vec<ActiveRunSkill> {
        let mut out = Vec::new();
        for rec in self.config_store.list_records() {
            if !rec.enabled || rec.scope != McpCapabilityScope::Global {
                continue;
            }
            let root_path = self.config_store.skill_dir(&rec.slug);
            let skill_md_path = root_path.join("SKILL.md");
            if !skill_md_path.is_file() {
                continue;
            }
            let inspected = inspect_skill_dir(&root_path).ok();
            out.push(ActiveRunSkill {
                id: rec.id,
                slug: rec.slug,
                name: rec.name,
                description: rec.description,
                root_path,
                skill_md_path,
                scripts: inspected
                    .as_ref()
                    .map(|i| i.scripts.clone())
                    .unwrap_or_default(),
                files_count: inspected.as_ref().map(|i| i.files.len()).unwrap_or(1),
            });
        }
        out
    }

    // -----------------------------------------------------------------------
}

fn find_active_skill<'a>(skills: &'a [ActiveRunSkill], query: &str) -> Option<&'a ActiveRunSkill> {
    let q = query.trim().trim_start_matches('$');
    skills
        .iter()
        .find(|s| s.slug.eq_ignore_ascii_case(q) || s.name.eq_ignore_ascii_case(q))
        .or_else(|| {
            let norm = sanitize_skill_slug(q);
            skills.iter().find(|s| s.slug == norm)
        })
}
