use super::credentials::redact_secrets;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacySettingsSnapshot {
    pub crash_reporting_enabled: bool,
    pub default_telemetry_enabled: bool,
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
    pub component: String,
    pub error_kind: String,
    pub message: String,
    pub backtrace_frames: Vec<String>,
    pub timestamp_utc_hour: Option<String>,
    pub stripped_fields: Vec<String>,
}

const KNOWN_SAFE_COMPONENTS: &[&str] = &[
    "rust_host",
    "audio_pipeline",
    "voiceprint_gate",
    "safety_guard",
    "os_tools",
    "sidecar_ipc",
    "python_sidecar",
    "computer_use",
    "updater",
    "settings",
    "onboarding",
    "hud",
];

fn sanitize_component(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if KNOWN_SAFE_COMPONENTS.contains(&lower.as_str()) {
        lower
    } else {
        "other".to_string()
    }
}

fn sanitize_short_token(raw: &str, max_len: usize) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '+'))
        .take(max_len)
        .collect()
}

fn strip_data_uri_images(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while let Some(rel) = input[cursor..].find("data:image/") {
        let start = cursor + rel;
        let end = input[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ',' | ';'))
            .map(|first_delim| {
                // Skip past ";base64," inside data URIs
                let after = start + first_delim;
                if input[after..].starts_with(";base64,") {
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

fn strip_kv_secrets(input: &str) -> String {
    let mut result = input.to_string();
    for marker in [
        "Bearer ",
        "bearer ",
        "api_key=",
        "api_key:",
        "api-key=",
        "api-key:",
        "token=",
        "token:",
        "authorization=",
        "authorization:",
        "password=",
        "password:",
    ] {
        let mut rebuilt = String::with_capacity(result.len());
        let mut cursor = 0usize;
        while let Some(rel) = result[cursor..].find(marker) {
            let start = cursor + rel;
            let value_start = start + marker.len();
            let ws_skip = result[value_start..]
                .bytes()
                .take_while(|b| *b == b' ' || *b == b'"' || *b == b'\'')
                .count();
            let secret_start = value_start + ws_skip;
            let secret_len = result[secret_start..]
                .bytes()
                .take_while(|b| {
                    !b.is_ascii_whitespace()
                        && !matches!(*b, b',' | b';' | b'"' | b'\'' | b')' | b']' | b'}')
                })
                .count();
            if secret_len > 0 {
                rebuilt.push_str(&result[cursor..secret_start]);
                rebuilt.push_str("[REDACTED]");
                cursor = secret_start + secret_len;
            } else {
                rebuilt.push_str(&result[cursor..value_start]);
                cursor = value_start;
            }
        }
        rebuilt.push_str(&result[cursor..]);
        result = rebuilt;
    }
    result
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

fn looks_like_file_path(token: &str) -> bool {
    let t = token.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '(' | '[' | ']'));
    if t.starts_with("~/")
        || t.starts_with("/Users/")
        || t.starts_with("/Applications/")
        || t.starts_with("/Library/")
        || t.starts_with("/System/")
        || t.starts_with("/Volumes/")
        || t.starts_with("/private/")
        || t.starts_with("/var/")
        || t.starts_with("/tmp/")
        || t.starts_with("/home/")
        || t.starts_with("file://")
    {
        return true;
    }
    if t.len() >= 3
        && t.as_bytes()[0].is_ascii_alphabetic()
        && t.as_bytes()[1] == b':'
        && (t.as_bytes()[2] == b'\\' || t.as_bytes()[2] == b'/')
    {
        return true;
    }
    t.starts_with('/') && t.len() > 2 && t[1..].contains('/')
}

const FILE_EXTENSIONS: &[&str] = &[
    ".pdf", ".doc", ".docx", ".xls", ".xlsx", ".ppt", ".pptx", ".txt", ".md", ".csv", ".json",
    ".plist", ".shortcut", ".png", ".jpg", ".jpeg", ".heic", ".webp", ".mov", ".mp4", ".mp3",
    ".wav", ".m4a", ".zip", ".dmg", ".pkg", ".tar", ".gz", ".app", ".db", ".sqlite", ".rs", ".py",
    ".ts", ".tsx", ".js", ".jsx", ".sh", ".env", ".key", ".pem", ".onnx", ".log",
];

fn looks_like_filename(token: &str) -> bool {
    let stripped = token.trim_matches(|c: char| {
        matches!(c, '"' | '\'' | ',' | ';' | ')' | '(' | '[' | ']' | '`')
    });
    let base = stripped
        .split(':')
        .next()
        .unwrap_or(stripped)
        .to_ascii_lowercase();
    if base.contains("::") || base.contains("http://") || base.contains("https://") {
        return false;
    }
    FILE_EXTENSIONS
        .iter()
        .any(|ext| base.len() > ext.len() && base.ends_with(ext))
}

fn scrub_tokens(input: &str) -> String {
    let mut out = Vec::new();
    for part in input.split_whitespace() {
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

        if core == "[REDACTED]" || core == "[REDACTED_IMAGE]" {
            out.push(part.to_string());
        } else if looks_like_file_path(core) {
            out.push(format!("{leading}[REDACTED_PATH]{trailing}"));
        } else if looks_like_filename(core) {
            out.push(format!("{leading}[REDACTED_FILE]{trailing}"));
        } else if is_long_base64_token(core) {
            out.push(format!("{leading}[REDACTED_BLOB]{trailing}"));
        } else {
            out.push(part.to_string());
        }
    }
    out.join(" ")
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
    // Drop explicit "at /path/to/file.rs:123" suffix while keeping module/symbol identifier.
    let without_location = trimmed.split(" at ").next().unwrap_or(trimmed).trim();
    let scrubbed = scrub_free_text(without_location, extra_secrets);
    if scrubbed.is_empty() {
        None
    } else {
        Some(scrubbed)
    }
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
    if let Some(cmd) = raw.command_text.as_deref() {
        let trimmed = cmd.trim();
        if !trimmed.is_empty() {
            secrets.push(trimmed);
        }
    }
    if let Some(screen) = raw.screen_content.as_deref() {
        let trimmed = screen.trim();
        if !trimmed.is_empty() {
            secrets.push(trimmed);
        }
    }
    if let Some(img) = raw.image_base64.as_deref() {
        let trimmed = img.trim();
        if !trimmed.is_empty() {
            secrets.push(trimmed);
        }
    }
    for path in &raw.file_paths {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            secrets.push(trimmed);
            if let Some(name) = std::path::Path::new(trimmed)
                .file_name()
                .and_then(|n| n.to_str())
            {
                if name.len() >= 3 {
                    secrets.push(name);
                }
            }
        }
    }

    let mut stripped_fields = vec![
        "command_text".to_string(),
        "screen_content".to_string(),
        "image_base64".to_string(),
        "file_paths".to_string(),
    ];
    if raw.message.contains("sk-")
        || raw.message.contains("AIza")
        || raw.message.contains("gsk_")
        || raw.message.contains("Bearer ")
        || raw.message.contains("api_key")
    {
        stripped_fields.push("api_keys".to_string());
    }

    let message = scrub_free_text(&raw.message, &secrets);
    let backtrace_frames = raw
        .backtrace_frames
        .iter()
        .take(32)
        .filter_map(|frame| sanitize_backtrace_frame(frame, &secrets))
        .collect();

    ScrubbedCrashReport {
        app_version: sanitize_short_token(&raw.app_version, 32),
        os_version: sanitize_short_token(&raw.os_version, 32),
        arch: sanitize_short_token(&raw.arch, 24),
        component: sanitize_component(&raw.component),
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
    fn privacy_defaults_disable_all_telemetry_and_gate_crash_reports() {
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
        let err = build_crash_report_if_opted_in(false, &raw, &[])
            .expect_err("opted-out crash reporting must refuse to build a report");
        assert!(err.contains("disabled"));

        let ok = build_crash_report_if_opted_in(true, &raw, &[])
            .expect("opted-in crash reporting may build a scrubbed report");
        assert_eq!(ok.component, "computer_use");
        assert_eq!(ok.arch, "aarch64");
    }

    #[test]
    fn scrubber_strips_command_text_screen_content_filenames_paths_and_api_keys() {
        let secret_key = "custom-super-secret-value-9988";
        let raw = RawCrashReport {
            app_version: "0.1.0".to_string(),
            os_version: "15.3".to_string(),
            arch: "aarch64".to_string(),
            component: "os_tools".to_string(),
            error_kind: "io_error".to_string(),
            message: format!(
                "Command 'send taxes to CFO' failed for /Users/alice/Documents/tax_return_2026.pdf \
                 (backup budget_sheet.xlsx) with Bearer tok_live_9876543210, {secret_key}, \
                 sk-ant-api03-1234567890abcdef, gsk_abcdef1234567890, \
                 AIzaSyD1234567890abcdef, and data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwC"
            ),
            backtrace_frames: vec![
                "ultron_lib::os_tools::files::move_item at /Users/alice/ULTRON/src-tauri/src/os_tools/files.rs:88".to_string(),
                "ultron_lib::host::execute at /private/var/folders/xx/secret_file.rs:12".to_string(),
            ],
            command_text: Some("send taxes to CFO".to_string()),
            screen_content: Some("Account balance: $42,000.00".to_string()),
            image_base64: Some("QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVoxMjM0NTY3ODkw".to_string()),
            file_paths: vec![
                "/Users/alice/Documents/tax_return_2026.pdf".to_string(),
                "/Users/alice/Desktop/payroll.csv".to_string(),
            ],
            timestamp_utc_hour: Some("2026-12-23T14:37:59Z".to_string()),
        };

        let scrubbed = scrub_crash_report(&raw, &[secret_key]);
        let serialized = serde_json::to_string(&scrubbed).expect("serialize scrubbed report");

        for forbidden in [
            "send taxes to CFO",
            "tax_return_2026.pdf",
            "budget_sheet.xlsx",
            "payroll.csv",
            "/Users/alice",
            "/private/var",
            "secret_file.rs",
            "Account balance",
            "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVoxMjM0NTY3ODkw",
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwC",
            "tok_live_9876543210",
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

        assert_eq!(scrubbed.component, "os_tools");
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
