use crate::keychain::{KeychainError, KeychainStore};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    Openrouter,
    Gemini,
    Openai,
    Claude,
    Groq,
    Custom,
}

impl ProviderId {
    pub const ALL: [Self; 6] = [
        Self::Openrouter,
        Self::Gemini,
        Self::Openai,
        Self::Claude,
        Self::Groq,
        Self::Custom,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Openrouter => "openrouter",
            Self::Gemini => "gemini",
            Self::Openai => "openai",
            Self::Claude => "claude",
            Self::Groq => "groq",
            Self::Custom => "custom",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlmSlotConfig {
    pub provider: ProviderId,
    pub model: String,
    #[serde(default)]
    pub base_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ByokPersistedSettings {
    version: u32,
    fast_router: LlmSlotConfig,
    vision_computer_use: LlmSlotConfig,
}

impl Default for ByokPersistedSettings {
    fn default() -> Self {
        Self {
            version: 1,
            fast_router: LlmSlotConfig {
                provider: ProviderId::Openrouter,
                model: "google/gemini-2.5-flash".to_string(),
                base_url: None,
            },
            vision_computer_use: LlmSlotConfig {
                provider: ProviderId::Openrouter,
                model: "anthropic/claude-sonnet-4".to_string(),
                base_url: None,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByokSettingsSnapshot {
    pub fast_router: LlmSlotConfig,
    pub vision_computer_use: LlmSlotConfig,
    pub configured_providers: Vec<ProviderId>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeSlotConfig {
    pub provider: ProviderId,
    pub model: String,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
}

impl fmt::Debug for RuntimeSlotConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeSlotConfig")
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeLlmConfig {
    pub fast_router: RuntimeSlotConfig,
    pub vision_computer_use: RuntimeSlotConfig,
}

impl fmt::Debug for RuntimeLlmConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeLlmConfig")
            .field("fast_router", &self.fast_router)
            .field("vision_computer_use", &self.vision_computer_use)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsError {
    Validation(String),
    Keychain(KeychainError),
    Io(String),
    Serialization(String),
    LockPoisoned,
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(msg) => write!(f, "invalid BYOK settings: {msg}"),
            Self::Keychain(err) => write!(f, "{err}"),
            Self::Io(msg) => write!(f, "settings I/O error: {msg}"),
            Self::Serialization(msg) => write!(f, "settings serialization error: {msg}"),
            Self::LockPoisoned => write!(f, "settings lock poisoned"),
        }
    }
}

impl std::error::Error for SettingsError {}

impl From<KeychainError> for SettingsError {
    fn from(err: KeychainError) -> Self {
        Self::Keychain(err)
    }
}

impl From<SettingsError> for String {
    fn from(err: SettingsError) -> Self {
        err.to_string()
    }
}

fn normalize_and_validate_slot(slot: LlmSlotConfig) -> Result<LlmSlotConfig, SettingsError> {
    let model = slot.model.trim().to_string();
    if model.is_empty() {
        return Err(SettingsError::Validation(
            "model ID cannot be empty".to_string(),
        ));
    }

    let base_url = if slot.provider == ProviderId::Custom {
        slot.base_url
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
    } else {
        None
    };

    if let Some(ref url) = base_url {
        if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(SettingsError::Validation(
                "base_url cannot contain whitespace or control characters".to_string(),
            ));
        }
        let lower = url.to_ascii_lowercase();
        let scheme_len = if lower.starts_with("https://") {
            "https://".len()
        } else if lower.starts_with("http://") {
            "http://".len()
        } else {
            return Err(SettingsError::Validation(
                "base_url must begin with http:// or https://".to_string(),
            ));
        };
        let rest = &url[scheme_len..];
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host = authority.split(':').next().unwrap_or("");
        if host.is_empty() {
            return Err(SettingsError::Validation(
                "base_url must include a non-empty host".to_string(),
            ));
        }
    }

    if slot.provider == ProviderId::Custom && base_url.is_none() {
        return Err(SettingsError::Validation(
            "custom provider requires an http:// or https:// base_url".to_string(),
        ));
    }

    Ok(LlmSlotConfig {
        provider: slot.provider,
        model,
        base_url,
    })
}

fn write_json_atomic(path: &Path, json: &str) -> Result<(), SettingsError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| SettingsError::Io(e.to_string()))?;
        }
    }
    let tmp_path = path.with_extension("json.tmp");
    std::fs::write(&tmp_path, json).map_err(|e| SettingsError::Io(e.to_string()))?;
    std::fs::rename(&tmp_path, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        SettingsError::Io(e.to_string())
    })
}

