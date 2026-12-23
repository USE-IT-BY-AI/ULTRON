use super::{run_checked_command, run_osascript, OsToolError};

const MAX_PAGE_TEXT_CHARS: usize = 4_000;
const MAX_JS_RESULT_CHARS: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserKind {
    Safari,
    Chrome,
    Arc,
}

impl BrowserKind {
    pub fn parse(raw: &str) -> Result<Self, OsToolError> {
        match raw.trim().to_lowercase().replace(['_', '-'], " ").as_str() {
            "safari" => Ok(Self::Safari),
            "chrome" | "google chrome" => Ok(Self::Chrome),
            "arc" => Ok(Self::Arc),
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported browser '{other}' (expected Safari, Google Chrome, or Arc)"
            ))),
        }
    }

    pub fn app_name(self) -> &'static str {
        match self {
            Self::Safari => "Safari",
            Self::Chrome => "Google Chrome",
            Self::Arc => "Arc",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchEngine {
    #[default]
    Google,
    DuckDuckGo,
    Bing,
}

impl SearchEngine {
    pub fn parse(raw: Option<&str>) -> Result<Self, OsToolError> {
        match raw
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .as_deref()
        {
            None | Some("google") => Ok(Self::Google),
            Some("duckduckgo" | "ddg") => Ok(Self::DuckDuckGo),
            Some("bing") => Ok(Self::Bing),
            Some(other) => Err(OsToolError::InvalidInput(format!(
                "unsupported search engine '{other}' (expected google, duckduckgo, or bing)"
            ))),
        }
    }

    pub fn search_url(self, query: &str) -> Result<String, OsToolError> {
        let trimmed = query.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            return Err(OsToolError::InvalidInput(
                "search query cannot be empty or contain control characters".to_string(),
            ));
        }
        let encoded = encode_url_query(trimmed);
        Ok(match self {
            Self::Google => format!("https://www.google.com/search?q={encoded}"),
            Self::DuckDuckGo => format!("https://duckduckgo.com/?q={encoded}"),
            Self::Bing => format!("https://www.bing.com/search?q={encoded}"),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveTabInfo {
    pub browser: String,
    pub title: String,
    pub url: String,
}

pub(crate) fn validate_http_url(raw: &str) -> Result<String, OsToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(OsToolError::InvalidInput(
            "URL cannot be empty or contain whitespace/control characters".to_string(),
        ));
    }
    let lowered = trimmed.to_ascii_lowercase();
    let rest = if let Some(r) = lowered.strip_prefix("https://") {
        r
    } else if let Some(r) = lowered.strip_prefix("http://") {
        r
    } else {
        return Err(OsToolError::InvalidInput(
            "only http:// and https:// URLs are supported".to_string(),
        ));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    let host = host_port.split(':').next().unwrap_or("");
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return Err(OsToolError::InvalidInput(format!(
            "invalid HTTP(S) host in URL '{trimmed}'"
        )));
    }
    Ok(trimmed.to_string())
}

pub(crate) fn encode_url_query(query: &str) -> String {
    let mut encoded = String::with_capacity(query.len());
    for byte in query.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(*byte as char);
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(&mut encoded, "%{byte:02X}");
            }
        }
    }
    encoded
}

const SAFE_READ_ONLY_JS: &[&str] = &[
    "document.title",
    "document.URL",
    "window.location.href",
    "location.href",
    "document.body.innerText",
    "document.body.textContent",
    "document.documentElement.innerText",
    "document.documentElement.textContent",
    "document.getSelection().toString()",
    "window.getSelection().toString()",
    "window.scrollY",
    "window.scrollX",
    "document.documentElement.scrollHeight",
    "document.body.scrollHeight",
    "window.innerHeight",
    "window.innerWidth",
];

