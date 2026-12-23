use super::{run_checked_command, run_osascript, wait_slot_timeout, OsToolError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativePromptKind {
    #[default]
    Alert,
    Dialog,
    Choose,
}

impl NativePromptKind {
    pub fn parse(raw: Option<&str>) -> Result<Self, OsToolError> {
        match raw
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .as_deref()
        {
            None | Some("alert" | "display_alert") => Ok(Self::Alert),
            Some("dialog" | "display_dialog" | "prompt") => Ok(Self::Dialog),
            Some("choose" | "choose_from_list" | "list") => Ok(Self::Choose),
            Some(other) => Err(OsToolError::InvalidInput(format!(
                "unsupported prompt kind '{other}' (expected alert, dialog, or choose)"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativePromptRequest {
    pub kind: NativePromptKind,
    pub title: String,
    pub message: String,
    pub buttons: Vec<String>,
    pub items: Vec<String>,
    pub default_answer: Option<String>,
}

pub fn validate_vnc_host(raw: &str) -> Result<String, OsToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '?' | '#' | '\\'))
    {
        return Err(OsToolError::InvalidInput(format!(
            "invalid VNC host '{raw}'"
        )));
    }
    let host_port = match trimmed.split_once('@') {
        Some((user, rest)) => {
            if user.is_empty() || rest.is_empty() || rest.contains('@') {
                return Err(OsToolError::InvalidInput(format!(
                    "invalid VNC user@host '{raw}'"
                )));
            }
            rest
        }
        None => trimmed,
    };
    let host = if let Some(after_bracket) = host_port.strip_prefix('[') {
        let Some((ipv6, tail)) = after_bracket.split_once(']') else {
            return Err(OsToolError::InvalidInput(format!(
                "unclosed IPv6 host '{raw}'"
            )));
        };
        if ipv6.is_empty()
            || !ipv6
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return Err(OsToolError::InvalidInput(format!(
                "invalid IPv6 host '{raw}'"
            )));
        }
        if !tail.is_empty() {
            let port_str = tail.strip_prefix(':').ok_or_else(|| {
                OsToolError::InvalidInput(format!("invalid port suffix in VNC host '{raw}'"))
            })?;
            let port: u16 = port_str.parse().map_err(|_| {
                OsToolError::InvalidInput(format!("invalid port in VNC host '{raw}'"))
            })?;
            if port == 0 {
                return Err(OsToolError::InvalidInput(
                    "VNC port must be between 1 and 65535".to_string(),
                ));
            }
        }
        ipv6
    } else if let Some((h, port_str)) = host_port.rsplit_once(':') {
        let port: u16 = port_str.parse().map_err(|_| {
            OsToolError::InvalidInput(format!("invalid port in VNC host '{raw}'"))
        })?;
        if port == 0 {
            return Err(OsToolError::InvalidInput(
                "VNC port must be between 1 and 65535".to_string(),
            ));
        }
        h
    } else {
        host_port
    };
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return Err(OsToolError::InvalidInput(format!(
            "invalid VNC host '{raw}'"
        )));
    }
    if !host_port.starts_with('[')
        && !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return Err(OsToolError::InvalidInput(format!(
            "VNC host contains unsupported characters: '{raw}'"
        )));
    }
    Ok(trimmed.to_string())
}

pub fn validate_terminal_app(raw: Option<&str>) -> Result<&'static str, OsToolError> {
    match raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .as_deref()
    {
        None | Some("terminal" | "terminal.app") => Ok("Terminal"),
        Some(other) => Err(OsToolError::InvalidInput(format!(
            "unsupported terminal_app '{other}' (only 'Terminal' is supported via Terminal.sdef)"
        ))),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationRequest {
    pub title: String,
    pub body: String,
    pub subtitle: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationBackend {
    UserNotifications(String),
    OsascriptUnbundledFallback,
}

pub fn select_notification_backend(bundle_id: Option<String>) -> NotificationBackend {
    match bundle_id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        Some(id) => NotificationBackend::UserNotifications(id),
        None => NotificationBackend::OsascriptUnbundledFallback,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationDelivery {
    pub backend: NotificationBackend,
}

pub fn current_bundle_identifier() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        objc2_foundation::NSBundle::mainBundle()
            .bundleIdentifier()
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty())
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

pub trait UtilityAdapter: Send + Sync {
    fn read_clipboard(&self) -> Result<Option<String>, OsToolError>;
    fn write_clipboard(&self, text: &str) -> Result<(), OsToolError>;
    fn send_notification(
        &self,
        notification: &NotificationRequest,
    ) -> Result<NotificationDelivery, OsToolError>;
    fn run_terminal_command(
        &self,
        _command: &str,
        _terminal_app: Option<&str>,
    ) -> Result<String, OsToolError> {
        Err(OsToolError::Execution(
            "run_terminal_command is not implemented for this adapter".to_string(),
        ))
    }
    fn connect_screen_sharing(&self, _host: &str) -> Result<String, OsToolError> {
        Err(OsToolError::Execution(
            "connect_screen_sharing is not implemented for this adapter".to_string(),
        ))
    }
    fn show_native_prompt(&self, _prompt: &NativePromptRequest) -> Result<String, OsToolError> {
        Err(OsToolError::Execution(
            "show_native_prompt is not implemented for this adapter".to_string(),
        ))
    }
}

#[derive(Default)]
pub struct MacOsUtilityAdapter;

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::{NSError, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
        UNNotificationSound, UNUserNotificationCenter,
    };
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    const NOTIFY_TIMEOUT: Duration = Duration::from_secs(5);

    pub fn pasteboard_read() -> Option<String> {
        let pb = NSPasteboard::generalPasteboard();
        unsafe { pb.stringForType(NSPasteboardTypeString) }.map(|s| s.to_string())
    }

    pub fn pasteboard_write(text: &str) -> Result<(), OsToolError> {
        let pb = NSPasteboard::generalPasteboard();
        let _ = pb.clearContents();
        let ns_text = NSString::from_str(text);
        let ok = unsafe { pb.setString_forType(&ns_text, NSPasteboardTypeString) };
        if ok {
            Ok(())
        } else {
            Err(OsToolError::Execution(
                "NSPasteboard failed to write text".to_string(),
            ))
        }
    }

    pub fn send_via_user_notifications(
        req: &NotificationRequest,
        bundle_id: String,
    ) -> Result<NotificationDelivery, OsToolError> {
        let center = UNUserNotificationCenter::currentNotificationCenter();

        let auth_slot = Arc::new((Mutex::new(None::<Result<bool, String>>), Condvar::new()));
        let auth_cb_slot = auth_slot.clone();
        let auth_block = RcBlock::new(move |granted: Bool, err_ptr: *mut NSError| {
            let res = if !err_ptr.is_null() {
                Err(unsafe { (&*err_ptr).localizedDescription().to_string() })
            } else {
                Ok(granted.as_bool())
            };
            if let Ok(mut guard) = auth_cb_slot.0.lock() {
                *guard = Some(res);
                auth_cb_slot.1.notify_all();
            }
        });
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &auth_block,
        );
        match wait_slot_timeout(
            &auth_slot,
            NOTIFY_TIMEOUT,
            "notification authorization timed out",
        )? {
            Ok(true) => {}
            Ok(false) => {
                return Err(OsToolError::PermissionDenied(
                    "Notification permission was denied for ULTRON.".to_string(),
                ));
            }
            Err(err) => {
                return Err(OsToolError::Execution(format!(
                    "notification authorization failed: {err}"
                )));
            }
        }

        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&req.title));
        content.setBody(&NSString::from_str(&req.body));
        if let Some(ref sub) = req.subtitle {
            if !sub.trim().is_empty() {
                content.setSubtitle(&NSString::from_str(sub));
            }
        }
        let sound = UNNotificationSound::defaultSound();
        content.setSound(Some(&sound));

        let id_str = format!(
            "ultron-notify-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&id_str),
            &content,
            None,
        );

        let add_slot = Arc::new((Mutex::new(None::<Result<(), String>>), Condvar::new()));
        let add_cb_slot = add_slot.clone();
        let add_block = RcBlock::new(move |err_ptr: *mut NSError| {
            let res = if !err_ptr.is_null() {
                Err(unsafe { (&*err_ptr).localizedDescription().to_string() })
            } else {
                Ok(())
            };
            if let Ok(mut guard) = add_cb_slot.0.lock() {
                *guard = Some(res);
                add_cb_slot.1.notify_all();
            }
        });
        center.addNotificationRequest_withCompletionHandler(&request, Some(&add_block));
        wait_slot_timeout(
            &add_slot,
            NOTIFY_TIMEOUT,
            "adding notification request timed out",
        )?
            .map_err(|e| OsToolError::Execution(format!("notification delivery failed: {e}")))?;

        Ok(NotificationDelivery {
            backend: NotificationBackend::UserNotifications(bundle_id),
        })
    }

    pub fn send_via_osascript_fallback(
        req: &NotificationRequest,
    ) -> Result<NotificationDelivery, OsToolError> {
        let subtitle = req.subtitle.as_deref().unwrap_or("");
        let script = r#"on run argv
            set bodyText to item 1 of argv
            set titleText to item 2 of argv
            set subText to item 3 of argv
            if subText is "" then
                display notification bodyText with title titleText
            else
                display notification bodyText with title titleText subtitle subText
            end if
        end run"#;
        run_osascript(
            script,
            &[&req.body, &req.title, subtitle],
            "osascript notification failed",
        )?;
        Ok(NotificationDelivery {
            backend: NotificationBackend::OsascriptUnbundledFallback,
        })
    }
}