pub struct ByokSettingsManager {
    config_path: PathBuf,
    keychain: KeychainStore,
    state: Mutex<ByokPersistedSettings>,
    revision: AtomicU64,
}

impl ByokSettingsManager {
    pub fn load_or_default(
        config_path: PathBuf,
        keychain: KeychainStore,
    ) -> Result<Self, SettingsError> {
        let loaded = if config_path.exists() {
            let raw = std::fs::read_to_string(&config_path)
                .map_err(|e| SettingsError::Io(e.to_string()))?;
            let parsed: ByokPersistedSettings = serde_json::from_str(&raw)
                .map_err(|e| SettingsError::Serialization(e.to_string()))?;
            ByokPersistedSettings {
                version: parsed.version,
                fast_router: normalize_and_validate_slot(parsed.fast_router)?,
                vision_computer_use: normalize_and_validate_slot(parsed.vision_computer_use)?,
            }
        } else {
            ByokPersistedSettings::default()
        };

        Ok(Self {
            config_path,
            keychain,
            state: Mutex::new(loaded),
            revision: AtomicU64::new(1),
        })
    }

    fn build_snapshot(&self, settings: &ByokPersistedSettings) -> Result<ByokSettingsSnapshot, SettingsError> {
        let mut configured_providers = Vec::new();
        for provider in ProviderId::ALL {
            if self.keychain.has_api_key(provider.as_str())? {
                configured_providers.push(provider);
            }
        }
        Ok(ByokSettingsSnapshot {
            fast_router: settings.fast_router.clone(),
            vision_computer_use: settings.vision_computer_use.clone(),
            configured_providers,
        })
    }

    pub fn get_snapshot(&self) -> Result<ByokSettingsSnapshot, SettingsError> {
        let guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        self.build_snapshot(&guard)
    }

    pub fn update_slots(
        &self,
        fast_router: LlmSlotConfig,
        vision_computer_use: LlmSlotConfig,
    ) -> Result<ByokSettingsSnapshot, SettingsError> {
        let normalized_fast = normalize_and_validate_slot(fast_router)?;
        let normalized_vision = normalize_and_validate_slot(vision_computer_use)?;

        let mut guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        let next = ByokPersistedSettings {
            version: guard.version,
            fast_router: normalized_fast,
            vision_computer_use: normalized_vision,
        };
        let serialized = serde_json::to_string_pretty(&next)
            .map_err(|e| SettingsError::Serialization(e.to_string()))?;
        write_json_atomic(&self.config_path, &serialized)?;
        *guard = next;
        self.revision.fetch_add(1, Ordering::SeqCst);
        self.build_snapshot(&guard)
    }

    pub fn set_provider_api_key(
        &self,
        provider: ProviderId,
        api_key: &str,
    ) -> Result<ByokSettingsSnapshot, SettingsError> {
        let guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        self.keychain.set_api_key(provider.as_str(), api_key)?;
        self.revision.fetch_add(1, Ordering::SeqCst);
        self.build_snapshot(&guard)
    }

    pub fn remove_provider_api_key(
        &self,
        provider: ProviderId,
    ) -> Result<ByokSettingsSnapshot, SettingsError> {
        let guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        self.keychain.remove_api_key(provider.as_str())?;
        self.revision.fetch_add(1, Ordering::SeqCst);
        self.build_snapshot(&guard)
    }

