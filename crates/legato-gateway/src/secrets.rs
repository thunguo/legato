use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use rand::RngCore;
use zeroize::Zeroize;

use crate::config::VaultError;

/// Mask an API key safely for UI display (`sk-a••••9xyz`).
#[must_use]
pub fn mask_secret(raw: &str) -> String {
    let trimmed = raw.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 6 {
        return "••••••".to_owned();
    }
    let head: String = chars.iter().take(4).collect();
    let tail: String = chars.iter().rev().take(4).rev().collect();
    format!("{head}••••{tail}")
}

/// Thread-safe, standalone ChaCha20-Poly1305 encrypted key-value store backed by
/// `<home_dir>/vault.key` + `<home_dir>/secrets.bin` (0o600 owner-only permissions).
///
/// Shared across namespaces (`gateway:*` provider keys, `mcp:*` env/headers/OAuth tokens)
/// without coupling encryption lifecycle to business registries.
#[derive(Debug)]
pub struct SecretStore {
    secrets_path: PathBuf,
    entries: RwLock<HashMap<String, String>>,
    master_key: [u8; 32],
}

impl SecretStore {
    pub fn open(home_dir: impl AsRef<Path>) -> Result<Self, VaultError> {
        let home = home_dir.as_ref();
        fs::create_dir_all(home)?;
        let master_key = load_or_create_master_key(&home.join("vault.key"))?;
        let secrets_path = home.join("secrets.bin");
        let entries = load_secrets(&secrets_path, &master_key)?;
        Ok(Self {
            secrets_path,
            entries: RwLock::new(entries),
            master_key,
        })
    }

    /// Store or update a secret under `key`. Passing a blank string deletes the key cleanly.
    pub fn set(&self, key: &str, mut value: String) -> Result<(), VaultError> {
        let trimmed = value.trim().to_owned();
        value.zeroize();
        let mut guard = self
            .entries
            .write()
            .map_err(|_| VaultError::Invalid("secret store lock poisoned".to_owned()))?;
        if trimmed.is_empty() {
            guard.remove(key);
        } else {
            guard.insert(key.to_owned(), trimmed);
        }
        save_secrets(&self.secrets_path, &guard, &self.master_key)
    }

    #[must_use]
    pub fn get(&self, key: &str) -> Option<String> {
        self.entries.read().ok()?.get(key).cloned()
    }

    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.entries
            .read()
            .ok()
            .and_then(|s| s.get(key).map(|v| !v.is_empty()))
            .unwrap_or(false)
    }

    #[must_use]
    pub fn masked(&self, key: &str) -> Option<String> {
        self.get(key)
            .filter(|v| !v.is_empty())
            .map(|v| mask_secret(&v))
    }

    pub fn delete(&self, key: &str) -> Result<bool, VaultError> {
        let mut guard = self
            .entries
            .write()
            .map_err(|_| VaultError::Invalid("secret store lock poisoned".to_owned()))?;
        let removed = guard.remove(key).is_some();
        if removed {
            save_secrets(&self.secrets_path, &guard, &self.master_key)?;
        }
        Ok(removed)
    }

    pub fn delete_with_prefix(&self, prefix: &str) -> Result<usize, VaultError> {
        let mut guard = self
            .entries
            .write()
            .map_err(|_| VaultError::Invalid("secret store lock poisoned".to_owned()))?;
        let before = guard.len();
        guard.retain(|k, _| !k.starts_with(prefix));
        let removed = before.saturating_sub(guard.len());
        if removed > 0 {
            save_secrets(&self.secrets_path, &guard, &self.master_key)?;
        }
        Ok(removed)
    }

    #[must_use]
    pub fn list_keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        let mut keys: Vec<String> = self
            .entries
            .read()
            .map(|s| {
                s.keys()
                    .filter(|k| k.starts_with(prefix))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        keys.sort();
        keys
    }

    #[must_use]
    pub(crate) fn snapshot(&self) -> HashMap<String, String> {
        self.entries.read().map(|g| g.clone()).unwrap_or_default()
    }
}

pub(crate) fn write_atomic(path: &Path, content: &str, owner_only: bool) -> Result<(), VaultError> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, content)?;
    if owner_only {
        set_owner_only_perms(&tmp);
    }
    fs::rename(&tmp, path)?;
    if owner_only {
        set_owner_only_perms(path);
    }
    Ok(())
}

fn load_or_create_master_key(path: &Path) -> Result<[u8; 32], VaultError> {
    if path.is_file() {
        let encoded = fs::read_to_string(path)?;
        let decoded = STANDARD
            .decode(encoded.trim())
            .map_err(|e| VaultError::Crypto(e.to_string()))?;
        if decoded.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&decoded);
            return Ok(key);
        }
    }
    let mut key = [0u8; 32];
    rand::rng().fill_bytes(&mut key);
    let encoded = STANDARD.encode(key);
    write_atomic(path, &encoded, true)?;
    Ok(key)
}

fn load_secrets(path: &Path, master_key: &[u8; 32]) -> Result<HashMap<String, String>, VaultError> {
    if !path.is_file() {
        return Ok(HashMap::new());
    }
    let blob = fs::read(path)?;
    if blob.len() < 13 {
        return Err(VaultError::Crypto("corrupt secret store blob".to_owned()));
    }
    let cipher = ChaCha20Poly1305::new(&Key::from(*master_key));
    let nonce_arr: [u8; 12] = blob[..12]
        .try_into()
        .map_err(|_| VaultError::Crypto("invalid nonce length".to_owned()))?;
    let nonce = Nonce::from(nonce_arr);
    let mut plaintext = cipher
        .decrypt(&nonce, &blob[12..])
        .map_err(|_| VaultError::Crypto("secret store decryption failed".to_owned()))?;
    let parsed: HashMap<String, String> = serde_json::from_slice(&plaintext)?;
    plaintext.zeroize();
    Ok(parsed)
}

fn save_secrets(
    path: &Path,
    secrets: &HashMap<String, String>,
    master_key: &[u8; 32],
) -> Result<(), VaultError> {
    let mut plaintext = serde_json::to_vec(secrets)?;
    let cipher = ChaCha20Poly1305::new(&Key::from(*master_key));
    let mut nonce_bytes = [0u8; 12];
    rand::rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from(nonce_bytes);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_slice())
        .map_err(|_| VaultError::Crypto("secret store encryption failed".to_owned()))?;
    plaintext.zeroize();

    let mut blob = Vec::with_capacity(12 + ciphertext.len());
    blob.extend_from_slice(&nonce_bytes);
    blob.extend_from_slice(&ciphertext);

    let tmp = path.with_extension("bin.tmp");
    fs::write(&tmp, &blob)?;
    set_owner_only_perms(&tmp);
    fs::rename(&tmp, path)?;
    set_owner_only_perms(path);
    Ok(())
}

#[cfg(unix)]
fn set_owner_only_perms(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn set_owner_only_perms(_path: &Path) {}
