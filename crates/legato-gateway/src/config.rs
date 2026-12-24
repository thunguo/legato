use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::ir::WireProtocol;
use crate::resilience::RoutingStrategy;
use crate::secrets::{SecretStore, mask_secret, write_atomic};

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("encryption error: {0}")]
    Crypto(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid config: {0}")]
    Invalid(String),
}

/// Persisted (non-secret) metadata for one configured upstream API provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderRecord {
    pub id: String,
    pub name: String,
    pub preset_id: Option<String>,
    pub protocol: WireProtocol,
    pub base_url: String,
    pub enabled: bool,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub extra_headers: HashMap<String, String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Ordered or load-balanced failover group across multiple providers / models.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingMember {
    pub provider_id: String,
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingGroupRecord {
    pub id: String,
    pub name: String,
    pub strategy: RoutingStrategy,
    pub members: Vec<RoutingMember>,
}

/// Safe public view of a provider returned over JSON-RPC (never includes plaintext API key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderView {
    pub id: String,
    pub name: String,
    pub preset_id: Option<String>,
    pub protocol: WireProtocol,
    pub base_url: String,
    pub enabled: bool,
    pub has_api_key: bool,
    pub api_key_masked: Option<String>,
    pub models: Vec<String>,
    pub default_model: Option<String>,
    pub extra_headers: HashMap<String, String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Returns `true` when `base_url` points to localhost / loopback (Ollama, LM Studio, etc.).
#[must_use]
pub fn is_loopback_url(base_url: &str) -> bool {
    let host = extract_host(base_url);
    let bare = host.split(':').next().unwrap_or_default();
    matches!(bare, "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

/// Extract normalized `host[:port]` from a base URL for host-scoped circuit breaking.
#[must_use]
pub fn extract_host(base_url: &str) -> String {
    let stripped = base_url
        .trim()
        .strip_prefix("https://")
        .or_else(|| base_url.trim().strip_prefix("http://"))
        .unwrap_or(base_url.trim());
    stripped
        .split('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedGatewayConfig {
    providers: Vec<ProviderRecord>,
    routing_groups: Vec<RoutingGroupRecord>,
}

/// Pure gateway provider & model-routing registry rooted under `<home_dir>/gateway.json`,
/// paired with the standalone encrypted `SecretStore` (`secrets.bin`).
#[derive(Debug)]
pub struct ProviderVault {
    config_path: PathBuf,
    registry: RwLock<PersistedGatewayConfig>,
    config_changed: watch::Sender<()>,
    secrets: Arc<SecretStore>,
}

impl ProviderVault {
    pub fn open(home_dir: impl Into<PathBuf>) -> Result<Self, VaultError> {
        let home_dir = home_dir.into();
        fs::create_dir_all(&home_dir)?;
        let secrets = Arc::new(SecretStore::open(&home_dir)?);
        let config_path = home_dir.join("gateway.json");
        let registry = load_registry(&config_path)?;
        Ok(Self {
            config_path,
            registry: RwLock::new(registry),
            config_changed: watch::channel(()).0,
            secrets,
        })
    }

    #[must_use]
    pub fn secrets(&self) -> &Arc<SecretStore> {
        &self.secrets
    }

    /// Subscribe before reading the initial provider list. Changes may coalesce.
    pub fn subscribe_config_changes(&self) -> watch::Receiver<()> {
        self.config_changed.subscribe()
    }

    /// Disabled providers count too. A lock error must not authorize native inference.
    #[must_use]
    pub fn has_no_providers(&self) -> bool {
        self.registry.read().is_ok_and(|reg| reg.providers.is_empty())
    }

    #[must_use]
    pub fn list_providers(&self) -> Vec<ProviderView> {
        let Ok(reg) = self.registry.read() else {
            return Vec::new();
        };
        let sec = self.secrets.snapshot();
        reg.providers
            .iter()
            .map(|p| {
                let raw_key = sec.get(&p.id);
                ProviderView {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    preset_id: p.preset_id.clone(),
                    protocol: p.protocol,
                    base_url: p.base_url.clone(),
                    enabled: p.enabled,
                    has_api_key: raw_key.is_some_and(|k| !k.is_empty()),
                    api_key_masked: raw_key.filter(|k| !k.is_empty()).map(|k| mask_secret(k)),
                    models: p.models.clone(),
                    default_model: p.default_model.clone(),
                    extra_headers: p.extra_headers.clone(),
                    created_at: p.created_at,
                    updated_at: p.updated_at,
                }
            })
            .collect()
    }

    #[must_use]
    pub fn get_provider(&self, id: &str) -> Option<(ProviderRecord, Option<String>)> {
        let reg = self.registry.read().ok()?;
        let rec = reg.providers.iter().find(|p| p.id == id).cloned()?;
        let key = self.secrets.get(id);
        Some((rec, key))
    }

    pub fn upsert_provider(
        &self,
        mut record: ProviderRecord,
        api_key: Option<String>,
    ) -> Result<ProviderView, VaultError> {
        record.base_url = record.base_url.trim().trim_end_matches('/').to_owned();
        if record.base_url.is_empty()
            || (!record.base_url.starts_with("http://") && !record.base_url.starts_with("https://"))
        {
            return Err(VaultError::Invalid(
                "base_url must start with http:// or https://".to_owned(),
            ));
        }
        if record.name.trim().is_empty() {
            return Err(VaultError::Invalid(
                "provider name cannot be empty".to_owned(),
            ));
        }
        let now = chrono::Utc::now().timestamp();
        record.updated_at = now;
        if record.created_at == 0 {
            record.created_at = now;
        }

        let id = record.id.clone();
        {
            let mut reg = self
                .registry
                .write()
                .map_err(|_| VaultError::Invalid("registry lock poisoned".to_owned()))?;
            if let Some(existing) = reg.providers.iter_mut().find(|p| p.id == id) {
                record.created_at = existing.created_at;
                *existing = record;
            } else {
                reg.providers.push(record);
            }
            save_registry(&self.config_path, &reg)?;

            if let Some(key_val) = api_key {
                self.secrets.set(&id, key_val)?;
            }
        }

        self.config_changed.send_replace(());
        self.list_providers()
            .into_iter()
            .find(|p| p.id == id)
            .ok_or(VaultError::NotFound(id))
    }

    pub fn delete_provider(&self, id: &str) -> Result<bool, VaultError> {
        let removed = {
            let mut reg = self
                .registry
                .write()
                .map_err(|_| VaultError::Invalid("registry lock poisoned".to_owned()))?;
            let before = reg.providers.len();
            reg.providers.retain(|p| p.id != id);
            for grp in &mut reg.routing_groups {
                grp.members.retain(|m| m.provider_id != id);
            }
            save_registry(&self.config_path, &reg)?;
            let _ = self.secrets.delete(id)?;
            reg.providers.len() < before
        };
        if removed {
            self.config_changed.send_replace(());
        }
        Ok(removed)
    }

    #[must_use]
    pub fn list_routing_groups(&self) -> Vec<RoutingGroupRecord> {
        self.registry
            .read()
            .map(|r| r.routing_groups.clone())
            .unwrap_or_default()
    }

    pub fn upsert_routing_group(
        &self,
        group: RoutingGroupRecord,
    ) -> Result<RoutingGroupRecord, VaultError> {
        if group.name.trim().is_empty() {
            return Err(VaultError::Invalid(
                "routing group name cannot be empty".to_owned(),
            ));
        }
        let mut reg = self
            .registry
            .write()
            .map_err(|_| VaultError::Invalid("registry lock poisoned".to_owned()))?;
        if let Some(existing) = reg.routing_groups.iter_mut().find(|g| g.id == group.id) {
            *existing = group.clone();
        } else {
            reg.routing_groups.push(group.clone());
        }
        save_registry(&self.config_path, &reg)?;
        Ok(group)
    }

    pub fn delete_routing_group(&self, id: &str) -> Result<bool, VaultError> {
        let mut reg = self
            .registry
            .write()
            .map_err(|_| VaultError::Invalid("registry lock poisoned".to_owned()))?;
        let before = reg.routing_groups.len();
        reg.routing_groups.retain(|g| g.id != id);
        save_registry(&self.config_path, &reg)?;
        Ok(reg.routing_groups.len() < before)
    }

    /// Resolve a requested model string (`provider_id/model`, `route:group_id/model`, or bare `model`)
    /// into ordered `(ProviderRecord, api_key, upstream_model)` candidates.
    #[must_use]
    pub fn resolve_route(
        &self,
        requested_model: &str,
        hint_target_id: Option<&str>,
    ) -> (
        RoutingStrategy,
        Vec<(ProviderRecord, Option<String>, String)>,
    ) {
        let Ok(reg) = self.registry.read() else {
            return (RoutingStrategy::PriorityOrder, Vec::new());
        };
        let sec = self.secrets.snapshot();

        if let Some(rest) = requested_model.strip_prefix("route:") {
            let (gid, override_model) = match rest.split_once('/') {
                Some((g, m)) => (g, Some(m)),
                None => (rest, None),
            };
            if let Some(grp) = reg.routing_groups.iter().find(|g| g.id == gid) {
                let members = expand_group(grp, override_model, &reg.providers, &sec);
                if !members.is_empty() {
                    return (grp.strategy, members);
                }
            }
        }

        if let Some(hint) = hint_target_id {
            if let Some(gid) = hint.strip_prefix("route:")
                && let Some(grp) = reg.routing_groups.iter().find(|g| g.id == gid)
            {
                let ov = (!requested_model.is_empty()).then_some(requested_model);
                let members = expand_group(grp, ov, &reg.providers, &sec);
                if !members.is_empty() {
                    return (grp.strategy, members);
                }
            }
            if let Some(p) = reg.providers.iter().find(|p| p.enabled && p.id == hint) {
                let upstream_model = strip_provider_prefix(requested_model, &p.id)
                    .or_else(|| (!requested_model.is_empty()).then_some(requested_model))
                    .or(p.default_model.as_deref())
                    .or_else(|| p.models.first().map(String::as_str))
                    .unwrap_or(requested_model)
                    .to_owned();
                return (
                    RoutingStrategy::PriorityOrder,
                    vec![(p.clone(), sec.get(&p.id).cloned(), upstream_model)],
                );
            }
        }

        if let Some((pid, model_rest)) = requested_model.split_once('/')
            && let Some(p) = reg.providers.iter().find(|p| p.enabled && p.id == pid)
        {
            return (
                RoutingStrategy::PriorityOrder,
                vec![(p.clone(), sec.get(&p.id).cloned(), model_rest.to_owned())],
            );
        }

        let mut matched = Vec::new();
        for p in reg.providers.iter().filter(|p| p.enabled) {
            if p.models.iter().any(|m| m == requested_model)
                || p.default_model.as_deref() == Some(requested_model)
            {
                matched.push((
                    p.clone(),
                    sec.get(&p.id).cloned(),
                    requested_model.to_owned(),
                ));
            }
        }
        if !matched.is_empty() {
            return (RoutingStrategy::PriorityOrder, matched);
        }

        let all_enabled: Vec<_> = reg
            .providers
            .iter()
            .filter(|p| p.enabled)
            .map(|p| {
                let mdl = if requested_model.is_empty() {
                    p.default_model
                        .clone()
                        .or_else(|| p.models.first().cloned())
                        .unwrap_or_default()
                } else {
                    requested_model.to_owned()
                };
                (p.clone(), sec.get(&p.id).cloned(), mdl)
            })
            .collect();
        (RoutingStrategy::PriorityOrder, all_enabled)
    }

    // Convenience forwarding to the underlying standalone `SecretStore`
    pub fn set_secret(&self, key: &str, value: String) -> Result<(), VaultError> {
        self.secrets.set(key, value)
    }

    #[must_use]
    pub fn get_secret(&self, key: &str) -> Option<String> {
        self.secrets.get(key)
    }

    #[must_use]
    pub fn has_secret(&self, key: &str) -> bool {
        self.secrets.has(key)
    }

    #[must_use]
    pub fn masked_secret(&self, key: &str) -> Option<String> {
        self.secrets.masked(key)
    }

    pub fn delete_secret(&self, key: &str) -> Result<bool, VaultError> {
        self.secrets.delete(key)
    }

    pub fn delete_secrets_with_prefix(&self, prefix: &str) -> Result<usize, VaultError> {
        self.secrets.delete_with_prefix(prefix)
    }

    #[must_use]
    pub fn list_secret_keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        self.secrets.list_keys_with_prefix(prefix)
    }
}

fn strip_provider_prefix<'a>(model: &'a str, provider_id: &str) -> Option<&'a str> {
    model
        .strip_prefix(provider_id)
        .and_then(|rest| rest.strip_prefix('/'))
        .filter(|m| !m.is_empty())
}

fn expand_group(
    grp: &RoutingGroupRecord,
    override_model: Option<&str>,
    providers: &[ProviderRecord],
    secrets: &HashMap<String, String>,
) -> Vec<(ProviderRecord, Option<String>, String)> {
    let mut out = Vec::new();
    for m in &grp.members {
        if let Some(p) = providers
            .iter()
            .find(|p| p.enabled && p.id == m.provider_id)
        {
            let mdl = m
                .model
                .as_deref()
                .or(override_model)
                .or(p.default_model.as_deref())
                .or_else(|| p.models.first().map(String::as_str))
                .unwrap_or_default()
                .to_owned();
            out.push((p.clone(), secrets.get(&p.id).cloned(), mdl));
        }
    }
    out
}

fn load_registry(path: &Path) -> Result<PersistedGatewayConfig, VaultError> {
    if !path.is_file() {
        return Ok(PersistedGatewayConfig::default());
    }
    let raw = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

fn save_registry(path: &Path, reg: &PersistedGatewayConfig) -> Result<(), VaultError> {
    if path.is_file() {
        let bak = path.with_extension("json.bak");
        let _ = fs::copy(path, bak);
    }
    let json = serde_json::to_string_pretty(reg)?;
    write_atomic(path, &json, true)
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::presets::builtin_presets;

    #[test]
    fn vault_encrypts_secrets_masks_views_and_persists_across_reopen() -> Result<(), VaultError> {
        let dir = tempdir()?;
        {
            let vault = ProviderVault::open(dir.path())?;
            let view = vault.upsert_provider(
                ProviderRecord {
                    id: "ds".to_owned(),
                    name: "DeepSeek".to_owned(),
                    preset_id: Some("deepseek".to_owned()),
                    protocol: WireProtocol::OpenAiChat,
                    base_url: "https://api.deepseek.com/v1/".to_owned(),
                    enabled: true,
                    models: vec!["deepseek-reasoner".to_owned()],
                    default_model: Some("deepseek-reasoner".to_owned()),
                    extra_headers: HashMap::new(),
                    created_at: 0,
                    updated_at: 0,
                },
                Some("sk-super-secret-token-9876".to_owned()),
            )?;
            assert!(view.has_api_key);
            assert_eq!(view.api_key_masked.as_deref(), Some("sk-s••••9876"));
            assert_eq!(view.base_url, "https://api.deepseek.com/v1");

            // Raw secret must never appear in gateway.json or secrets.bin
            let json_raw = fs::read_to_string(dir.path().join("gateway.json"))?;
            assert!(!json_raw.contains("sk-super-secret"));
            let bin_raw = fs::read(dir.path().join("secrets.bin"))?;
            assert!(
                !String::from_utf8_lossy(&bin_raw).contains("sk-super-secret"),
                "ciphertext must not contain plaintext key"
            );
        }

        let reopened = ProviderVault::open(dir.path())?;
        let (rec, secret) = reopened
            .get_provider("ds")
            .ok_or_else(|| VaultError::NotFound("ds".to_owned()))?;
        assert_eq!(rec.name, "DeepSeek");
        assert_eq!(secret.as_deref(), Some("sk-super-secret-token-9876"));
        Ok(())
    }

    #[test]
    fn coding_plan_and_local_presets_and_loopback_detection_work() {
        let presets = builtin_presets();
        for required in [
            "kimi-coding",
            "glm-coding",
            "ark-coding",
            "minimax-coding",
            "ollama",
            "lmstudio",
        ] {
            assert!(
                presets.iter().any(|p| p.id == required),
                "missing preset {required}"
            );
        }
        assert!(is_loopback_url("http://127.0.0.1:11434/v1"));
        assert!(is_loopback_url("http://localhost:1234/v1"));
        assert!(!is_loopback_url("https://api.kimi.com/coding/v1"));
    }
}
