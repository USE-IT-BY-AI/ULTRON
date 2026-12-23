use super::credentials::redact_secrets;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacySettingsSnapshot {
    pub crash_reporting_enabled: bool,
    pub default_telemetry_enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrashComponent {
    RustHost,
    AudioPipeline,
    VoiceprintGate,
    SafetyGuard,
    OsTools,
    SidecarIpc,
    PythonSidecar,
    ComputerUse,
    Updater,
    Settings,
    Onboarding,
    Hud,
    Other,
}

impl CrashComponent {
    pub fn from_label(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "rust_host" => Self::RustHost,
            "audio_pipeline" => Self::AudioPipeline,
            "voiceprint_gate" => Self::VoiceprintGate,
            "safety_guard" => Self::SafetyGuard,
            "os_tools" => Self::OsTools,
            "sidecar_ipc" => Self::SidecarIpc,
            "python_sidecar" => Self::PythonSidecar,
            "computer_use" => Self::ComputerUse,
            "updater" => Self::Updater,
            "settings" => Self::Settings,
            "onboarding" => Self::Onboarding,
            "hud" => Self::Hud,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawCrashReport {
    pub app_version: String,
    pub os_version: String,
    pub arch: String,
    pub component: String,
    pub error_kind: String,
    pub message: String,
    #[serde(default)]
    pub backtrace_frames: Vec<String>,
    #[serde(default)]
    pub command_text: Option<String>,
    #[serde(default)]
    pub screen_content: Option<String>,
    #[serde(default)]
    pub image_base64: Option<String>,
    #[serde(default)]
    pub file_paths: Vec<String>,
    #[serde(default)]
    pub timestamp_utc_hour: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScrubbedCrashReport {
    pub app_version: String,
    pub os_version: String,
    pub arch: String,
    pub component: CrashComponent,
    pub error_kind: String,
    pub message: String,
    pub backtrace_frames: Vec<String>,
    pub timestamp_utc_hour: Option<String>,
    pub stripped_fields: Vec<String>,
}

fn sanitize_short_token(raw: &str, max_len: usize) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '+'))
        .take(max_len)
        .collect()
}

fn strip_data_uri_images(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find("data:image/") {
        let start = cursor + rel;
        let end = input[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ',' | ';'))
            .map(|first_delim| {
                let after = start + first_delim;
                if lower[after..].starts_with(";base64,") {
                    let payload_start = after + ";base64,".len();
                    let payload_len = input[payload_start..]
                        .bytes()
                        .take_while(|b| {
                            b.is_ascii_alphanumeric()
                                || matches!(*b, b'+' | b'/' | b'=' | b'-' | b'_')
                        })
                        .count();
                    payload_start + payload_len
                } else {
                    after
                }
            })
            .unwrap_or(input.len());
        out.push_str(&input[cursor..start]);
        out.push_str("[REDACTED_IMAGE]");
        cursor = end;
    }
    out.push_str(&input[cursor..]);
    out
}

const KV_SECRET_KEYS: &[&str] = &[
    "x-goog-api-key",
    "x-api-key",
    "x_api_key",
    "xi-api-key",
    "xi_api_key",
    "access_token",
    "refresh_token",
    "id_token",
    "auth_token",
    "client_secret",
    "authorization",
    "api_key",
    "api-key",
    "password",
    "secret",
    "bearer",
    "token",
];

