use super::{run_checked_command, OsToolError};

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
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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

    fn wait_block_result<T>(
        slot: &Arc<(Mutex<Option<T>>, Condvar)>,
        timeout_msg: &str,
    ) -> Result<T, OsToolError> {
        let deadline = Instant::now() + NOTIFY_TIMEOUT;
        let mut guard = slot
            .0
            .lock()
            .map_err(|_| OsToolError::Execution("notification mutex poisoned".to_string()))?;
        while guard.is_none() {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err(OsToolError::Execution(timeout_msg.to_string()));
            };
            let (next, wait_res) = slot
                .1
                .wait_timeout(guard, remaining)
                .map_err(|_| OsToolError::Execution("notification condvar poisoned".to_string()))?;
            guard = next;
            if guard.is_none() && wait_res.timed_out() {
                return Err(OsToolError::Execution(timeout_msg.to_string()));
            }
        }
        guard
            .take()
            .ok_or_else(|| OsToolError::Execution(timeout_msg.to_string()))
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
        match wait_block_result(&auth_slot, "notification authorization timed out")? {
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
        wait_block_result(&add_slot, "adding notification request timed out")?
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
        run_checked_command(
            "/usr/bin/osascript",
            &["-e", script, &req.body, &req.title, subtitle],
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
}
