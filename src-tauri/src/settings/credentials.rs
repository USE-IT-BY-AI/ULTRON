use super::{ByokSettingsManager, ProviderId, RuntimeConfig, SttProviderId};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialSlotId {
    FastRouter,
    VisionComputerUse,
    Stt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialValidationStatus {
    Valid,
    MissingKey,
    InvalidKey,
    RateLimited,
    Unreachable,
    ProviderError,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialSlotReport {
    pub slot: CredentialSlotId,
    pub provider: String,
    pub model: String,
    pub status: CredentialValidationStatus,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialValidationSnapshot {
    pub slots: Vec<CredentialSlotReport>,
    pub all_valid: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpProbeResponse {
    pub status: u16,
    pub body_snippet: String,
}

pub trait CredentialProbeClient: Send + Sync {
    fn get(
        &self,
        url: &str,
        headers: &[(String, String)],
        timeout_secs: u64,
    ) -> Result<HttpProbeResponse, String>;
}

fn escape_curl_config_value(raw: &str) -> Result<String, String> {
    if raw.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
        return Err("header or URL contains disallowed control characters".to_string());
    }
    Ok(raw.replace('\\', "\\\\").replace('"', "\\\""))
}

pub struct CurlCredentialProbeClient;

impl CredentialProbeClient for CurlCredentialProbeClient {
    fn get(
        &self,
        url: &str,
        headers: &[(String, String)],
        timeout_secs: u64,
    ) -> Result<HttpProbeResponse, String> {
        let mut config = String::new();
        let escaped_url = escape_curl_config_value(url)?;
        config.push_str(&format!("url = \"{escaped_url}\"\n"));
        for (name, value) in headers {
            let escaped = escape_curl_config_value(&format!("{name}: {value}"))?;
            config.push_str(&format!("header = \"{escaped}\"\n"));
        }

        let mut child = Command::new("/usr/bin/curl")
            .args([
                "--silent",
                "--show-error",
                "--connect-timeout",
                "8",
                "--max-time",
                &timeout_secs.clamp(2, 20).to_string(),
                "--write-out",
                "\n%{http_code}",
                "--config",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to launch /usr/bin/curl: {e}"))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(config.as_bytes())
                .map_err(|e| format!("failed to pass probe configuration to curl: {e}"))?;
        }

        let stderr_pipe = child.stderr.take();
        let stderr_handle = std::thread::spawn(move || {
            let mut buf = String::new();
            if let Some(err) = stderr_pipe {
                let _ = err.take(1024).read_to_string(&mut buf);
            }
            buf
        });

        // Read stdout in bounded chunks: retain up to 16 KiB head for snippet and a small tail
        // for "\n%{http_code}", continuously draining remaining bytes into a fixed stack buffer
        // so large /models responses never trigger SIGPIPE or lose the trailing HTTP status code.
        const HEAD_CAP: usize = 16 * 1024;
        const TAIL_CAP: usize = 64;
        let mut head_buf = Vec::new();
        let mut tail_buf = Vec::new();
        let mut total_read = 0usize;
        if let Some(mut out) = child.stdout.take() {
            let mut chunk = [0u8; 8192];
            loop {
                match out.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        total_read = total_read.saturating_add(n);
                        if head_buf.len() < HEAD_CAP {
                            let take = (HEAD_CAP - head_buf.len()).min(n);
                            head_buf.extend_from_slice(&chunk[..take]);
                        }
                        if n >= TAIL_CAP {
                            tail_buf.clear();
                            tail_buf.extend_from_slice(&chunk[n - TAIL_CAP..n]);
                        } else {
                            let overflow = (tail_buf.len() + n).saturating_sub(TAIL_CAP);
                            if overflow > 0 {
                                tail_buf.drain(0..overflow);
                            }
                            tail_buf.extend_from_slice(&chunk[..n]);
                        }
                    }
                    Err(_) => break,
                }
            }
        }
        let stderr_buf = stderr_handle.join().unwrap_or_default();
        let status = child
            .wait()
            .map_err(|e| format!("curl probe wait failed: {e}"))?;

        let tail_raw = String::from_utf8_lossy(&tail_buf);
        let code_str = match tail_raw.rsplit_once('\n') {
            Some((_, c)) => c.trim(),
            None => tail_raw.trim(),
        };
        let head_raw = String::from_utf8_lossy(&head_buf);
        let body = match head_raw.rsplit_once('\n') {
            Some((b, _)) if total_read <= HEAD_CAP => b,
            _ => head_raw.as_ref(),
        };
        let http_status = code_str.parse::<u16>().unwrap_or(0);
        if !status.success() || http_status == 0 {
            let detail = stderr_buf.trim();
            return Err(if detail.is_empty() {
                "network probe failed".to_string()
            } else {
                detail.to_string()
            });
        }
        let snippet: String = body.trim().chars().take(240).collect();
        Ok(HttpProbeResponse {
            status: http_status,
            body_snippet: snippet,
        })
    }
}

pub fn redact_secrets(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for secret in secrets {
        let trimmed = secret.trim();
        if !trimmed.is_empty() && out.contains(trimmed) {
            out = out.replace(trimmed, "[REDACTED]");
        }
    }
    for prefix in [
        "sk-or-v1-",
        "sk-ant-",
        "sk-",
        "gsk_",
        "AIza",
        "sk_",
        "hf_",
        "ghp_",
        "github_pat_",
        "AKIA",
        "xi_",
        "xi-",
    ] {
        out = redact_prefixed_tokens(&out, prefix);
    }
    out = redact_jwt_tokens(&out);
    out
}

fn redact_jwt_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while let Some(rel) = input[cursor..].find("eyJ") {
        let start = cursor + rel;
        let is_boundary = start == 0
            || !input.as_bytes()[start - 1].is_ascii_alphanumeric()
                && !matches!(input.as_bytes()[start - 1], b'_' | b'-');
        let bytes = input.as_bytes();
        let mut end = start;
        let mut dots = 0usize;
        while end < bytes.len()
            && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'-' | b'_' | b'.'))
        {
            if bytes[end] == b'.' {
                dots += 1;
            }
            end += 1;
        }
        let segs: Vec<&str> = input[start..end].split('.').collect();
        if is_boundary
            && dots == 2
            && segs.len() == 3
            && segs[0].len() >= 8
            && segs[1].len() >= 8
            && segs[2].len() >= 4
        {
            out.push_str(&input[cursor..start]);
            out.push_str("[REDACTED]");
            cursor = end;
        } else {
            out.push_str(&input[cursor..start + 3]);
            cursor = start + 3;
        }
    }
    out.push_str(&input[cursor..]);
    out
}