fn strip_kv_secrets(input: &str) -> String {
    let mut result = input.to_string();
    for key in KV_SECRET_KEYS {
        let mut rebuilt = String::with_capacity(result.len());
        let lower = result.to_ascii_lowercase();
        let mut cursor = 0usize;
        while let Some(rel) = lower[cursor..].find(key) {
            let start = cursor + rel;
            let after_key = start + key.len();
            // Allow underscore-prefixed compound keys (wifi_password, refresh_token, client_secret, etc.)
            // while still rejecting mid-word matches like "notatoken=". Non-separator tails like "tokenizer="
            // are already rejected by `has_sep` / `is_bearer` below.
            let valid_left = start == 0 || !lower.as_bytes()[start - 1].is_ascii_alphanumeric();
            if !valid_left {
                rebuilt.push_str(&result[cursor..after_key]);
                cursor = after_key;
                continue;
            }
            let bytes = result.as_bytes();
            let mut idx = after_key;
            while idx < bytes.len() && bytes[idx] == b' ' {
                idx += 1;
            }
            let is_bearer = *key == "bearer" && idx > after_key;
            let has_sep = idx < bytes.len() && (bytes[idx] == b'=' || bytes[idx] == b':');
            if !is_bearer && !has_sep {
                rebuilt.push_str(&result[cursor..after_key]);
                cursor = after_key;
                continue;
            }
            if has_sep {
                idx += 1;
            }
            while idx < bytes.len() && matches!(bytes[idx], b' ' | b'"' | b'\'') {
                idx += 1;
            }
            let value_start = idx;
            while idx < bytes.len()
                && !bytes[idx].is_ascii_whitespace()
                && !matches!(bytes[idx], b',' | b';' | b'"' | b'\'' | b')' | b']' | b'}')
            {
                idx += 1;
            }
            // Also consume "Bearer <tok>" when Authorization header precedes Bearer.
            if lower[value_start..idx] == *"bearer" {
                let mut tok_start = idx;
                while tok_start < bytes.len() && bytes[tok_start] == b' ' {
                    tok_start += 1;
                }
                let mut tok_end = tok_start;
                while tok_end < bytes.len()
                    && !bytes[tok_end].is_ascii_whitespace()
                    && !matches!(bytes[tok_end], b',' | b';' | b'"' | b'\'' | b')' | b']' | b'}')
                {
                    tok_end += 1;
                }
                if tok_end > tok_start {
                    idx = tok_end;
                }
            }
            if idx > value_start {
                rebuilt.push_str(&result[cursor..value_start]);
                rebuilt.push_str("[REDACTED]");
                cursor = idx;
            } else {
                rebuilt.push_str(&result[cursor..after_key]);
                cursor = after_key;
            }
        }
        rebuilt.push_str(&result[cursor..]);
        result = rebuilt;
    }
    result
}

const FILE_EXTENSIONS: &[&str] = &[
    ".pdf", ".doc", ".docx", ".xls", ".xlsx", ".ppt", ".pptx", ".txt", ".md", ".csv", ".json",
    ".yaml", ".yml", ".toml", ".plist", ".shortcut", ".png", ".jpg", ".jpeg", ".heic", ".webp",
    ".mov", ".mp4", ".mp3", ".wav", ".m4a", ".zip", ".dmg", ".pkg", ".tar", ".gz", ".app", ".db",
    ".sqlite", ".sql", ".rs", ".py", ".ts", ".tsx", ".js", ".jsx", ".sh", ".env", ".key", ".pem",
    ".onnx", ".log", ".pages", ".numbers", ".rtf", ".html", ".xml", ".conf", ".ini", ".cfg",
];

fn has_file_extension(candidate: &str) -> bool {
    let stripped = candidate.trim_matches(|c: char| {
        matches!(c, '"' | '\'' | ',' | ';' | ')' | '(' | '[' | ']' | '`' | '.')
    });
    // Inspect the last path/colon segment so "foo:bar.pdf" and "https://host/dir/a.pdf" match.
    let tail = stripped.rsplit(['/', '\\', ':']).next().unwrap_or(stripped);
    let lower = tail.to_ascii_lowercase();
    if lower.is_empty() || lower.contains("::") {
        return false;
    }
    FILE_EXTENSIONS
        .iter()
        .any(|ext| lower.len() > ext.len() && lower.ends_with(ext))
}

fn path_prefix_len(slice: &str) -> bool {
    slice.starts_with("~/")
        || slice.starts_with("/Users/")
        || slice.starts_with("/Applications/")
        || slice.starts_with("/Library/")
        || slice.starts_with("/System/")
        || slice.starts_with("/Volumes/")
        || slice.starts_with("/private/")
        || slice.starts_with("/var/")
        || slice.starts_with("/tmp/")
        || slice.starts_with("/home/")
        || slice.starts_with("file://")
        || (slice.len() >= 3
            && slice.as_bytes()[0].is_ascii_alphabetic()
            && slice.as_bytes()[1] == b':'
            && (slice.as_bytes()[2] == b'\\' || slice.as_bytes()[2] == b'/'))
}