impl UtilityAdapter for MacOsUtilityAdapter {
    #[cfg(target_os = "macos")]
    fn read_clipboard(&self) -> Result<Option<String>, OsToolError> {
        Ok(imp::pasteboard_read())
    }

    #[cfg(not(target_os = "macos"))]
    fn read_clipboard(&self) -> Result<Option<String>, OsToolError> {
        Err(OsToolError::Execution("Clipboard is only supported on macOS".to_string()))
    }

    #[cfg(target_os = "macos")]
    fn write_clipboard(&self, text: &str) -> Result<(), OsToolError> {
        imp::pasteboard_write(text)
    }

    #[cfg(not(target_os = "macos"))]
    fn write_clipboard(&self, _text: &str) -> Result<(), OsToolError> {
        Err(OsToolError::Execution("Clipboard is only supported on macOS".to_string()))
    }

    #[cfg(target_os = "macos")]
    fn send_notification(
        &self,
        notification: &NotificationRequest,
    ) -> Result<NotificationDelivery, OsToolError> {
        if notification.title.trim().is_empty() && notification.body.trim().is_empty() {
            return Err(OsToolError::InvalidInput(
                "notification title or body is required".to_string(),
            ));
        }
        // UNUserNotificationCenter throws an uncaught Obj-C exception when CFBundleIdentifier is absent.
        match select_notification_backend(current_bundle_identifier()) {
            NotificationBackend::UserNotifications(bundle_id) => {
                imp::send_via_user_notifications(notification, bundle_id)
            }
            NotificationBackend::OsascriptUnbundledFallback => {
                imp::send_via_osascript_fallback(notification)
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn send_notification(
        &self,
        _notification: &NotificationRequest,
    ) -> Result<NotificationDelivery, OsToolError> {
        Err(OsToolError::Execution(
            "Notifications are only supported on macOS".to_string(),
        ))
    }

    fn run_terminal_command(
        &self,
        command: &str,
        terminal_app: Option<&str>,
    ) -> Result<String, OsToolError> {
        let app = validate_terminal_app(terminal_app)?;
        let clean_cmd = command.trim();
        if clean_cmd.is_empty() || clean_cmd.contains('\0') {
            return Err(OsToolError::InvalidInput(
                "command cannot be empty or contain NUL bytes".to_string(),
            ));
        }
        let script = r#"on run argv
set shellCmd to item 1 of argv
tell application "Terminal"
    activate
    do script shellCmd
end tell
end run"#;
        run_osascript(script, &[clean_cmd], "run command in Terminal")?;
        Ok(app.to_string())
    }

    fn connect_screen_sharing(&self, host: &str) -> Result<String, OsToolError> {
        let validated = validate_vnc_host(host)?;
        let url = format!("vnc://{validated}");
        run_checked_command("/usr/bin/open", &["--", &url], "open Screen Sharing VNC")?;
        Ok(validated)
    }

    fn show_native_prompt(&self, prompt: &NativePromptRequest) -> Result<String, OsToolError> {
        let title = prompt.title.trim();
        let message = prompt.message.trim();
        if title.is_empty() && message.is_empty() {
            return Err(OsToolError::InvalidInput(
                "prompt title or message is required".to_string(),
            ));
        }
        if title.contains('\0') || message.contains('\0') {
            return Err(OsToolError::InvalidInput(
                "prompt title/message cannot contain NUL bytes".to_string(),
            ));
        }
        let cleaned_buttons: Vec<&str> = prompt
            .buttons
            .iter()
            .map(|b| b.trim())
            .filter(|b| !b.is_empty() && !b.contains('\0'))
            .take(3)
            .collect();
        match prompt.kind {
            NativePromptKind::Alert => {
                let mut argv = vec![title, message];
                argv.extend_from_slice(&cleaned_buttons);
                let script = r#"on run argv
set titleText to item 1 of argv
set msgText to item 2 of argv
if (count of argv) > 2 then
    set btnList to items 3 thru (count of argv) of argv
    set res to display alert titleText message msgText buttons btnList
else
    set res to display alert titleText message msgText
end if
return button returned of res
end run"#;
                run_osascript(script, &argv, "show native alert")
            }
            NativePromptKind::Dialog => {
                let default_ans = prompt.default_answer.as_deref().unwrap_or("");
                let has_default = if prompt.default_answer.is_some() {
                    "true"
                } else {
                    "false"
                };
                let mut argv = vec![title, message, has_default, default_ans];
                argv.extend_from_slice(&cleaned_buttons);
                let script = r#"on run argv
set titleText to item 1 of argv
set msgText to item 2 of argv
set hasDefault to ((item 3 of argv) is "true")
set defaultText to item 4 of argv
if hasDefault then
    if (count of argv) > 4 then
        set btnList to items 5 thru (count of argv) of argv
        set res to display dialog msgText with title titleText default answer defaultText buttons btnList
    else
        set res to display dialog msgText with title titleText default answer defaultText
    end if
    return (button returned of res) & "|" & (text returned of res)
else
    if (count of argv) > 4 then
        set btnList to items 5 thru (count of argv) of argv
        set res to display dialog msgText with title titleText buttons btnList
    else
        set res to display dialog msgText with title titleText
    end if
    return button returned of res
end if
end run"#;
                run_osascript(script, &argv, "show native dialog")
            }
            NativePromptKind::Choose => {
                let items: Vec<&str> = prompt
                    .items
                    .iter()
                    .map(|i| i.trim())
                    .filter(|i| !i.is_empty() && !i.contains('\0'))
                    .collect();
                if items.is_empty() {
                    return Err(OsToolError::InvalidInput(
                        "items list is required for choose prompt".to_string(),
                    ));
                }
                let mut argv = vec![title, message];
                argv.extend_from_slice(&items);
                let script = r#"on run argv
set titleText to item 1 of argv
set msgText to item 2 of argv
set choiceList to items 3 thru (count of argv) of argv
set picked to choose from list choiceList with title titleText with prompt msgText
if picked is false then return "cancelled"
return item 1 of picked
end run"#;
                run_osascript(script, &argv, "show native choose list")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_utility_reads_clipboard_and_checks_bundle_id_without_crashing() {
        let util = MacOsUtilityAdapter;
        // Read-only clipboard check (never mutates the Owner's real clipboard in automated tests)
        let _ = util.read_clipboard().expect("NSPasteboard read succeeds");
        // Unbundled cargo test runner has no CFBundleIdentifier; calling current_bundle_identifier
        // must safely return None instead of invoking UNUserNotificationCenter.
        assert_eq!(current_bundle_identifier(), None);
        assert_eq!(
            select_notification_backend(Some("com.ultron.assistant".to_string())),
            NotificationBackend::UserNotifications("com.ultron.assistant".to_string())
        );
        assert_eq!(
            select_notification_backend(None),
            NotificationBackend::OsascriptUnbundledFallback
        );
        assert!(matches!(
            util.send_notification(&NotificationRequest {
                title: "".to_string(),
                body: "".to_string(),
                subtitle: None,
            }),
            Err(OsToolError::InvalidInput(_))
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn osascript_separator_treats_leading_dash_body_as_argument() {
        let out = run_osascript(
            "on run argv\nreturn item 1 of argv\nend run",
            &["-e-not-a-flag-body", "Title", "Subtitle"],
            "leading dash test",
        )
        .expect("run_osascript must pass -- before argv");
        assert_eq!(out, "-e-not-a-flag-body");
    }

    #[test]
    fn vnc_host_and_terminal_app_validation_reject_bad_inputs() {
        assert_eq!(validate_vnc_host("mac-mini.local").unwrap(), "mac-mini.local");
        assert_eq!(validate_vnc_host("admin@192.168.1.50:5900").unwrap(), "admin@192.168.1.50:5900");
        assert_eq!(validate_vnc_host("[::1]:5900").unwrap(), "[::1]:5900");
        assert!(validate_vnc_host("").is_err());
        assert!(validate_vnc_host("-a Finder").is_err());
        assert!(validate_vnc_host("host/path").is_err());
        assert!(validate_vnc_host("host:0").is_err());
        assert!(validate_vnc_host("host:99999").is_err());
        assert!(validate_vnc_host("host name").is_err());
        assert!(validate_vnc_host("a@b@c").is_err());

        assert_eq!(validate_terminal_app(None).unwrap(), "Terminal");
        assert_eq!(validate_terminal_app(Some("terminal")).unwrap(), "Terminal");
        assert!(validate_terminal_app(Some("UnknownTerm")).is_err());

        assert_eq!(NativePromptKind::parse(None).unwrap(), NativePromptKind::Alert);
        assert_eq!(NativePromptKind::parse(Some("dialog")).unwrap(), NativePromptKind::Dialog);
        assert_eq!(NativePromptKind::parse(Some("choose")).unwrap(), NativePromptKind::Choose);
        assert!(NativePromptKind::parse(Some("popup")).is_err());
    }
}
