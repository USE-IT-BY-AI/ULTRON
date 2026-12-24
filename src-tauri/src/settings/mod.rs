pub mod audit;
pub mod crash_report;
pub mod credentials;
pub mod tcc;
pub mod updater;

use crate::audio::voiceprint::{
    validate_voiceprint_thresholds, DEFAULT_STANDARD_THRESHOLD, DEFAULT_STRICT_THRESHOLD,
};
use crate::keychain::{KeychainError, KeychainStore};
use crate::safety::{normalize_kill_switch_hotkey, CategoryLocks, DEFAULT_KILL_SWITCH_HOTKEY};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

pub const DEFAULT_SESSION_TIMEOUT_SECONDS: u64 = 300;
pub const MIN_SESSION_TIMEOUT_SECONDS: u64 = 1;
pub const MAX_SESSION_TIMEOUT_SECONDS: u64 = 86_400;
pub const DEFAULT_COMPUTER_USE_STEP_LIMIT: u32 = 25;
pub const MIN_COMPUTER_USE_STEP_LIMIT: u32 = 5;
pub const MAX_COMPUTER_USE_STEP_LIMIT: u32 = 100;

fn default_session_timeout_seconds() -> u64 {
    DEFAULT_SESSION_TIMEOUT_SECONDS
}

fn default_computer_use_step_limit() -> u32 {
    DEFAULT_COMPUTER_USE_STEP_LIMIT
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiKeyProvider {
    Openrouter,
    Gemini,
    Openai,
    Claude,
    Groq,
    Custom,
    Elevenlabs,
}

impl ApiKeyProvider {
    pub const ALL: [Self; 7] = [
        Self::Openrouter,
        Self::Gemini,
        Self::Openai,
        Self::Claude,
        Self::Groq,
        Self::Custom,
        Self::Elevenlabs,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Openrouter => "openrouter",
            Self::Gemini => "gemini",
            Self::Openai => "openai",
            Self::Claude => "claude",
            Self::Groq => "groq",
            Self::Custom => "custom",
            Self::Elevenlabs => "elevenlabs",
        }
    }
}