fn is_safe_scroll_arg(raw: &str) -> bool {
    let arg = raw.trim();
    if matches!(
        arg,
        "window.innerHeight"
            | "-window.innerHeight"
            | "window.innerWidth"
            | "-window.innerWidth"
            | "document.body.scrollHeight"
            | "document.documentElement.scrollHeight"
    ) {
        return true;
    }
    let digits = arg.strip_prefix('-').unwrap_or(arg);
    (1..=5).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Fail-closed allowlist for read-only and scroll-only browser JS expressions.
/// Anything outside this exact allowlist MUST pass through the Confirmation Gate.
pub fn is_safe_browser_js(js_code: &str) -> bool {
    let trimmed = js_code.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    let normalized = trimmed.strip_suffix(';').map(str::trim).unwrap_or(trimmed);
    if normalized.is_empty() || normalized.contains(';') {
        return false;
    }
    if SAFE_READ_ONLY_JS.contains(&normalized) {
        return true;
    }
    let args_str = normalized
        .strip_prefix("window.scrollBy(")
        .or_else(|| normalized.strip_prefix("window.scrollTo("))
        .and_then(|rest| rest.strip_suffix(')'));
    let Some(args_str) = args_str else {
        return false;
    };
    if args_str.contains('(') || args_str.contains(')') {
        return false;
    }
    let mut parts = args_str.split(',');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(x), Some(y), None) => is_safe_scroll_arg(x) && is_safe_scroll_arg(y),
        _ => false,
    }
}

fn truncate_chars(raw: &str, max_chars: usize) -> String {
    if raw.chars().count() <= max_chars {
        raw.to_string()
    } else {
        let mut out: String = raw.chars().take(max_chars).collect();
        out.push_str("...");
        out
    }
}

pub trait BrowserAdapter: Send + Sync {
    fn open_url(&self, url: &str, browser: Option<BrowserKind>) -> Result<(), OsToolError>;
    fn web_search(
        &self,
        query: &str,
        engine: SearchEngine,
        browser: Option<BrowserKind>,
    ) -> Result<String, OsToolError>;
    fn get_active_tab(&self, browser: BrowserKind) -> Result<ActiveTabInfo, OsToolError>;
    fn extract_page_text(&self, browser: BrowserKind) -> Result<String, OsToolError>;
    fn add_to_reading_list(&self, url: &str, title: Option<&str>) -> Result<(), OsToolError>;
    fn run_javascript(&self, browser: BrowserKind, js_code: &str) -> Result<String, OsToolError>;
}

#[derive(Default)]
pub struct MacOsBrowserAdapter;

impl BrowserAdapter for MacOsBrowserAdapter {
    fn open_url(&self, url: &str, browser: Option<BrowserKind>) -> Result<(), OsToolError> {
        let validated = validate_http_url(url)?;
        match browser {
            Some(kind) => {
                run_checked_command(
                    "/usr/bin/open",
                    &["-a", kind.app_name(), "--", &validated],
                    "open URL in browser",
                )?;
            }
            None => {
                run_checked_command("/usr/bin/open", &["--", &validated], "open URL")?;
            }
        }
        Ok(())
    }

    fn web_search(
        &self,
        query: &str,
        engine: SearchEngine,
        browser: Option<BrowserKind>,
    ) -> Result<String, OsToolError> {
        let search_url = engine.search_url(query)?;
        self.open_url(&search_url, browser)?;
        Ok(search_url)
    }

    fn get_active_tab(&self, browser: BrowserKind) -> Result<ActiveTabInfo, OsToolError> {
        let script = match browser {
            BrowserKind::Safari => {
                r#"tell application "Safari"
    set t to current tab of front window
    return (URL of t) & linefeed & (name of t)
end tell"#
            }
            BrowserKind::Chrome => {
                r#"tell application "Google Chrome"
    set t to active tab of front window
    return (URL of t) & linefeed & (title of t)
end tell"#
            }
            BrowserKind::Arc => {
                r#"tell application "Arc"
    set t to active tab of front window
    return (URL of t) & linefeed & (title of t)
end tell"#
            }
        };
        let out = run_osascript(script, &[], "read active browser tab")?;
        let (url, title) = out.split_once('\n').unwrap_or((out.as_str(), ""));
        Ok(ActiveTabInfo {
            browser: browser.app_name().to_string(),
            title: title.trim().to_string(),
            url: url.trim().to_string(),
        })
    }

    fn extract_page_text(&self, browser: BrowserKind) -> Result<String, OsToolError> {
        let script = match browser {
            BrowserKind::Safari => {
                r#"tell application "Safari"
    return text of current tab of front window
end tell"#
            }
            BrowserKind::Chrome => {
                r#"tell application "Google Chrome"
    return execute active tab of front window javascript "document.body ? document.body.innerText : ''"
end tell"#
            }
            BrowserKind::Arc => {
                r#"tell application "Arc"
    return execute active tab of front window javascript "document.body ? document.body.innerText : ''"
end tell"#
            }
        };
        let out = run_osascript(script, &[], "extract browser page text")?;
        Ok(truncate_chars(&out, MAX_PAGE_TEXT_CHARS))
    }