fn scrub_spaced_paths_and_filenames(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let bytes = input.as_bytes();
    while i < bytes.len() {
        let rest = &input[i..];
        let at_word_boundary = i == 0
            || matches!(
                bytes[i - 1],
                b' ' | b'\t' | b'\n' | b'"' | b'\'' | b'(' | b'[' | b'`' | b'=' | b','
            );
        if at_word_boundary && path_prefix_len(rest) {
            // Walk forward across spaces only when followed by another path segment or file extension.
            let mut end = i;
            let mut last_safe_end = i;
            while end < bytes.len() {
                let b = bytes[end];
                if matches!(b, b'"' | b'\'' | b'\n' | b'\r' | b')' | b']' | b'`' | b',' | b';') {
                    break;
                }
                if b == b' ' {
                    let next_word = input[end + 1..]
                        .split(|c: char| {
                            c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | ',' | ';')
                        })
                        .next()
                        .unwrap_or("");
                    if next_word.contains('/')
                        || next_word.contains('\\')
                        || has_file_extension(next_word)
                    {
                        end += 1;
                        continue;
                    }
                    break;
                }
                end += 1;
                last_safe_end = end;
            }
            if last_safe_end > i {
                out.push_str("[REDACTED_PATH]");
                i = last_safe_end;
                continue;
            }
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_long_base64_token(token: &str) -> bool {
    let trimmed = token.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '(' | ']'));
    trimmed.len() >= 40
        && trimmed.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_')
        })
        && (trimmed.contains('+')
            || trimmed.contains('/')
            || trimmed.ends_with('=')
            || trimmed.bytes().any(|b| b.is_ascii_digit()))
}

fn scrub_tokens(input: &str) -> String {
    let spaced = scrub_spaced_paths_and_filenames(input);
    let mut out = Vec::new();
    for part in spaced.split_whitespace() {
        let leading: String = part
            .chars()
            .take_while(|c| matches!(c, '"' | '\'' | '(' | '[' | '`'))
            .collect();
        let trailing: String = part
            .chars()
            .rev()
            .take_while(|c| matches!(c, '"' | '\'' | ')' | ']' | ',' | ';' | '.' | '`'))
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let core_end = part.len().saturating_sub(trailing.len());
        let core = if leading.len() <= core_end {
            &part[leading.len()..core_end]
        } else {
            part
        };

        if matches!(
            core,
            "[REDACTED]" | "[REDACTED_IMAGE]" | "[REDACTED_PATH]"
        ) {
            out.push(part.to_string());
        } else if core.starts_with('/') && core.len() > 2 && core[1..].contains('/') {
            out.push(format!("{leading}[REDACTED_PATH]{trailing}"));
        } else if has_file_extension(core) {
            out.push(format!("{leading}[REDACTED_FILE]{trailing}"));
        } else if is_long_base64_token(core) {
            out.push(format!("{leading}[REDACTED_BLOB]{trailing}"));
        } else {
            out.push(part.to_string());
        }
    }
    out.join(" ")
}

fn push_sensitive_phrases<'a>(raw: Option<&'a str>, out: &mut Vec<&'a str>) {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    out.push(text);
    // Also redact meaningful quoted segments / individual distinctive tokens (>= 5 chars).
    for token in text.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-') {
        if token.chars().count() >= 5 {
            out.push(token);
        }
    }
}

fn scrub_free_text(input: &str, extra_secrets: &[&str]) -> String {
    let mut cleaned = strip_data_uri_images(input);
    cleaned = redact_secrets(&cleaned, extra_secrets);
    cleaned = strip_kv_secrets(&cleaned);
    cleaned = scrub_tokens(&cleaned);
    if cleaned.chars().count() > 512 {
        cleaned = cleaned.chars().take(512).collect();
    }
    cleaned
}

fn sanitize_backtrace_frame(frame: &str, extra_secrets: &[&str]) -> Option<String> {
    let trimmed = frame.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_location = trimmed.split(" at ").next().unwrap_or(trimmed).trim();
    let scrubbed = scrub_free_text(without_location, extra_secrets);
    (!scrubbed.is_empty()).then_some(scrubbed)
}

fn bucket_timestamp_hour(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.len() >= 13 && text.as_bytes()[4] == b'-' && text.as_bytes()[7] == b'-' {
        let prefix: String = text.chars().take(13).collect();
        if prefix
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'-' || b == b'T' || b == b' ')
        {
            return Some(format!("{prefix}:00Z"));
        }
    }
    None
}