    pub fn resolve_runtime_config(&self) -> Result<(u64, RuntimeLlmConfig), SettingsError> {
        let guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        let rev = self.revision.load(Ordering::SeqCst);
        let fast_key = self
            .keychain
            .get_api_key(guard.fast_router.provider.as_str())?;
        let vision_key = self
            .keychain
            .get_api_key(guard.vision_computer_use.provider.as_str())?;
        Ok((
            rev,
            RuntimeLlmConfig {
                fast_router: RuntimeSlotConfig {
                    provider: guard.fast_router.provider,
                    model: guard.fast_router.model.clone(),
                    base_url: guard.fast_router.base_url.clone(),
                    api_key: fast_key,
                },
                vision_computer_use: RuntimeSlotConfig {
                    provider: guard.vision_computer_use.provider,
                    model: guard.vision_computer_use.model.clone(),
                    base_url: guard.vision_computer_use.base_url.clone(),
                    api_key: vision_key,
                },
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keychain::test_support::InMemoryKeychainAdapter;
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "ultron-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn new_test_manager(config_path: PathBuf) -> (ByokSettingsManager, KeychainStore) {
        let adapter = Arc::new(InMemoryKeychainAdapter::new());
        let store_for_mgr = KeychainStore::new(adapter.clone());
        let store_for_assert = KeychainStore::new(adapter);
        let mgr =
            ByokSettingsManager::load_or_default(config_path, store_for_mgr).expect("load manager");
        (mgr, store_for_assert)
    }

    #[test]
    fn configure_update_and_remove_api_keys_for_all_six_providers() {
        let dir = unique_temp_dir("keys-all-6");
        let config_path = dir.join("byok_settings.json");
        let (mgr, keychain) = new_test_manager(config_path);

        for provider in ProviderId::ALL {
            let secret = format!("sk-initial-{}", provider.as_str());
            let snap = mgr
                .set_provider_api_key(provider, &secret)
                .expect("set api key");
            assert!(snap.configured_providers.contains(&provider));
            assert_eq!(
                keychain.get_api_key(provider.as_str()).unwrap().as_deref(),
                Some(secret.as_str())
            );
        }

        // Reject blank / whitespace-only keys
        let blank_err = mgr.set_provider_api_key(ProviderId::Openai, "   \t\n ");
        assert!(matches!(blank_err, Err(SettingsError::Keychain(_))));

        // Update existing key
        let updated_snap = mgr
            .set_provider_api_key(ProviderId::Openai, "  sk-rotated-openai  ")
            .expect("rotate api key");
        assert!(updated_snap.configured_providers.contains(&ProviderId::Openai));
        assert_eq!(
            keychain.get_api_key("openai").unwrap().as_deref(),
            Some("sk-rotated-openai")
        );

        // Remove key
        let removed_snap = mgr
            .remove_provider_api_key(ProviderId::Groq)
            .expect("remove groq key");
        assert!(!removed_snap.configured_providers.contains(&ProviderId::Groq));
        assert_eq!(keychain.get_api_key("groq").unwrap(), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dual_slots_persist_to_disk_without_writing_api_keys() {
        let dir = unique_temp_dir("slots-persist");
        let config_path = dir.join("nested").join("byok_settings.json");

        let adapter = Arc::new(InMemoryKeychainAdapter::new());
        let mgr = ByokSettingsManager::load_or_default(
            config_path.clone(),
            KeychainStore::new(adapter.clone()),
        )
        .expect("load manager");

        let fast_secret = "sk-secret-groq-router-999";
        let custom_secret = "sk-secret-custom-vision-888";
        mgr.set_provider_api_key(ProviderId::Groq, fast_secret)
            .expect("save groq key");
        mgr.set_provider_api_key(ProviderId::Custom, custom_secret)
            .expect("save custom key");

        let fast_slot = LlmSlotConfig {
            provider: ProviderId::Groq,
            model: "llama-3.3-70b-versatile".to_string(),
            base_url: None,
        };
        let vision_slot = LlmSlotConfig {
            provider: ProviderId::Custom,
            model: "qwen-vl-max".to_string(),
            base_url: Some("https://llm.internal.example/v1".to_string()),
        };

        let snap = mgr
            .update_slots(fast_slot.clone(), vision_slot.clone())
            .expect("update dual slots");
        assert_eq!(snap.fast_router, fast_slot);
        assert_eq!(snap.vision_computer_use, vision_slot);

        let raw_json = std::fs::read_to_string(&config_path).expect("settings file written");
        assert!(
            !raw_json.contains(fast_secret),
            "settings JSON must never contain fast_router API key"
        );
        assert!(
            !raw_json.contains(custom_secret),
            "settings JSON must never contain vision_computer_use API key"
        );
        assert!(!raw_json.contains("api_key"));

        // Reload in a fresh manager with the same Keychain adapter
        let reloaded = ByokSettingsManager::load_or_default(
            config_path,
            KeychainStore::new(adapter),
        )
        .expect("reload manager");
        let reloaded_snap = reloaded.get_snapshot().expect("snapshot after reload");
        assert_eq!(reloaded_snap.fast_router, fast_slot);
        assert_eq!(reloaded_snap.vision_computer_use, vision_slot);
        assert!(reloaded_snap.configured_providers.contains(&ProviderId::Groq));
        assert!(reloaded_snap.configured_providers.contains(&ProviderId::Custom));

        let (_rev, runtime) = reloaded.resolve_runtime_config().expect("resolve runtime");
        assert_eq!(runtime.fast_router.api_key.as_deref(), Some(fast_secret));
        assert_eq!(
            runtime.vision_computer_use.api_key.as_deref(),
            Some(custom_secret)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_invalid_slot_configurations() {
        let dir = unique_temp_dir("invalid-slots");
        let config_path = dir.join("byok_settings.json");
        let (mgr, _) = new_test_manager(config_path);

        let valid_vision = LlmSlotConfig {
            provider: ProviderId::Openai,
            model: "gpt-4o".to_string(),
            base_url: None,
        };

        // Custom without base_url
        let custom_missing_url = LlmSlotConfig {
            provider: ProviderId::Custom,
            model: "local-model".to_string(),
            base_url: None,
        };
        assert!(matches!(
            mgr.update_slots(custom_missing_url, valid_vision.clone()),
            Err(SettingsError::Validation(_))
        ));

        // Non-http(s) base_url
        let bad_scheme = LlmSlotConfig {
            provider: ProviderId::Custom,
            model: "local-model".to_string(),
            base_url: Some("ftp://bad.example/v1".to_string()),
        };
        assert!(matches!(
            mgr.update_slots(bad_scheme, valid_vision.clone()),
            Err(SettingsError::Validation(_))
        ));

        // Empty model
        let empty_model = LlmSlotConfig {
            provider: ProviderId::Openrouter,
            model: "   ".to_string(),
            base_url: None,
        };
        assert!(matches!(
            mgr.update_slots(empty_model, valid_vision),
            Err(SettingsError::Validation(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn runtime_config_debug_redacts_api_keys() {
        let cfg = RuntimeLlmConfig {
            fast_router: RuntimeSlotConfig {
                provider: ProviderId::Openai,
                model: "gpt-4o-mini".to_string(),
                base_url: None,
                api_key: Some("sk-super-secret-fast-123".to_string()),
            },
            vision_computer_use: RuntimeSlotConfig {
                provider: ProviderId::Claude,
                model: "claude-sonnet-4-20250514".to_string(),
                base_url: None,
                api_key: Some("sk-ant-super-secret-vision-456".to_string()),
            },
        };

        let formatted = format!("{cfg:?}");
        assert!(formatted.contains("[REDACTED]"));
        assert!(!formatted.contains("sk-super-secret-fast-123"));
        assert!(!formatted.contains("sk-ant-super-secret-vision-456"));
    }
}