    fn add_to_reading_list(&self, url: &str, title: Option<&str>) -> Result<(), OsToolError> {
        let validated = validate_http_url(url)?;
        let clean_title = title.map(str::trim).unwrap_or("");
        if clean_title.chars().any(char::is_control) {
            return Err(OsToolError::InvalidInput(
                "reading list title cannot contain control characters".to_string(),
            ));
        }
        let script = r#"on run argv
set itemUrl to item 1 of argv
set itemTitle to item 2 of argv
tell application "Safari"
    if itemTitle is "" then
        add reading list item itemUrl
    else
        add reading list item itemUrl with title itemTitle
    end if
end tell
end run"#;
        run_osascript(
            script,
            &[&validated, clean_title],
            "add URL to Safari Reading List",
        )?;
        Ok(())
    }

    fn run_javascript(&self, browser: BrowserKind, js_code: &str) -> Result<String, OsToolError> {
        let trimmed = js_code.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return Err(OsToolError::InvalidInput(
                "js_code cannot be empty or contain NUL bytes".to_string(),
            ));
        }
        let script = match browser {
            BrowserKind::Safari => {
                r#"on run argv
set jsCode to item 1 of argv
tell application "Safari"
    return do JavaScript jsCode in current tab of front window
end tell
end run"#
            }
            BrowserKind::Chrome => {
                r#"on run argv
set jsCode to item 1 of argv
tell application "Google Chrome"
    return execute active tab of front window javascript jsCode
end tell
end run"#
            }
            BrowserKind::Arc => {
                r#"on run argv
set jsCode to item 1 of argv
tell application "Arc"
    return execute active tab of front window javascript jsCode
end tell
end run"#
            }
        };
        let out = run_osascript(script, &[trimmed], "run JavaScript in browser")?;
        Ok(truncate_chars(&out, MAX_JS_RESULT_CHARS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_and_search_engine_parsing_and_url_validation() {
        assert_eq!(BrowserKind::parse("safari").unwrap(), BrowserKind::Safari);
        assert_eq!(BrowserKind::parse("chrome").unwrap(), BrowserKind::Chrome);
        assert_eq!(
            BrowserKind::parse("Google Chrome").unwrap(),
            BrowserKind::Chrome
        );
        assert_eq!(BrowserKind::parse("Arc").unwrap(), BrowserKind::Arc);
        assert!(BrowserKind::parse("curl").is_err());

        assert_eq!(
            SearchEngine::Google.search_url("Rust CoreAudio").unwrap(),
            "https://www.google.com/search?q=Rust%20CoreAudio"
        );
        assert_eq!(
            SearchEngine::parse(Some("ddg"))
                .unwrap()
                .search_url("ULTRON")
                .unwrap(),
            "https://duckduckgo.com/?q=ULTRON"
        );
        assert!(SearchEngine::parse(Some("unknown")).is_err());
        assert!(validate_http_url("https://github.com/USE-IT-BY-AI/ULTRON").is_ok());
        assert!(validate_http_url("javascript:alert(1)").is_err());
        assert!(validate_http_url("file:///etc/passwd").is_err());
    }

    #[test]
    fn js_allowlist_is_strict_and_fail_closed() {
        let safe_cases = [
            "document.title",
            "  document.title;  ",
            "document.URL",
            "window.location.href",
            "document.body.innerText",
            "window.getSelection().toString()",
            "window.scrollBy(0, 400)",
            "window.scrollBy(0, -400);",
            "window.scrollTo(0, 0)",
            "window.scrollBy(0, window.innerHeight)",
            "window.scrollTo(0, document.body.scrollHeight)",
        ];
        for expr in safe_cases {
            assert!(is_safe_browser_js(expr), "expected safe JS: {expr}");
        }

        let sensitive_cases = [
            "",
            "   ",
            "document.title; fetch('https://evil.test')",
            "document.title\nfetch('https://evil.test')",
            "document.cookie",
            "localStorage.getItem('token')",
            "document.querySelector('video').pause()",
            "document.forms[0].submit()",
            "window.scrollBy(0, alert(1))",
            "window.scrollBy(0, 100); document.body.innerHTML=''",
            "window.scrollTo(0, 999999)",
            "eval('1+1')",
            "window.location.href = 'https://evil.test'",
            "/* comment */ document.title",
        ];
        for expr in sensitive_cases {
            assert!(!is_safe_browser_js(expr), "expected sensitive JS: {expr}");
        }
    }
}