fn redact_prefixed_tokens(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while let Some(rel) = input[cursor..].find(prefix) {
        let start = cursor + rel;
        let after_prefix = start + prefix.len();
        let tail_len = input[after_prefix..]
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
            .count();
        if tail_len >= 8 {
            out.push_str(&input[cursor..start]);
            out.push_str("[REDACTED]");
            cursor = after_prefix + tail_len;
        } else {
            out.push_str(&input[cursor..after_prefix]);
            cursor = after_prefix;
        }
    }
    out.push_str(&input[cursor..]);
    out
}

const BLOCKED_METADATA_IPV6: std::net::Ipv6Addr =
    std::net::Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254);

fn is_alt_numeric_ipv4_host(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    !labels.is_empty()
        && labels.iter().all(|l| {
            !l.is_empty()
                && (l.bytes().all(|b| b.is_ascii_digit())
                    || l.strip_prefix("0x")
                        .or_else(|| l.strip_prefix("0X"))
                        .is_some_and(|hex| {
                            !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit())
                        }))
        })
        && host.parse::<std::net::Ipv4Addr>().is_err()
}

fn is_blocked_metadata_or_link_local(host: &str) -> bool {
    let clean = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if clean.is_empty()
        || matches!(
            clean.as_str(),
            "169.254.169.254" | "metadata.google.internal" | "metadata.goog"
        )
    {
        return true;
    }
    if let Ok(ip) = clean.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => v4.is_link_local() || v4.is_unspecified(),
            std::net::IpAddr::V6(v6) => {
                v6 == BLOCKED_METADATA_IPV6
                    || v6.is_unspecified()
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
                    || v6.to_ipv4_mapped()
                        .is_some_and(|v4| v4.is_link_local() || v4.is_unspecified())
            }
        };
    }
    is_alt_numeric_ipv4_host(&clean)
}