pub fn scrub_crash_report(raw: &RawCrashReport, known_secrets: &[&str]) -> ScrubbedCrashReport {
    let mut secrets: Vec<&str> = known_secrets.to_vec();
    push_sensitive_phrases(raw.command_text.as_deref(), &mut secrets);
    push_sensitive_phrases(raw.screen_content.as_deref(), &mut secrets);
    if let Some(img) = raw.image_base64.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        secrets.push(img);
    }
    for path in &raw.file_paths {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            secrets.push(trimmed);
            if let Some(name) = Path::new(trimmed).file_name().and_then(|n| n.to_str()) {
                if name.len() >= 3 {
                    secrets.push(name);
                }
            }
        }
    }

    let message = scrub_free_text(&raw.message, &secrets);
    let backtrace_frames = raw
        .backtrace_frames
        .iter()
        .take(32)
        .filter_map(|frame| sanitize_backtrace_frame(frame, &secrets))
        .collect();

    let mut stripped_fields = vec![
        "command_text".to_string(),
        "screen_content".to_string(),
        "image_base64".to_string(),
        "file_paths".to_string(),
    ];
    if message.contains("[REDACTED]") {
        stripped_fields.push("api_keys".to_string());
    }

    ScrubbedCrashReport {
        app_version: sanitize_short_token(&raw.app_version, 32),
        os_version: sanitize_short_token(&raw.os_version, 32),
        arch: sanitize_short_token(&raw.arch, 24),
        component: CrashComponent::from_label(&raw.component),
        error_kind: sanitize_short_token(&raw.error_kind, 64),
        message,
        backtrace_frames,
        timestamp_utc_hour: bucket_timestamp_hour(raw.timestamp_utc_hour.as_deref()),
        stripped_fields,
    }
}

pub fn build_crash_report_if_opted_in(
    crash_reporting_enabled: bool,
    raw: &RawCrashReport,
    known_secrets: &[&str],
) -> Result<ScrubbedCrashReport, String> {
    if !crash_reporting_enabled {
        return Err(
            "Crash reporting is disabled by default (ADR-0005). Enable opt-in crash reporting in Settings to generate a scrubbed report."
                .to_string(),
        );
    }
    Ok(scrub_crash_report(raw, known_secrets))
}

/// Writes a scrubbed crash report locally ONLY when the Owner explicitly opted in.
/// Never transmits anything over the network silently.
pub fn record_scrubbed_crash_if_opted_in(
    crash_reporting_enabled: bool,
    report_path: &Path,
    raw: &RawCrashReport,
    known_secrets: &[&str],
) -> Result<Option<ScrubbedCrashReport>, String> {
    if !crash_reporting_enabled {
        return Ok(None);
    }
    let scrubbed = build_crash_report_if_opted_in(true, raw, known_secrets)?;
    let json = serde_json::to_string_pretty(&scrubbed)
        .map_err(|e| format!("failed to serialize scrubbed crash report: {e}"))?;
    if let Some(parent) = report_path.parent() {
        if !parent.as_os_str().is_empty() {
            crate::settings::write_private_dir(parent)
                .map_err(|e| format!("failed to create crash report dir: {e}"))?;
        }
    }
    crate::settings::write_private_file(report_path, json.as_bytes())
        .map_err(|e| format!("failed to write scrubbed crash report: {e}"))?;
    Ok(Some(scrubbed))
}