impl From<ProviderId> for ApiKeyProvider {
    fn from(provider: ProviderId) -> Self {
        match provider {
            ProviderId::Openrouter => Self::Openrouter,
            ProviderId::Gemini => Self::Gemini,
            ProviderId::Openai => Self::Openai,
            ProviderId::Claude => Self::Claude,
            ProviderId::Groq => Self::Groq,
            ProviderId::Custom => Self::Custom,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SttProviderId {
    Groq,
    Openai,
}

impl SttProviderId {
    pub fn as_key_provider(self) -> ApiKeyProvider {
        match self {
            Self::Groq => ApiKeyProvider::Groq,
            Self::Openai => ApiKeyProvider::Openai,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SttConfig {
    pub provider: SttProviderId,
    pub model: String,
}

impl Default for SttConfig {
    fn default() -> Self {
        Self {
            provider: SttProviderId::Groq,
            model: "whisper-large-v3-turbo".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TtsProviderId {
    Piper,
    OpenaiTts,
    Elevenlabs,
}

impl TtsProviderId {
    pub fn as_key_provider(self) -> Option<ApiKeyProvider> {
        match self {
            Self::Piper => None,
            Self::OpenaiTts => Some(ApiKeyProvider::Openai),
            Self::Elevenlabs => Some(ApiKeyProvider::Elevenlabs),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TtsConfig {
    pub provider: TtsProviderId,
    pub voice: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

impl Default for TtsConfig {
    fn default() -> Self {
        Self {
            provider: TtsProviderId::Piper,
            voice: "auto".to_string(),
            model: None,
            base_url: None,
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

fn default_standard_threshold() -> f32 {
    DEFAULT_STANDARD_THRESHOLD
}

fn default_strict_threshold() -> f32 {
    DEFAULT_STRICT_THRESHOLD
}

fn default_kill_switch_hotkey() -> String {
    DEFAULT_KILL_SWITCH_HOTKEY.to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ByokPersistedSettings {
    version: u32,
    fast_router: LlmSlotConfig,
    vision_computer_use: LlmSlotConfig,
    #[serde(default)]
    stt: SttConfig,
    #[serde(default)]
    tts: TtsConfig,
    #[serde(default)]
    category_locks: CategoryLocks,
    #[serde(default)]
    touch_id_enabled: bool,
    #[serde(default)]
    custom_sensitive_keywords: Vec<String>,
    #[serde(default = "default_standard_threshold")]
    standard_threshold: f32,
    #[serde(default = "default_strict_threshold")]
    strict_threshold: f32,
    #[serde(default = "default_kill_switch_hotkey")]
    kill_switch_hotkey: String,
    #[serde(default = "default_computer_use_step_limit")]
    computer_use_step_limit: u32,
    #[serde(default = "default_session_timeout_seconds")]
    session_timeout_seconds: u64,
    #[serde(default)]
    onboarding_completed: bool,
    #[serde(default)]
    screen_privacy_acknowledged: bool,
    #[serde(default)]
    screen_recording_reauth_required: bool,
    #[serde(default)]
    crash_reporting_enabled: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnboardingSettingsSnapshot {
    pub onboarding_completed: bool,
    pub screen_privacy_acknowledged: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SafetySettingsSnapshot {
    pub category_locks: CategoryLocks,
    pub touch_id_enabled: bool,
    #[serde(default)]
    pub custom_sensitive_keywords: Vec<String>,
    #[serde(default = "default_standard_threshold")]
    pub standard_threshold: f32,
    #[serde(default = "default_strict_threshold")]
    pub strict_threshold: f32,
    #[serde(default = "default_kill_switch_hotkey")]
    pub kill_switch_hotkey: String,
    #[serde(default = "default_computer_use_step_limit")]
    pub computer_use_step_limit: u32,
}

impl Default for SafetySettingsSnapshot {
    fn default() -> Self {
        Self {
            category_locks: CategoryLocks::default(),
            touch_id_enabled: false,
            custom_sensitive_keywords: Vec::new(),
            standard_threshold: DEFAULT_STANDARD_THRESHOLD,
            strict_threshold: DEFAULT_STRICT_THRESHOLD,
            kill_switch_hotkey: DEFAULT_KILL_SWITCH_HOTKEY.to_string(),
            computer_use_step_limit: DEFAULT_COMPUTER_USE_STEP_LIMIT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySettingsSnapshot {
    pub session_timeout_seconds: u64,
}

impl Default for MemorySettingsSnapshot {
    fn default() -> Self {
        Self {
            session_timeout_seconds: DEFAULT_SESSION_TIMEOUT_SECONDS,
        }
    }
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
            stt: SttConfig::default(),
            tts: TtsConfig::default(),
            category_locks: CategoryLocks::default(),
            touch_id_enabled: false,
            custom_sensitive_keywords: Vec::new(),
            standard_threshold: DEFAULT_STANDARD_THRESHOLD,
            strict_threshold: DEFAULT_STRICT_THRESHOLD,
            kill_switch_hotkey: DEFAULT_KILL_SWITCH_HOTKEY.to_string(),
            computer_use_step_limit: DEFAULT_COMPUTER_USE_STEP_LIMIT,
            session_timeout_seconds: DEFAULT_SESSION_TIMEOUT_SECONDS,
            onboarding_completed: false,
            screen_privacy_acknowledged: false,
            screen_recording_reauth_required: false,
            crash_reporting_enabled: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByokSettingsSnapshot {
    pub fast_router: LlmSlotConfig,
    pub vision_computer_use: LlmSlotConfig,
    pub stt: SttConfig,
    pub tts: TtsConfig,
    pub configured_providers: Vec<ApiKeyProvider>,
}

fn redacted_secret(secret: &Option<String>) -> Option<&'static str> {
    secret.as_ref().map(|_| "[REDACTED]")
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
            .field("api_key", &redacted_secret(&self.api_key))
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeSttConfig {
    pub provider: SttProviderId,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
}

impl fmt::Debug for RuntimeSttConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeSttConfig")
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("api_key", &redacted_secret(&self.api_key))
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeTtsConfig {
    pub provider: TtsProviderId,
    pub voice: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
}

impl fmt::Debug for RuntimeTtsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeTtsConfig")
            .field("provider", &self.provider)
            .field("voice", &self.voice)
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("api_key", &redacted_secret(&self.api_key))
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeConfig {
    pub fast_router: RuntimeSlotConfig,
    pub vision_computer_use: RuntimeSlotConfig,
    pub stt: RuntimeSttConfig,
    pub tts: RuntimeTtsConfig,
    #[serde(default = "default_session_timeout_seconds")]
    pub session_timeout_seconds: u64,
    #[serde(default = "default_computer_use_step_limit")]
    pub computer_use_step_limit: u32,
}

impl fmt::Debug for RuntimeConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeConfig")
            .field("fast_router", &self.fast_router)
            .field("vision_computer_use", &self.vision_computer_use)
            .field("stt", &self.stt)
            .field("tts", &self.tts)
            .field("session_timeout_seconds", &self.session_timeout_seconds)
            .field("computer_use_step_limit", &self.computer_use_step_limit)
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

fn normalize_and_validate_stt(stt: SttConfig) -> Result<SttConfig, SettingsError> {
    let model = stt.model.trim().to_string();
    if model.is_empty() {
        return Err(SettingsError::Validation(
            "STT model ID cannot be empty".to_string(),
        ));
    }
    Ok(SttConfig {
        provider: stt.provider,
        model,
    })
}

fn normalize_and_validate_tts(tts: TtsConfig) -> Result<TtsConfig, SettingsError> {
    let voice = tts.voice.trim().to_string();
    let normalized_voice = if voice.is_empty() {
        if tts.provider == TtsProviderId::Piper {
            "auto".to_string()
        } else {
            return Err(SettingsError::Validation(
                "Cloud TTS voice ID cannot be empty".to_string(),
            ));
        }
    } else {
        voice
    };
    let model = if tts.provider == TtsProviderId::Piper {
        None
    } else {
        tts.model
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
    };
    let base_url = if tts.provider == TtsProviderId::Piper {
        None
    } else {
        match tts
            .base_url
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
        {
            Some(url) => {
                credentials::validate_endpoint_url_strict(&url)
                    .map_err(SettingsError::Validation)?;
                Some(url)
            }
            None => None,
        }
    };

    Ok(TtsConfig {
        provider: tts.provider,
        voice: normalized_voice,
        model,
        base_url,
    })
}

fn normalize_and_validate_session_timeout(seconds: u64) -> Result<u64, SettingsError> {
    if !(MIN_SESSION_TIMEOUT_SECONDS..=MAX_SESSION_TIMEOUT_SECONDS).contains(&seconds) {
        return Err(SettingsError::Validation(format!(
            "Session timeout must be between {MIN_SESSION_TIMEOUT_SECONDS} and {MAX_SESSION_TIMEOUT_SECONDS} seconds"
        )));
    }
    Ok(seconds)
}

pub fn normalize_and_validate_safety(
    safety: SafetySettingsSnapshot,
) -> Result<SafetySettingsSnapshot, SettingsError> {
    validate_voiceprint_thresholds(safety.standard_threshold, safety.strict_threshold)
        .map_err(SettingsError::Validation)?;

    let kill_switch_hotkey =
        normalize_kill_switch_hotkey(&safety.kill_switch_hotkey).map_err(SettingsError::Validation)?;

    let mut custom_sensitive_keywords = Vec::new();
    for raw in safety.custom_sensitive_keywords {
        if raw.chars().any(char::is_control) {
            return Err(SettingsError::Validation(
                "custom sensitive keywords cannot contain control characters".to_string(),
            ));
        }
        let cleaned = raw.trim().to_lowercase();
        if !cleaned.is_empty() && !custom_sensitive_keywords.contains(&cleaned) {
            custom_sensitive_keywords.push(cleaned);
        }
    }

    if !(MIN_COMPUTER_USE_STEP_LIMIT..=MAX_COMPUTER_USE_STEP_LIMIT)
        .contains(&safety.computer_use_step_limit)
    {
        return Err(SettingsError::Validation(format!(
            "Computer Use Step Limit must be between {MIN_COMPUTER_USE_STEP_LIMIT} and {MAX_COMPUTER_USE_STEP_LIMIT}"
        )));
    }

    Ok(SafetySettingsSnapshot {
        category_locks: safety.category_locks,
        touch_id_enabled: safety.touch_id_enabled,
        custom_sensitive_keywords,
        standard_threshold: safety.standard_threshold,
        strict_threshold: safety.strict_threshold,
        kill_switch_hotkey,
        computer_use_step_limit: safety.computer_use_step_limit,
    })
}

pub(crate) fn write_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let existed = dir.exists();
        if !existed {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        let is_app_owned_dir = dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| {
                let lower = n.to_ascii_lowercase();
                lower == "ultron" || lower == "com.ultron.assistant"
            });
        // Never chmod shared pre-existing system directories such as /tmp or macOS temp roots.
        if !existed || is_app_owned_dir {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

pub(crate) fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "refusing to write through symlink",
                ));
            }
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(bytes)?;
        file.flush()?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let mut file = std::fs::File::create(path)?;
        file.write_all(bytes)?;
        file.flush()
    }
}

fn write_json_atomic(path: &Path, json: &str) -> Result<(), SettingsError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            write_private_dir(parent).map_err(|e| SettingsError::Io(e.to_string()))?;
        }
    }
    let tmp_path = path.with_extension("json.tmp");
    write_private_file(&tmp_path, json.as_bytes()).map_err(|e| SettingsError::Io(e.to_string()))?;
    std::fs::rename(&tmp_path, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        SettingsError::Io(e.to_string())
    })
}

pub struct ByokSettingsManager {
    config_path: PathBuf,
    keychain: KeychainStore,
    state: Mutex<ByokPersistedSettings>,
    cached_known_secrets: Mutex<Vec<String>>,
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
            let validated_safety = normalize_and_validate_safety(SafetySettingsSnapshot {
                category_locks: parsed.category_locks,
                touch_id_enabled: parsed.touch_id_enabled,
                custom_sensitive_keywords: parsed.custom_sensitive_keywords,
                standard_threshold: parsed.standard_threshold,
                strict_threshold: parsed.strict_threshold,
                kill_switch_hotkey: parsed.kill_switch_hotkey,
                computer_use_step_limit: parsed.computer_use_step_limit,
            })?;
            ByokPersistedSettings {
                version: parsed.version,
                fast_router: normalize_and_validate_slot(parsed.fast_router)?,
                vision_computer_use: normalize_and_validate_slot(parsed.vision_computer_use)?,
                stt: normalize_and_validate_stt(parsed.stt)?,
                tts: normalize_and_validate_tts(parsed.tts)?,
                category_locks: validated_safety.category_locks,
                touch_id_enabled: validated_safety.touch_id_enabled,
                custom_sensitive_keywords: validated_safety.custom_sensitive_keywords,
                standard_threshold: validated_safety.standard_threshold,
                strict_threshold: validated_safety.strict_threshold,
                kill_switch_hotkey: validated_safety.kill_switch_hotkey,
                computer_use_step_limit: validated_safety.computer_use_step_limit,
                session_timeout_seconds: normalize_and_validate_session_timeout(
                    parsed.session_timeout_seconds,
                )?,
                onboarding_completed: parsed.onboarding_completed,
                screen_privacy_acknowledged: parsed.screen_privacy_acknowledged,
                screen_recording_reauth_required: parsed.screen_recording_reauth_required,
                crash_reporting_enabled: parsed.crash_reporting_enabled,
            }
        } else {
            ByokPersistedSettings::default()
        };

        let initial_secrets = Self::collect_keychain_secrets(&keychain);
        Ok(Self {
            config_path,
            keychain,
            state: Mutex::new(loaded),
            cached_known_secrets: Mutex::new(initial_secrets),
            revision: AtomicU64::new(1),
        })
    }

    fn collect_keychain_secrets(keychain: &KeychainStore) -> Vec<String> {
        let mut secrets = Vec::new();
        for provider in ApiKeyProvider::ALL {
            if let Ok(Some(val)) = keychain.get_api_key(provider.as_str()) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    secrets.push(trimmed.to_string());
                }
            }
        }
        secrets
    }

    fn refresh_cached_secrets(&self) {
        let fresh = Self::collect_keychain_secrets(&self.keychain);
        if let Ok(mut guard) = self.cached_known_secrets.lock() {
            *guard = fresh;
        }
    }

    /// Returns a best-effort in-memory snapshot of configured Keychain secrets for
    /// crash-report scrubbing without locking blocking Keychain calls inside a panic hook.
    pub fn known_api_keys_snapshot_nonblocking(&self) -> Vec<String> {
        self.cached_known_secrets
            .try_lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    fn build_snapshot(&self, settings: &ByokPersistedSettings) -> Result<ByokSettingsSnapshot, SettingsError> {
        let mut configured_providers = Vec::new();
        for provider in ApiKeyProvider::ALL {
            if self.keychain.has_api_key(provider.as_str())? {
                configured_providers.push(provider);
            }
        }
        Ok(ByokSettingsSnapshot {
            fast_router: settings.fast_router.clone(),
            vision_computer_use: settings.vision_computer_use.clone(),
            stt: settings.stt.clone(),
            tts: settings.tts.clone(),
            configured_providers,
        })
    }

    fn persist_settings(
        &self,
        guard: &mut ByokPersistedSettings,
        next: ByokPersistedSettings,
    ) -> Result<(), SettingsError> {
        let serialized = serde_json::to_string_pretty(&next)
            .map_err(|e| SettingsError::Serialization(e.to_string()))?;
        write_json_atomic(&self.config_path, &serialized)?;
        *guard = next;
        self.revision.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn persist_and_snapshot(
        &self,
        guard: &mut ByokPersistedSettings,
        next: ByokPersistedSettings,
    ) -> Result<ByokSettingsSnapshot, SettingsError> {
        self.persist_settings(guard, next)?;
        self.build_snapshot(guard)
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
            fast_router: normalized_fast,
            vision_computer_use: normalized_vision,
            ..guard.clone()
        };
        self.persist_and_snapshot(&mut guard, next)
    }

    pub fn update_speech(
        &self,
        stt: SttConfig,
        tts: TtsConfig,
    ) -> Result<ByokSettingsSnapshot, SettingsError> {
        let normalized_stt = normalize_and_validate_stt(stt)?;
        let normalized_tts = normalize_and_validate_tts(tts)?;

        let mut guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        let next = ByokPersistedSettings {
            stt: normalized_stt,
            tts: normalized_tts,
            ..guard.clone()
        };
        self.persist_and_snapshot(&mut guard, next)
    }

    pub fn validate_safety_settings(
        &self,
        safety: SafetySettingsSnapshot,
    ) -> Result<SafetySettingsSnapshot, SettingsError> {
        normalize_and_validate_safety(safety)
    }

    pub fn get_safety_settings(&self) -> Result<SafetySettingsSnapshot, SettingsError> {
        let guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        Ok(SafetySettingsSnapshot {
            category_locks: guard.category_locks.clone(),
            touch_id_enabled: guard.touch_id_enabled,
            custom_sensitive_keywords: guard.custom_sensitive_keywords.clone(),
            standard_threshold: guard.standard_threshold,
            strict_threshold: guard.strict_threshold,
            kill_switch_hotkey: guard.kill_switch_hotkey.clone(),
            computer_use_step_limit: guard.computer_use_step_limit,
        })
    }

    pub fn update_safety_settings(
        &self,
        safety: SafetySettingsSnapshot,
    ) -> Result<SafetySettingsSnapshot, SettingsError> {
        let normalized = normalize_and_validate_safety(safety)?;
        let mut guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        let next = ByokPersistedSettings {
            category_locks: normalized.category_locks.clone(),
            touch_id_enabled: normalized.touch_id_enabled,
            custom_sensitive_keywords: normalized.custom_sensitive_keywords.clone(),
            standard_threshold: normalized.standard_threshold,
            strict_threshold: normalized.strict_threshold,
            kill_switch_hotkey: normalized.kill_switch_hotkey.clone(),
            computer_use_step_limit: normalized.computer_use_step_limit,
            ..guard.clone()
        };
        self.persist_settings(&mut guard, next)?;
        Ok(normalized)
    }

    pub fn get_memory_settings(&self) -> Result<MemorySettingsSnapshot, SettingsError> {
        let guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        Ok(MemorySettingsSnapshot {
            session_timeout_seconds: guard.session_timeout_seconds,
        })
    }

    pub fn update_memory_settings(
        &self,
        memory: MemorySettingsSnapshot,
    ) -> Result<MemorySettingsSnapshot, SettingsError> {
        let timeout = normalize_and_validate_session_timeout(memory.session_timeout_seconds)?;
        let mut guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        let next = ByokPersistedSettings {
            session_timeout_seconds: timeout,
            ..guard.clone()
        };
        self.persist_settings(&mut guard, next)?;
        Ok(MemorySettingsSnapshot {
            session_timeout_seconds: timeout,
        })
    }

    pub fn get_onboarding_settings(&self) -> Result<OnboardingSettingsSnapshot, SettingsError> {
        let guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        Ok(OnboardingSettingsSnapshot {
            onboarding_completed: guard.onboarding_completed,
            screen_privacy_acknowledged: guard.screen_privacy_acknowledged,
        })
    }

    pub fn get_privacy_settings(
        &self,
    ) -> Result<crash_report::PrivacySettingsSnapshot, SettingsError> {
        let guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        Ok(crash_report::PrivacySettingsSnapshot {
            crash_reporting_enabled: guard.crash_reporting_enabled,
            default_telemetry_enabled: false,
        })
    }

    pub fn update_privacy_settings(
        &self,
        crash_reporting_enabled: bool,
    ) -> Result<crash_report::PrivacySettingsSnapshot, SettingsError> {
        let mut guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        let next = ByokPersistedSettings {
            crash_reporting_enabled,
            ..guard.clone()
        };
        self.persist_settings(&mut guard, next)?;
        Ok(crash_report::PrivacySettingsSnapshot {
            crash_reporting_enabled: guard.crash_reporting_enabled,
            default_telemetry_enabled: false,
        })
    }

    pub fn set_screen_privacy_acknowledged(
        &self,
        acknowledged: bool,
    ) -> Result<OnboardingSettingsSnapshot, SettingsError> {
        let mut guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        let next = ByokPersistedSettings {
            screen_privacy_acknowledged: acknowledged,
            onboarding_completed: if acknowledged {
                guard.onboarding_completed
            } else {
                false
            },
            ..guard.clone()
        };
        self.persist_settings(&mut guard, next)?;
        Ok(OnboardingSettingsSnapshot {
            onboarding_completed: guard.onboarding_completed,
            screen_privacy_acknowledged: guard.screen_privacy_acknowledged,
        })
    }

    pub fn is_screen_recording_reauth_required(&self) -> Result<bool, SettingsError> {
        let guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        Ok(guard.screen_recording_reauth_required)
    }

    pub fn set_screen_recording_reauth_required(&self, required: bool) -> Result<(), SettingsError> {
        let mut guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        if guard.screen_recording_reauth_required == required {
            return Ok(());
        }
        let next = ByokPersistedSettings {
            screen_recording_reauth_required: required,
            ..guard.clone()
        };
        self.persist_settings(&mut guard, next)
    }

    pub fn complete_onboarding(
        &self,
        screen_privacy_acknowledged: bool,
        credentials_validated: bool,
    ) -> Result<OnboardingSettingsSnapshot, SettingsError> {
        if !screen_privacy_acknowledged {
            return Err(SettingsError::Validation(
                "You must acknowledge the Screen Privacy disclosure before completing Onboarding."
                    .to_string(),
            ));
        }
        if !credentials_validated {
            return Err(SettingsError::Validation(
                "Please validate your BYOK API keys before completing Onboarding.".to_string(),
            ));
        }
        let mut guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        let next = ByokPersistedSettings {
            onboarding_completed: true,
            screen_privacy_acknowledged: true,
            ..guard.clone()
        };
        self.persist_settings(&mut guard, next)?;
        Ok(OnboardingSettingsSnapshot {
            onboarding_completed: true,
            screen_privacy_acknowledged: true,
        })
    }

    pub fn set_provider_api_key(
        &self,
        provider: impl Into<ApiKeyProvider>,
        api_key: &str,
    ) -> Result<ByokSettingsSnapshot, SettingsError> {
        let key_provider = provider.into();
        let guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        self.keychain.set_api_key(key_provider.as_str(), api_key)?;
        self.refresh_cached_secrets();
        self.revision.fetch_add(1, Ordering::SeqCst);
        self.build_snapshot(&guard)
    }

    pub fn remove_provider_api_key(
        &self,
        provider: impl Into<ApiKeyProvider>,
    ) -> Result<ByokSettingsSnapshot, SettingsError> {
        let key_provider = provider.into();
        let guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        self.keychain.remove_api_key(key_provider.as_str())?;
        self.refresh_cached_secrets();
        self.revision.fetch_add(1, Ordering::SeqCst);
        self.build_snapshot(&guard)
    }

    pub fn resolve_runtime_config(&self) -> Result<(u64, RuntimeConfig), SettingsError> {
        let guard = self.state.lock().map_err(|_| SettingsError::LockPoisoned)?;
        let rev = self.revision.load(Ordering::SeqCst);
        let fast_key = self
            .keychain
            .get_api_key(guard.fast_router.provider.as_str())?;
        let vision_key = self
            .keychain
            .get_api_key(guard.vision_computer_use.provider.as_str())?;
        let stt_key = self
            .keychain
            .get_api_key(guard.stt.provider.as_key_provider().as_str())?;
        let tts_key = match guard.tts.provider.as_key_provider() {
            Some(key_provider) => self.keychain.get_api_key(key_provider.as_str())?,
            None => None,
        };
        Ok((
            rev,
            RuntimeConfig {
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
                stt: RuntimeSttConfig {
                    provider: guard.stt.provider,
                    model: guard.stt.model.clone(),
                    base_url: None,
                    api_key: stt_key,
                },
                tts: RuntimeTtsConfig {
                    provider: guard.tts.provider,
                    voice: guard.tts.voice.clone(),
                    model: guard.tts.model.clone(),
                    base_url: guard.tts.base_url.clone(),
                    api_key: tts_key,
                },
                session_timeout_seconds: guard.session_timeout_seconds,
                computer_use_step_limit: guard.computer_use_step_limit,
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

        for provider in ApiKeyProvider::ALL {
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
        assert!(updated_snap.configured_providers.contains(&ApiKeyProvider::Openai));
        assert_eq!(
            keychain.get_api_key("openai").unwrap().as_deref(),
            Some("sk-rotated-openai")
        );

        // Remove key
        let removed_snap = mgr
            .remove_provider_api_key(ApiKeyProvider::Elevenlabs)
            .expect("remove elevenlabs key");
        assert!(!removed_snap
            .configured_providers
            .contains(&ApiKeyProvider::Elevenlabs));
        assert_eq!(keychain.get_api_key("elevenlabs").unwrap(), None);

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
        assert!(reloaded_snap
            .configured_providers
            .contains(&ApiKeyProvider::Groq));
        assert!(reloaded_snap
            .configured_providers
            .contains(&ApiKeyProvider::Custom));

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
    fn speech_settings_persist_without_keys_and_load_legacy_json() {
        let dir = unique_temp_dir("speech-persist");
        let config_path = dir.join("byok_settings.json");

        // Legacy Issue #15 JSON without `stt` or `tts` keys loads cleanly with offline Piper default
        std::fs::write(
            &config_path,
            r#"{
  "version": 1,
  "fast_router": { "provider": "openrouter", "model": "google/gemini-2.5-flash", "base_url": null },
  "vision_computer_use": { "provider": "openrouter", "model": "anthropic/claude-sonnet-4", "base_url": null }
}"#,
        )
        .unwrap();

        let adapter = Arc::new(InMemoryKeychainAdapter::new());
        let mgr = ByokSettingsManager::load_or_default(
            config_path.clone(),
            KeychainStore::new(adapter.clone()),
        )
        .expect("load legacy json");
        let initial = mgr.get_snapshot().expect("snapshot");
        assert_eq!(initial.stt.provider, SttProviderId::Groq);
        assert_eq!(initial.stt.model, "whisper-large-v3-turbo");
        assert_eq!(initial.tts.provider, TtsProviderId::Piper);
        assert_eq!(initial.tts.voice, "auto");

        // Configure STT (OpenAI Whisper) + Cloud TTS (ElevenLabs) and Keychain keys
        let stt_secret = "sk-openai-stt-and-tts";
        let el_secret = "el-secret-key-123";
        mgr.set_provider_api_key(ApiKeyProvider::Openai, stt_secret)
            .expect("set openai key");
        mgr.set_provider_api_key(ApiKeyProvider::Elevenlabs, el_secret)
            .expect("set elevenlabs key");

        let next_stt = SttConfig {
            provider: SttProviderId::Openai,
            model: "whisper-large-v3-turbo".to_string(),
        };
        let next_tts = TtsConfig {
            provider: TtsProviderId::Elevenlabs,
            voice: "voice-123".to_string(),
            model: Some("eleven_multilingual_v2".to_string()),
            base_url: None,
        };
        let updated = mgr
            .update_speech(next_stt.clone(), next_tts.clone())
            .expect("update speech");
        assert_eq!(updated.stt, next_stt);
        assert_eq!(updated.tts, next_tts);

        let raw = std::fs::read_to_string(&config_path).unwrap();
        assert!(!raw.contains(stt_secret));
        assert!(!raw.contains(el_secret));
        assert!(!raw.contains("api_key"));

        // Invalid speech inputs rejected
        assert!(matches!(
            mgr.update_speech(
                SttConfig {
                    provider: SttProviderId::Groq,
                    model: "  ".to_string(),
                },
                TtsConfig::default(),
            ),
            Err(SettingsError::Validation(_))
        ));
        assert!(matches!(
            mgr.update_speech(
                SttConfig::default(),
                TtsConfig {
                    provider: TtsProviderId::OpenaiTts,
                    voice: "  ".to_string(),
                    model: Some("tts-1".to_string()),
                    base_url: None,
                },
            ),
            Err(SettingsError::Validation(_))
        ));

        // Runtime config resolves STT + TTS keys separately from Keychain
        let (_rev, runtime) = mgr.resolve_runtime_config().expect("resolve runtime");
        assert_eq!(runtime.stt.api_key.as_deref(), Some(stt_secret));
        assert_eq!(runtime.tts.api_key.as_deref(), Some(el_secret));
        assert_eq!(runtime.tts.base_url, None);

        // TTS base_url is validated strictly and propagated into RuntimeTtsConfig.
        let valid_tts_url = mgr
            .update_speech(
                next_stt.clone(),
                TtsConfig {
                    provider: TtsProviderId::OpenaiTts,
                    voice: "alloy".to_string(),
                    model: Some("tts-1".to_string()),
                    base_url: Some("  https://tts.example.com/v1  ".to_string()),
                },
            )
            .expect("valid tts base_url");
        assert_eq!(
            valid_tts_url.tts.base_url.as_deref(),
            Some("https://tts.example.com/v1")
        );
        let (_, rt_with_url) = mgr.resolve_runtime_config().expect("resolve runtime with url");
        assert_eq!(
            rt_with_url.tts.base_url.as_deref(),
            Some("https://tts.example.com/v1")
        );

        assert!(matches!(
            mgr.update_speech(
                next_stt,
                TtsConfig {
                    provider: TtsProviderId::OpenaiTts,
                    voice: "alloy".to_string(),
                    model: Some("tts-1".to_string()),
                    base_url: Some("http://169.254.169.254/latest".to_string()),
                },
            ),
            Err(SettingsError::Validation(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn runtime_config_debug_redacts_api_keys() {
        let cfg = RuntimeConfig {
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
            stt: RuntimeSttConfig {
                provider: SttProviderId::Groq,
                model: "whisper-large-v3-turbo".to_string(),
                base_url: None,
                api_key: Some("gsk-super-secret-stt-789".to_string()),
            },
            tts: RuntimeTtsConfig {
                provider: TtsProviderId::Elevenlabs,
                voice: "voice-1".to_string(),
                model: Some("eleven_multilingual_v2".to_string()),
                base_url: None,
                api_key: Some("el-super-secret-tts-000".to_string()),
            },
            session_timeout_seconds: DEFAULT_SESSION_TIMEOUT_SECONDS,
            computer_use_step_limit: DEFAULT_COMPUTER_USE_STEP_LIMIT,
        };

        let formatted = format!("{cfg:?}");
        assert!(formatted.contains("[REDACTED]"));
        assert!(!formatted.contains("sk-super-secret-fast-123"));
        assert!(!formatted.contains("sk-ant-super-secret-vision-456"));
        assert!(!formatted.contains("gsk-super-secret-stt-789"));
        assert!(!formatted.contains("el-super-secret-tts-000"));
    }

    #[test]
    fn safety_settings_default_unlocked_and_persist_category_locks_and_touch_id() {
        let dir = unique_temp_dir("safety-persist");
        let config_path = dir.join("byok_settings.json");

        let (mgr, _) = new_test_manager(config_path.clone());
        let defaults = mgr.get_safety_settings().expect("default safety settings");
        assert!(!defaults.touch_id_enabled);
        assert_eq!(defaults.category_locks, CategoryLocks::default());

        let mut next = SafetySettingsSnapshot {
            category_locks: CategoryLocks {
                file_deletion: true,
                messaging_and_email: false,
                system_and_security: true,
                computer_use_sensitive: false,
            },
            touch_id_enabled: true,
            ..SafetySettingsSnapshot::default()
        };
        let saved = mgr
            .update_safety_settings(next.clone())
            .expect("update safety settings");
        assert_eq!(saved, next);

        let (reloaded, _) = new_test_manager(config_path);
        assert_eq!(reloaded.get_safety_settings().unwrap(), next);

        next.touch_id_enabled = false;
        let _ = reloaded.update_safety_settings(next).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn safety_settings_validate_and_persist_keywords_thresholds_and_hotkey() {
        let dir = unique_temp_dir("safety-custom-fields");
        let config_path = dir.join("byok_settings.json");

        let (mgr, _) = new_test_manager(config_path.clone());
        let defaults = mgr.get_safety_settings().unwrap();
        assert!(defaults.custom_sensitive_keywords.is_empty());
        assert!((defaults.standard_threshold - 0.60).abs() < 1e-5);
        assert!((defaults.strict_threshold - 0.75).abs() < 1e-5);
        assert_eq!(defaults.kill_switch_hotkey, "Cmd+Shift+Escape");

        let updated = mgr
            .update_safety_settings(SafetySettingsSnapshot {
                category_locks: CategoryLocks::default(),
                touch_id_enabled: true,
                custom_sensitive_keywords: vec![
                    "  Production Deploy ".to_string(),
                    "wire transfer".to_string(),
                    "production deploy".to_string(),
                    "   ".to_string(),
                ],
                standard_threshold: 0.55,
                strict_threshold: 0.85,
                kill_switch_hotkey: "opt + control + k".to_string(),
                computer_use_step_limit: 40,
            })
            .expect("valid custom safety settings");
        assert_eq!(updated.computer_use_step_limit, 40);
        assert_eq!(
            updated.custom_sensitive_keywords,
            vec!["production deploy".to_string(), "wire transfer".to_string()]
        );
        assert!((updated.standard_threshold - 0.55).abs() < 1e-5);
        assert!((updated.strict_threshold - 0.85).abs() < 1e-5);
        assert_eq!(updated.kill_switch_hotkey, "Ctrl+Alt+K");

        // Reloading from disk keeps normalized safety customization
        let (reloaded, _) = new_test_manager(config_path);
        assert_eq!(reloaded.get_safety_settings().unwrap(), updated);

        // Validation failures
        assert!(matches!(
            mgr.update_safety_settings(SafetySettingsSnapshot {
                standard_threshold: 0.30,
                ..SafetySettingsSnapshot::default()
            }),
            Err(SettingsError::Validation(_))
        ));
        assert!(matches!(
            mgr.update_safety_settings(SafetySettingsSnapshot {
                standard_threshold: 0.80,
                strict_threshold: 0.70,
                ..SafetySettingsSnapshot::default()
            }),
            Err(SettingsError::Validation(_))
        ));
        assert!(matches!(
            mgr.update_safety_settings(SafetySettingsSnapshot {
                kill_switch_hotkey: "Escape".to_string(),
                ..SafetySettingsSnapshot::default()
            }),
            Err(SettingsError::Validation(_))
        ));
        assert!(matches!(
            mgr.update_safety_settings(SafetySettingsSnapshot {
                computer_use_step_limit: 4,
                ..SafetySettingsSnapshot::default()
            }),
            Err(SettingsError::Validation(_))
        ));
        assert!(matches!(
            mgr.update_safety_settings(SafetySettingsSnapshot {
                computer_use_step_limit: 101,
                ..SafetySettingsSnapshot::default()
            }),
            Err(SettingsError::Validation(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn memory_settings_default_to_five_minutes_and_persist_with_validation() {
        let dir = unique_temp_dir("memory-timeout");
        let config_path = dir.join("byok_settings.json");

        let (mgr, _) = new_test_manager(config_path.clone());
        let defaults = mgr.get_memory_settings().expect("default memory settings");
        assert_eq!(defaults.session_timeout_seconds, DEFAULT_SESSION_TIMEOUT_SECONDS);
        assert_eq!(defaults.session_timeout_seconds, 300);

        let zero_err = mgr
            .update_memory_settings(MemorySettingsSnapshot {
                session_timeout_seconds: 0,
            })
            .expect_err("must reject zero session timeout");
        assert!(matches!(zero_err, SettingsError::Validation(_)));

        let err = mgr
            .update_memory_settings(MemorySettingsSnapshot {
                session_timeout_seconds: 90_000,
            })
            .expect_err("must reject excessive session timeout");
        assert!(matches!(err, SettingsError::Validation(_)));

        let saved = mgr
            .update_memory_settings(MemorySettingsSnapshot {
                session_timeout_seconds: 120,
            })
            .expect("update memory settings");
        assert_eq!(saved.session_timeout_seconds, 120);

        let (_rev, runtime) = mgr.resolve_runtime_config().expect("runtime config");
        assert_eq!(runtime.session_timeout_seconds, 120);

        let (reloaded, _) = new_test_manager(config_path);
        assert_eq!(
            reloaded.get_memory_settings().unwrap().session_timeout_seconds,
            120
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn onboarding_completion_requires_screen_privacy_disclosure_and_persists_without_keys() {
        let dir = unique_temp_dir("onboarding-state");
        let config_path = dir.join("byok_settings.json");

        let (mgr, _) = new_test_manager(config_path.clone());
        let initial = mgr.get_onboarding_settings().unwrap();
        assert!(!initial.onboarding_completed);
        assert!(!initial.screen_privacy_acknowledged);

        assert!(matches!(
            mgr.complete_onboarding(false, true),
            Err(SettingsError::Validation(_))
        ));
        assert!(matches!(
            mgr.complete_onboarding(true, false),
            Err(SettingsError::Validation(_))
        ));

        let acked = mgr.set_screen_privacy_acknowledged(true).unwrap();
        assert!(acked.screen_privacy_acknowledged);
        assert!(!acked.onboarding_completed);

        let secret = "sk-never-write-onboarding-json";
        mgr.set_provider_api_key(ProviderId::Openai, secret).unwrap();
        assert!(mgr.known_api_keys_snapshot_nonblocking().iter().any(|s| s == secret));

        let done = mgr.complete_onboarding(true, true).unwrap();
        assert!(done.onboarding_completed);
        assert!(done.screen_privacy_acknowledged);

        mgr.remove_provider_api_key(ProviderId::Openai).unwrap();
        assert!(!mgr.known_api_keys_snapshot_nonblocking().iter().any(|s| s == secret));

        mgr.set_screen_recording_reauth_required(true).unwrap();
        let raw = std::fs::read_to_string(&config_path).unwrap();
        assert!(!raw.contains(secret));
        assert!(!raw.contains("api_key"));

        let (reloaded, _) = new_test_manager(config_path);
        assert_eq!(reloaded.get_onboarding_settings().unwrap(), done);
        assert!(reloaded.is_screen_recording_reauth_required().unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn privacy_settings_default_zero_telemetry_and_persist_opt_in_crash_reporting() {
        let dir = unique_temp_dir("privacy-state");
        let config_path = dir.join("byok_settings.json");

        let (mgr, _) = new_test_manager(config_path.clone());
        let initial = mgr.get_privacy_settings().unwrap();
        assert!(!initial.crash_reporting_enabled);
        assert!(!initial.default_telemetry_enabled);

        let updated = mgr.update_privacy_settings(true).unwrap();
        assert!(updated.crash_reporting_enabled);
        assert!(!updated.default_telemetry_enabled);

        let (reloaded, _) = new_test_manager(config_path.clone());
        let loaded = reloaded.get_privacy_settings().unwrap();
        assert!(loaded.crash_reporting_enabled);
        assert!(!loaded.default_telemetry_enabled);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file_mode = std::fs::metadata(&config_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(file_mode, 0o600, "byok_settings.json must be 0600");
        }
        let nested_dir = unique_temp_dir("privacy-perms-nested").join("cfg");
        let nested_cfg = nested_dir.join("byok_settings.json");
        let (nested_mgr, _) = new_test_manager(nested_cfg.clone());
        nested_mgr.update_privacy_settings(false).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&nested_dir).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(std::fs::metadata(&nested_cfg).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(nested_dir.parent().unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