pub(crate) fn validate_endpoint_url_strict(raw: &str) -> Result<(), String> {
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Custom provider base URL cannot contain whitespace or control characters.".to_string());
    }
    let lower = raw.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        &raw[8..8 + r.len()]
    } else if let Some(r) = lower.strip_prefix("http://") {
        &raw[7..7 + r.len()]
    } else {
        return Err("Custom provider base URL must begin with http:// or https://.".to_string());
    };
    let authority = rest.split(&['/', '?', '#'][..]).next().unwrap_or("");
    if authority.is_empty() {
        return Err("Custom provider base URL must include a valid hostname.".to_string());
    }
    if authority.contains('@') {
        return Err("Custom provider base URL must not embed credentials (user:pass@host).".to_string());
    }
    let host = if let Some(after_open) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = after_open.split_once(']') else {
            return Err("Custom provider base URL has an unclosed IPv6 literal.".to_string());
        };
        if ipv6.parse::<std::net::Ipv6Addr>().is_err() {
            return Err("Custom provider base URL has an invalid IPv6 literal.".to_string());
        }
        if let Some(port_str) = tail.strip_prefix(':') {
            if port_str.is_empty() || port_str.parse::<u16>().is_err() {
                return Err("Custom provider base URL has an invalid port.".to_string());
            }
        } else if !tail.is_empty() {
            return Err("Custom provider base URL has an invalid authority.".to_string());
        }
        format!("[{ipv6}]")
    } else if let Some((h, port_str)) = authority.rsplit_once(':') {
        if h.contains(':') {
            return Err("Custom provider base URL must bracket IPv6 addresses.".to_string());
        }
        if port_str.is_empty() || port_str.parse::<u16>().is_err() {
            return Err("Custom provider base URL has an invalid port.".to_string());
        }
        h.to_string()
    } else {
        authority.to_string()
    };
    if host.is_empty() || is_blocked_metadata_or_link_local(&host) {
        return Err("Custom provider base URL targets a disallowed metadata or link-local address.".to_string());
    }
    Ok(())
}

fn resolve_custom_models_url(base_url: Option<&str>) -> Result<String, String> {
    let raw = base_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Custom provider requires a valid http:// or https:// base URL.".to_string())?;
    validate_endpoint_url_strict(raw)?;
    let trimmed = raw.trim_end_matches('/');
    if trimmed.ends_with("/models") {
        Ok(trimmed.to_string())
    } else {
        Ok(format!("{trimmed}/models"))
    }
}

fn build_probe_target(
    provider: ProviderId,
    base_url: Option<&str>,
    api_key: Option<&str>,
) -> Result<(String, Vec<(String, String)>), String> {
    let mut headers = Vec::new();
    let url = match provider {
        ProviderId::Openrouter => {
            if let Some(key) = api_key {
                headers.push(("Authorization".to_string(), format!("Bearer {key}")));
            }
            "https://openrouter.ai/api/v1/auth/key".to_string()
        }
        ProviderId::Gemini => {
            if let Some(key) = api_key {
                headers.push(("x-goog-api-key".to_string(), key.to_string()));
            }
            "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1".to_string()
        }
        ProviderId::Openai => {
            if let Some(key) = api_key {
                headers.push(("Authorization".to_string(), format!("Bearer {key}")));
            }
            "https://api.openai.com/v1/models".to_string()
        }
        ProviderId::Claude => {
            if let Some(key) = api_key {
                headers.push(("x-api-key".to_string(), key.to_string()));
            }
            headers.push(("anthropic-version".to_string(), "2023-06-01".to_string()));
            "https://api.anthropic.com/v1/models".to_string()
        }
        ProviderId::Groq => {
            if let Some(key) = api_key {
                headers.push(("Authorization".to_string(), format!("Bearer {key}")));
            }
            "https://api.groq.com/openai/v1/models".to_string()
        }
        ProviderId::Custom => {
            if let Some(key) = api_key {
                headers.push(("Authorization".to_string(), format!("Bearer {key}")));
            }
            resolve_custom_models_url(base_url)?
        }
    };
    Ok((url, headers))
}