pub fn sample_scrubbed_crash_report(app_version: &str, known_secrets: &[&str]) -> ScrubbedCrashReport {
    let sample = RawCrashReport {
        app_version: app_version.to_string(),
        os_version: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        component: "os_tools".to_string(),
        error_kind: "sample_preview".to_string(),
        message: "Failed to open /Users/owner/Documents/private_contract.pdf with key sk-or-v1-abcdefghijklmnopqrstuvwxyz123456789 and screen data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAA".to_string(),
        backtrace_frames: vec![
            "ultron_lib::os_tools::files::reveal_item at /Users/owner/Documents/ULTRON/src-tauri/src/os_tools/files.rs:42".to_string(),
            "ultron_lib::host::UltronHost::execute_tool at src-tauri/src/host.rs:100".to_string(),
        ],
        command_text: Some("delete private_contract.pdf and send email".to_string()),
        screen_content: Some("Confidential bank balance $99,999".to_string()),
        image_base64: Some("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQ==".to_string()),
        file_paths: vec!["/Users/owner/Documents/private_contract.pdf".to_string()],
        timestamp_utc_hour: Some("2026-12-23T09:42:15Z".to_string()),
    };
    scrub_crash_report(&sample, known_secrets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_defaults_disable_all_telemetry_and_opt_in_gates_persistence() {
        let defaults = PrivacySettingsSnapshot::default();
        assert!(!defaults.crash_reporting_enabled);
        assert!(!defaults.default_telemetry_enabled);

        let raw = RawCrashReport {
            app_version: "0.1.0".to_string(),
            os_version: "15.2".to_string(),
            arch: "aarch64".to_string(),
            component: "computer_use".to_string(),
            error_kind: "panic".to_string(),
            message: "test".to_string(),
            ..Default::default()
        };
        let path = std::env::temp_dir().join(format!(
            "ultron-crash-opt-in-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        assert!(record_scrubbed_crash_if_opted_in(false, &path, &raw, &[])
            .unwrap()
            .is_none());
        assert!(!path.exists());

        assert!(record_scrubbed_crash_if_opted_in(true, &path, &raw, &[])
            .unwrap()
            .expect("opted-in crash writes scrubbed report")
            .component
            == CrashComponent::ComputerUse);
        assert!(path.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(file_mode, 0o600, "crash report file must be 0600");
        }
        let _ = std::fs::remove_file(&path);
        let nested_dir = std::env::temp_dir().join(format!(
            "ultron-crash-priv-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let nested_path = nested_dir.join("last_crash_report.json");
        let _ = record_scrubbed_crash_if_opted_in(true, &nested_path, &raw, &[]).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&nested_dir).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(std::fs::metadata(&nested_path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&nested_dir);
    }

    #[test]
    fn scrubber_strips_spaced_paths_headers_urls_partial_commands_and_api_keys() {
        let secret_key = "custom-super-secret-value-9988";
        let raw = RawCrashReport {
            app_version: "0.1.0".to_string(),
            os_version: "15.3".to_string(),
            arch: "aarch64".to_string(),
            component: "os_tools".to_string(),
            error_kind: "io_error".to_string(),
            message: format!(
                "Partial quote 'quarterly payroll' failed for /Users/alice/My Documents/tax return 2026.pdf \
                 (https://drive.example/private_contract.pdf, foo:bar.pdf, settings.yaml) \
                 with API_KEY = env_secret_12345, Authorization: Bearer tok_live_9876543210, \
                 X-Goog-Api-Key: goog_secret_99, {secret_key}, \
                 wifi_password=HomeWifiPass42, refresh_token=refTok99, \
                 client_secret=cliSec88, id_token=idTok77, x_api_key=xKey66, \
                 tokenizer=gpt4o, \
                 sk-ant-api03-1234567890abcdef, gsk_abcdef1234567890, \
                 AIzaSyD1234567890abcdef, and data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwC"
            ),
            backtrace_frames: vec![
                "ultron_lib::os_tools::files::move_item at /Users/alice/ULTRON/src-tauri/src/os_tools/files.rs:88".to_string(),
            ],
            command_text: Some("send quarterly payroll to CFO".to_string()),
            screen_content: Some("Confidential balance $42,000.00".to_string()),
            image_base64: Some("QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVoxMjM0NTY3ODkw".to_string()),
            file_paths: vec!["/Users/alice/My Documents/tax return 2026.pdf".to_string()],
            timestamp_utc_hour: Some("2026-12-23T14:37:59Z".to_string()),
        };

        let scrubbed = scrub_crash_report(&raw, &[secret_key]);
        let serialized = serde_json::to_string(&scrubbed).expect("serialize scrubbed report");

        for forbidden in [
            "quarterly",
            "payroll",
            "tax return 2026.pdf",
            "My Documents",
            "private_contract.pdf",
            "foo:bar.pdf",
            "settings.yaml",
            "/Users/alice",
            "Confidential",
            "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVoxMjM0NTY3ODkw",
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwC",
            "env_secret_12345",
            "tok_live_9876543210",
            "goog_secret_99",
            "HomeWifiPass42",
            "refTok99",
            "cliSec88",
            "idTok77",
            "xKey66",
            secret_key,
            "sk-ant-api03-1234567890abcdef",
            "gsk_abcdef1234567890",
            "AIzaSyD1234567890abcdef",
        ] {
            assert!(
                !serialized.contains(forbidden),
                "scrubbed crash report leaked forbidden value '{forbidden}': {serialized}"
            );
        }

        assert_eq!(scrubbed.component, CrashComponent::OsTools);
        assert!(scrubbed.message.contains("tokenizer=gpt4o"));
        assert_eq!(scrubbed.timestamp_utc_hour.as_deref(), Some("2026-12-23T14:00Z"));
        assert!(scrubbed
            .backtrace_frames
            .iter()
            .any(|f| f == "ultron_lib::os_tools::files::move_item"));
    }

    #[test]
    fn sample_preview_report_contains_no_sensitive_tokens_or_paths() {
        let preview = sample_scrubbed_crash_report("0.1.0", &[]);
        let json = serde_json::to_string(&preview).unwrap();
        assert!(!json.contains("private_contract.pdf"));
        assert!(!json.contains("/Users/owner"));
        assert!(!json.contains("sk-or-v1-"));
        assert!(!json.contains("bank balance"));
        assert!(!json.contains("iVBORw0KGgo"));
    }
}
