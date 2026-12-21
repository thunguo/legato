use legato_protocol::{CustomAcpHarnessSpec, CustomAcpUpsertParams};
use rusqlite::{OptionalExtension, Row, params};

use crate::codec::now_ms;
use crate::error::{DbError, DbResult};
use crate::pool::Store;

impl Store {
    pub fn list_custom_acp_harnesses(&self) -> DbResult<Vec<CustomAcpHarnessSpec>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, display_name, binary, args_json, env_json, default_model,
                        models_json, reads_agents_md_natively, enabled, created_at, updated_at
                 FROM custom_acp_harnesses
                 ORDER BY display_name ASC",
            )?;
            let rows = stmt
                .query_map([], map_custom_acp)?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn get_custom_acp_harness(&self, id: &str) -> DbResult<Option<CustomAcpHarnessSpec>> {
        self.with_read(|conn| {
            conn.query_row(
                "SELECT id, display_name, binary, args_json, env_json, default_model,
                        models_json, reads_agents_md_natively, enabled, created_at, updated_at
                 FROM custom_acp_harnesses
                 WHERE id = ?1",
                params![id],
                map_custom_acp,
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn upsert_custom_acp_harness(
        &self,
        p: &CustomAcpUpsertParams,
    ) -> DbResult<CustomAcpHarnessSpec> {
        let display_name = p.display_name.trim();
        let binary = p.binary.trim();
        if display_name.is_empty() || binary.is_empty() {
            return Err(DbError::Invalid(
                "custom ACP harness display_name and binary are required".into(),
            ));
        }
        let slug_base = p
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(display_name);
        let id = normalize_custom_acp_id(slug_base)?;
        let now = now_ms();
        let args_json = serde_json::to_string(&p.args)?;
        let env_json = serde_json::to_string(&p.env)?;
        let models_json = serde_json::to_string(&p.models)?;
        let default_model = p
            .default_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        self.with_write(|conn| {
            let existing_created: Option<i64> = conn
                .query_row(
                    "SELECT created_at FROM custom_acp_harnesses WHERE id = ?1",
                    params![id],
                    |row| row.get(0),
                )
                .optional()?;
            let created_at = existing_created.unwrap_or(now);
            conn.execute(
                "INSERT INTO custom_acp_harnesses (
                    id, display_name, binary, args_json, env_json, default_model,
                    models_json, reads_agents_md_natively, enabled, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(id) DO UPDATE SET
                    display_name = excluded.display_name,
                    binary = excluded.binary,
                    args_json = excluded.args_json,
                    env_json = excluded.env_json,
                    default_model = excluded.default_model,
                    models_json = excluded.models_json,
                    reads_agents_md_natively = excluded.reads_agents_md_natively,
                    enabled = excluded.enabled,
                    updated_at = excluded.updated_at",
                params![
                    id,
                    display_name,
                    binary,
                    args_json,
                    env_json,
                    default_model,
                    models_json,
                    i32::from(p.reads_agents_md_natively),
                    i32::from(p.enabled),
                    created_at,
                    now,
                ],
            )?;
            Ok(CustomAcpHarnessSpec {
                id,
                display_name: display_name.to_owned(),
                binary: binary.to_owned(),
                args: p.args.clone(),
                env: p.env.clone(),
                default_model,
                models: p.models.clone(),
                reads_agents_md_natively: p.reads_agents_md_natively,
                enabled: p.enabled,
                created_at,
                updated_at: now,
            })
        })
    }

    pub fn delete_custom_acp_harness(&self, id: &str) -> DbResult<bool> {
        self.with_write(|conn| {
            let changed = conn.execute("DELETE FROM custom_acp_harnesses WHERE id = ?1", params![id])?;
            Ok(changed > 0)
        })
    }
}

fn normalize_custom_acp_id(raw: &str) -> DbResult<String> {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() || lower == '_' {
            slug.push(lower);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        return Err(DbError::Invalid("invalid custom ACP harness id".into()));
    }
    const RESERVED: &[&str] = &[
        "claude",
        "codex",
        "agy",
        "antigravity",
        "opencode",
        "kimi",
        "dsh",
        "deepseek",
        "pi",
        "auto",
        "legato-demo",
    ];
    if RESERVED.contains(&trimmed.as_str()) {
        return Err(DbError::Invalid(format!(
            "custom ACP id '{trimmed}' conflicts with a built-in harness"
        )));
    }
    if trimmed.starts_with("acp-") {
        Ok(trimmed)
    } else {
        Ok(format!("acp-{trimmed}"))
    }
}

fn map_custom_acp(row: &Row<'_>) -> rusqlite::Result<CustomAcpHarnessSpec> {
    let args_json: String = row.get(3)?;
    let env_json: String = row.get(4)?;
    let models_json: String = row.get(6)?;
    Ok(CustomAcpHarnessSpec {
        id: row.get(0)?,
        display_name: row.get(1)?,
        binary: row.get(2)?,
        args: serde_json::from_str(&args_json).unwrap_or_default(),
        env: serde_json::from_str(&env_json).unwrap_or_default(),
        default_model: row.get(5)?,
        models: serde_json::from_str(&models_json).unwrap_or_default(),
        reads_agents_md_natively: row.get::<_, i64>(7)? != 0,
        enabled: row.get::<_, i64>(8)? != 0,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}