fn probe_slot(
    client: &dyn CredentialProbeClient,
    slot: CredentialSlotId,
    provider: ProviderId,
    model: &str,
    base_url: Option<&str>,
    api_key: Option<&str>,
) -> CredentialSlotReport {
    let clean_key = api_key.map(str::trim).filter(|k| !k.is_empty());
    let secrets: Vec<&str> = clean_key.into_iter().collect();
    let make_report = |status: CredentialValidationStatus,
                       message: String,
                       http_status: Option<u16>| CredentialSlotReport {
        slot,
        provider: provider.as_str().to_string(),
        model: model.to_string(),
        status,
        message,
        http_status,
    };

    if clean_key.is_none() && provider != ProviderId::Custom {
        return make_report(
            CredentialValidationStatus::MissingKey,
            format!(
                "No {} API key stored in macOS Keychain.",
                provider.as_str()
            ),
            None,
        );
    }

    let (url, headers) = match build_probe_target(provider, base_url, clean_key) {
        Ok(pair) => pair,
        Err(msg) => {
            return make_report(
                CredentialValidationStatus::ProviderError,
                redact_secrets(&msg, &secrets),
                None,
            );
        }
    };

    match client.get(&url, &headers, 10) {
        Ok(resp) if (200..300).contains(&resp.status) => make_report(
            CredentialValidationStatus::Valid,
            format!("Authenticated with {}.", provider.as_str()),
            Some(resp.status),
        ),
        Ok(resp) if resp.status == 401 || resp.status == 403 => make_report(
            CredentialValidationStatus::InvalidKey,
            format!(
                "{} rejected the configured API key (HTTP {}). Update it in Keychain and re-check.",
                provider.as_str(),
                resp.status
            ),
            Some(resp.status),
        ),
        Ok(resp) if resp.status == 429 => make_report(
            CredentialValidationStatus::RateLimited,
            format!(
                "{} rate-limited the validation request (HTTP 429). The key may still be valid; retry shortly.",
                provider.as_str()
            ),
            Some(resp.status),
        ),
        Ok(resp) => {
            let safe_snippet = redact_secrets(&resp.body_snippet, &secrets);
            let message = if safe_snippet.is_empty() {
                format!(
                    "{} returned unexpected HTTP {}.",
                    provider.as_str(),
                    resp.status
                )
            } else {
                format!(
                    "{} returned HTTP {}: {safe_snippet}",
                    provider.as_str(),
                    resp.status
                )
            };
            make_report(
                CredentialValidationStatus::ProviderError,
                message,
                Some(resp.status),
            )
        }
        Err(err) => make_report(
            CredentialValidationStatus::Unreachable,
            format!(
                "Could not reach {}: {}",
                provider.as_str(),
                redact_secrets(&err, &secrets)
            ),
            None,
        ),
    }
}

pub fn validate_runtime_credentials(
    runtime: &RuntimeConfig,
    client: &dyn CredentialProbeClient,
) -> CredentialValidationSnapshot {
    let fast_report = probe_slot(
        client,
        CredentialSlotId::FastRouter,
        runtime.fast_router.provider,
        &runtime.fast_router.model,
        runtime.fast_router.base_url.as_deref(),
        runtime.fast_router.api_key.as_deref(),
    );
    let vision_report = probe_slot(
        client,
        CredentialSlotId::VisionComputerUse,
        runtime.vision_computer_use.provider,
        &runtime.vision_computer_use.model,
        runtime.vision_computer_use.base_url.as_deref(),
        runtime.vision_computer_use.api_key.as_deref(),
    );
    let stt_provider = match runtime.stt.provider {
        SttProviderId::Groq => ProviderId::Groq,
        SttProviderId::Openai => ProviderId::Openai,
    };
    let stt_report = probe_slot(
        client,
        CredentialSlotId::Stt,
        stt_provider,
        &runtime.stt.model,
        None,
        runtime.stt.api_key.as_deref(),
    );

    let slots = vec![fast_report, vision_report, stt_report];
    let all_valid = slots
        .iter()
        .all(|s| s.status == CredentialValidationStatus::Valid);
    CredentialValidationSnapshot { slots, all_valid }
}

pub fn validate_configured_credentials(
    settings: &ByokSettingsManager,
    client: &dyn CredentialProbeClient,
) -> Result<CredentialValidationSnapshot, String> {
    let (_rev, runtime) = settings.resolve_runtime_config().map_err(String::from)?;
    Ok(validate_runtime_credentials(&runtime, client))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keychain::test_support::InMemoryKeychainAdapter;
    use crate::keychain::KeychainStore;
    use crate::settings::{LlmSlotConfig, SttConfig, TtsConfig};
    use std::sync::{Arc, Mutex};

    type RecordedRequest = (String, Vec<(String, String)>);
    type ProbeHandler = dyn Fn(&str) -> Result<HttpProbeResponse, String> + Send + Sync;

    struct FakeProbe {
        responses: Mutex<Vec<RecordedRequest>>,
        handler: Box<ProbeHandler>,
    }

    impl CredentialProbeClient for FakeProbe {
        fn get(
            &self,
            url: &str,
            headers: &[(String, String)],
            _timeout_secs: u64,
        ) -> Result<HttpProbeResponse, String> {
            self.responses
                .lock()
                .unwrap()
                .push((url.to_string(), headers.to_vec()));
            (self.handler)(url)
        }
    }

    #[test]
    fn validates_all_three_slots_and_redacts_secrets_in_errors() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ultron-cred-test-{nanos}"));
        let mgr = ByokSettingsManager::load_or_default(
            dir.join("byok_settings.json"),
            KeychainStore::new(Arc::new(InMemoryKeychainAdapter::new())),
        )
        .unwrap();

        let groq_key = "gsk_super_secret_groq_99999";
        let gemini_key = "AIzaSySecretGeminiKey99999";
        mgr.set_provider_api_key(ProviderId::Groq, groq_key).unwrap();
        mgr.set_provider_api_key(ProviderId::Gemini, gemini_key).unwrap();
        mgr.update_slots(
            LlmSlotConfig {
                provider: ProviderId::Groq,
                model: "llama-3.3-70b-versatile".to_string(),
                base_url: None,
            },
            LlmSlotConfig {
                provider: ProviderId::Gemini,
                model: "gemini-2.5-flash".to_string(),
                base_url: None,
            },
        )
        .unwrap();
        mgr.update_speech(
            SttConfig {
                provider: SttProviderId::Openai,
                model: "whisper-large-v3-turbo".to_string(),
            },
            TtsConfig::default(),
        )
        .unwrap();

        let probe = FakeProbe {
            responses: Mutex::new(Vec::new()),
            handler: Box::new(|url| {
                if url.contains("groq.com") {
                    Ok(HttpProbeResponse {
                        status: 200,
                        body_snippet: "ok".to_string(),
                    })
                } else if url.contains("googleapis.com") {
                    Err("TLS failure echoing AIzaSySecretGeminiKey99999 and sk-ant-leaked123456"
                        .to_string())
                } else {
                    Ok(HttpProbeResponse {
                        status: 401,
                        body_snippet: "unauthorized".to_string(),
                    })
                }
            }),
        };

        let result = validate_configured_credentials(&mgr, &probe).expect("validate credentials");
        assert!(!result.all_valid);
        assert_eq!(result.slots.len(), 3);
        assert_eq!(result.slots[0].status, CredentialValidationStatus::Valid);
        assert_eq!(
            result.slots[1].status,
            CredentialValidationStatus::Unreachable
        );
        assert!(!result.slots[1].message.contains(gemini_key));
        assert!(!result.slots[1].message.contains("sk-ant-leaked123456"));
        assert!(result.slots[1].message.contains("[REDACTED]"));
        assert_eq!(
            result.slots[2].status,
            CredentialValidationStatus::MissingKey
        );

        // Gemini key must travel in header, never query string!
        let recorded = probe.responses.lock().unwrap();
        let gemini_call = recorded.iter().find(|(u, _)| u.contains("googleapis.com")).unwrap();
        assert!(!gemini_call.0.contains(gemini_key));
        assert!(gemini_call
            .1
            .iter()
            .any(|(k, v)| k == "x-goog-api-key" && v == gemini_key));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_endpoint_allows_keyless_local_probe_and_rejects_header_injection() {
        let probe = FakeProbe {
            responses: Mutex::new(Vec::new()),
            handler: Box::new(|url| {
                assert_eq!(url, "http://127.0.0.1:11434/v1/models");
                Ok(HttpProbeResponse {
                    status: 200,
                    body_snippet: "{}".to_string(),
                })
            }),
        };
        let report = probe_slot(
            &probe,
            CredentialSlotId::FastRouter,
            ProviderId::Custom,
            "qwen2.5:7b",
            Some("http://127.0.0.1:11434/v1/"),
            None,
        );
        assert_eq!(report.status, CredentialValidationStatus::Valid);
        assert!(escape_curl_config_value("ok\nheader = evil").is_err());

        for bad in [
            "https://user:pass@example.com/v1",
            "http://169.254.169.254/latest/meta-data",
            "http://[fd00:ec2::254]/v1",
            "http://[fd00:0ec2::254]/v1",
            "http://[::ffff:169.254.169.254]/v1",
            "http://a:b:8080/v1",
            "http://2852039166/v1",
            "http://0xa9fea9fe/v1",
            "http://metadata.google.internal/v1",
            "http://0.0.0.0:11434/v1",
            "https://example.com:notaport/v1",
        ] {
            assert!(
                resolve_custom_models_url(Some(bad)).is_err(),
                "expected rejection for {bad}"
            );
        }

        let redacted = redact_secrets(
            "hf_abcdefghijkl ghp_1234567890ab github_pat_1234567890ab AKIAIOSFODNN7EXAMPLE xi_abcdefghijkl eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c",
            &[],
        );
        for leaked in [
            "hf_abcdefghijkl",
            "ghp_1234567890ab",
            "github_pat_1234567890ab",
            "AKIAIOSFODNN7EXAMPLE",
            "xi_abcdefghijkl",
            "eyJhbGciOiJIUzI1NiJ9",
        ] {
            assert!(!redacted.contains(leaked), "leaked token prefix in: {redacted}");
        }
    }
}
