use super::files::expand_tilde_path;
use super::shortcuts::{MacOsShortcutsAdapter, ShortcutsAdapter};
use super::{
    dlopen_sym, run_checked_command, run_on_main_thread_sync, run_osascript,
    try_private_with_fallback, FallbackOutcome, MainThreadRunner, OsToolError,
};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};

const BRIGHTNESS_UP_KEY_CODE: &str = "144";
const BRIGHTNESS_DOWN_KEY_CODE: &str = "145";

pub(crate) fn brightness_key_plan(
    level: Option<f32>,
    delta: Option<f32>,
) -> (bool, &'static str, i32) {
    if let Some(target) = level {
        let steps = ((target.clamp(0.0, 1.0) * 16.0).round() as i32).clamp(1, 16);
        (true, BRIGHTNESS_UP_KEY_CODE, steps)
    } else {
        let d = delta.unwrap_or(0.1);
        let code = if d >= 0.0 {
            BRIGHTNESS_UP_KEY_CODE
        } else {
            BRIGHTNESS_DOWN_KEY_CODE
        };
        let steps = ((d.abs() * 16.0).round() as i32).clamp(1, 16);
        (false, code, steps)
    }
}

fn run_brightness_key_codes(
    reset_first: bool,
    code: &str,
    steps: i32,
    err_ctx: &str,
) -> Result<(), OsToolError> {
    let script = r#"on run argv
set resetFirst to ((item 1 of argv) is "true")
set codeNum to (item 2 of argv) as integer
set stepCount to (item 3 of argv) as integer
tell application "System Events"
    if resetFirst then
        repeat 16 times
            key code 145
        end repeat
    end if
    repeat stepCount times
        key code codeNum
    end repeat
end tell
end run"#;
    let reset_flag = if reset_first { "true" } else { "false" };
    run_osascript(script, &[reset_flag, code, &steps.to_string()], err_ctx)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Sleep,
    Restart,
    Shutdown,
    Logout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeMachineOp {
    Status,
    StartBackup,
    StopBackup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToggleOutcome {
    pub enabled: bool,
    pub opened_settings_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusOutcome {
    pub label: String,
    pub enabled: bool,
    pub opened_settings_only: bool,
}

pub trait SystemSettingsAdapter: Send + Sync {
    fn lock_screen(&self) -> Result<FallbackOutcome<()>, OsToolError>;
    fn display_sleep(&self) -> Result<(), OsToolError>;
    fn power_action(&self, action: PowerAction) -> Result<(), OsToolError>;
    fn caffeinate_start(&self, duration_secs: Option<u64>) -> Result<u64, OsToolError>;
    fn caffeinate_stop(&self) -> Result<bool, OsToolError>;
    fn battery_status(&self) -> Result<String, OsToolError>;
    fn low_power_mode(&self, enabled: Option<bool>) -> Result<Option<bool>, OsToolError>;
    fn low_power_mode_localized(
        &self,
        enabled: Option<bool>,
        _ar: bool,
    ) -> Result<Option<bool>, OsToolError> {
        self.low_power_mode(enabled)
    }
    fn set_dark_mode(&self, enabled: Option<bool>) -> Result<bool, OsToolError>;
    fn set_brightness(
        &self,
        level: Option<f32>,
        delta: Option<f32>,
    ) -> Result<FallbackOutcome<Option<f32>>, OsToolError>;
    fn set_brightness_localized(
        &self,
        level: Option<f32>,
        delta: Option<f32>,
        _ar: bool,
    ) -> Result<FallbackOutcome<Option<f32>>, OsToolError> {
        self.set_brightness(level, delta)
    }
    fn set_night_shift(&self, enabled: bool) -> Result<FallbackOutcome<ToggleOutcome>, OsToolError>;
    fn set_night_shift_localized(
        &self,
        enabled: bool,
        _ar: bool,
    ) -> Result<FallbackOutcome<ToggleOutcome>, OsToolError> {
        self.set_night_shift(enabled)
    }
    fn set_true_tone(&self, enabled: bool) -> Result<FallbackOutcome<ToggleOutcome>, OsToolError>;
    fn set_true_tone_localized(
        &self,
        enabled: bool,
        _ar: bool,
    ) -> Result<FallbackOutcome<ToggleOutcome>, OsToolError> {
        self.set_true_tone(enabled)
    }
    fn set_wallpaper(&self, path: &str) -> Result<String, OsToolError>;
    fn configure_dock(
        &self,
        autohide: Option<bool>,
        position: Option<&str>,
        tile_size: Option<u32>,
    ) -> Result<String, OsToolError>;
    fn start_screen_saver(&self) -> Result<(), OsToolError>;
    fn stop_screen_saver(&self) -> Result<(), OsToolError> {
        Err(OsToolError::Execution(
            "stop_screen_saver is not implemented for this adapter".to_string(),
        ))
    }
    fn set_focus_mode(&self, mode: Option<&str>, enabled: bool) -> Result<FocusOutcome, OsToolError>;
    fn set_focus_mode_localized(
        &self,
        mode: Option<&str>,
        enabled: bool,
        _ar: bool,
    ) -> Result<FocusOutcome, OsToolError> {
        self.set_focus_mode(mode, enabled)
    }
    fn open_settings_pane(&self, pane: &str) -> Result<String, OsToolError>;
    fn system_info(&self) -> Result<String, OsToolError>;
    fn check_software_updates(&self) -> Result<String, OsToolError>;
    fn time_machine(&self, op: TimeMachineOp) -> Result<String, OsToolError>;
}

pub(crate) trait SystemPrivateHooks: Send + Sync {
    fn private_lock_screen(&self) -> Result<(), OsToolError>;
    fn public_lock_screen_fallback(&self) -> Result<(), OsToolError>;
    fn private_set_brightness(
        &self,
        level: Option<f32>,
        delta: Option<f32>,
    ) -> Result<Option<f32>, OsToolError>;
    fn public_brightness_fallback(
        &self,
        level: Option<f32>,
        delta: Option<f32>,
    ) -> Result<Option<f32>, OsToolError>;
    fn public_brightness_fallback_localized(
        &self,
        level: Option<f32>,
        delta: Option<f32>,
        _ar: bool,
    ) -> Result<Option<f32>, OsToolError> {
        self.public_brightness_fallback(level, delta)
    }
    fn private_set_night_shift(&self, enabled: bool) -> Result<ToggleOutcome, OsToolError>;
    fn public_night_shift_fallback(&self, enabled: bool) -> Result<ToggleOutcome, OsToolError>;
    fn public_night_shift_fallback_localized(
        &self,
        enabled: bool,
        _ar: bool,
    ) -> Result<ToggleOutcome, OsToolError> {
        self.public_night_shift_fallback(enabled)
    }
    fn private_set_true_tone(&self, enabled: bool) -> Result<ToggleOutcome, OsToolError>;
    fn public_true_tone_fallback(&self, enabled: bool) -> Result<ToggleOutcome, OsToolError>;
    fn public_true_tone_fallback_localized(
        &self,
        enabled: bool,
        _ar: bool,
    ) -> Result<ToggleOutcome, OsToolError> {
        self.public_true_tone_fallback(enabled)
    }
}

struct LiveSystemPrivateHooks {
    shortcuts: Arc<dyn ShortcutsAdapter>,
}

#[cfg(target_os = "macos")]
mod macos_priv {
    use super::*;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::{msg_send, sel};
    use objc2_app_kit::{NSScreen, NSWorkspace};
    use objc2_core_graphics::CGMainDisplayID;
    use objc2_foundation::{NSDictionary, NSURL};
    use std::ffi::CStr;

    pub fn sac_lock_screen() -> Result<(), OsToolError> {
        let ptr = dlopen_sym(
            c"/System/Library/PrivateFrameworks/login.framework/Versions/Current/login",
            c"SACLockScreenImmediate",
        )
        .ok_or_else(|| OsToolError::Execution("private lock symbol unavailable".to_string()))?;
        let func: unsafe extern "C" fn() = unsafe { std::mem::transmute(ptr) };
        unsafe { func() };
        Ok(())
    }

    pub fn display_services_brightness(
        level: Option<f32>,
        delta: Option<f32>,
    ) -> Result<f32, OsToolError> {
        let get_ptr = dlopen_sym(
            c"/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices",
            c"DisplayServicesGetBrightness",
        )
        .ok_or_else(|| OsToolError::Execution("DisplayServicesGetBrightness unavailable".to_string()))?;
        let set_ptr = dlopen_sym(
            c"/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices",
            c"DisplayServicesSetBrightness",
        )
        .ok_or_else(|| OsToolError::Execution("DisplayServicesSetBrightness unavailable".to_string()))?;
        let get_fn: unsafe extern "C" fn(u32, *mut f32) -> i32 =
            unsafe { std::mem::transmute(get_ptr) };
        let set_fn: unsafe extern "C" fn(u32, f32) -> i32 =
            unsafe { std::mem::transmute(set_ptr) };

        let display_id = CGMainDisplayID();
        let mut current: f32 = 0.5;
        let get_rc = unsafe { get_fn(display_id, &mut current) };
        if level.is_none() && get_rc != 0 {
            return Err(OsToolError::Execution(format!(
                "DisplayServicesGetBrightness failed ({get_rc})"
            )));
        }
        let target = if let Some(abs) = level {
            abs.clamp(0.0, 1.0)
        } else {
            (current + delta.unwrap_or(0.1)).clamp(0.0, 1.0)
        };
        let set_rc = unsafe { set_fn(display_id, target) };
        if set_rc != 0 {
            return Err(OsToolError::Execution(format!(
                "DisplayServicesSetBrightness failed ({set_rc})"
            )));
        }
        Ok(target)
    }

    pub fn core_brightness_toggle(class_name: &CStr, enabled: bool) -> Result<bool, OsToolError> {
        let handle = unsafe {
            libc::dlopen(
                c"/System/Library/PrivateFrameworks/CoreBrightness.framework/CoreBrightness".as_ptr(),
                libc::RTLD_LAZY,
            )
        };
        if handle.is_null() {
            return Err(OsToolError::Execution(
                "CoreBrightness framework failed to load".to_string(),
            ));
        }
        let cls = AnyClass::get(class_name).ok_or_else(|| {
            OsToolError::Execution(format!(
                "CoreBrightness class '{}' unavailable",
                class_name.to_string_lossy()
            ))
        })?;
        let client: Option<Retained<AnyObject>> = unsafe { msg_send![cls, new] };
        let client = client.ok_or_else(|| {
            OsToolError::Execution("failed to allocate CoreBrightness client".to_string())
        })?;
        let responds: Bool = unsafe { msg_send![&client, respondsToSelector: sel!(setEnabled:)] };
        if !responds.as_bool() {
            return Err(OsToolError::Execution(
                "CoreBrightness client does not respond to setEnabled:".to_string(),
            ));
        }
        let ok: Bool = unsafe { msg_send![&client, setEnabled: Bool::new(enabled)] };
        if !ok.as_bool() {
            return Err(OsToolError::Execution(
                "CoreBrightness setEnabled returned false".to_string(),
            ));
        }
        Ok(enabled)
    }

    pub fn set_wallpaper_main_thread(
        main_thread: Option<&Arc<dyn MainThreadRunner>>,
        path_str: &str,
    ) -> Result<(), OsToolError> {
        let owned = path_str.to_string();
        let res = run_on_main_thread_sync(main_thread, move || {
            let url = NSURL::fileURLWithPath(&objc2_foundation::NSString::from_str(&owned));
            let ws = NSWorkspace::sharedWorkspace();
            let mtm = objc2::MainThreadMarker::new().ok_or_else(|| {
                OsToolError::Execution("wallpaper API requires main thread".to_string())
            })?;
            let Some(screen) = NSScreen::mainScreen(mtm) else {
                return Err(OsToolError::Execution("no main screen found".to_string()));
            };
            let opts: Retained<NSDictionary<objc2_app_kit::NSWorkspaceDesktopImageOptionKey, AnyObject>> =
                NSDictionary::new();
            unsafe { ws.setDesktopImageURL_forScreen_options_error(&url, &screen, &opts) }
                .map_err(|e| OsToolError::Execution(e.localizedDescription().to_string()))
        });
        match res {
            Some(inner) => inner,
            None => Err(OsToolError::Execution(
                "main thread unavailable for NSWorkspace wallpaper call".to_string(),
            )),
        }
    }
}

impl SystemPrivateHooks for LiveSystemPrivateHooks {
    fn private_lock_screen(&self) -> Result<(), OsToolError> {
        #[cfg(target_os = "macos")]
        {
            macos_priv::sac_lock_screen()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn public_lock_screen_fallback(&self) -> Result<(), OsToolError> {
        if run_osascript(
            r#"tell application "System Events" to keystroke "q" using {control down, command down}"#,
            &[],
            "lock screen via System Events",
        )
        .is_ok()
        {
            return Ok(());
        }
        run_checked_command("/usr/bin/pmset", &["displaysleepnow"], "lock screen fallback")?;
        Ok(())
    }

    fn private_set_brightness(
        &self,
        level: Option<f32>,
        delta: Option<f32>,
    ) -> Result<Option<f32>, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            macos_priv::display_services_brightness(level, delta).map(Some)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (level, delta);
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn public_brightness_fallback(
        &self,
        level: Option<f32>,
        delta: Option<f32>,
    ) -> Result<Option<f32>, OsToolError> {
        self.public_brightness_fallback_localized(level, delta, false)
    }

    fn public_brightness_fallback_localized(
        &self,
        level: Option<f32>,
        delta: Option<f32>,
        ar: bool,
    ) -> Result<Option<f32>, OsToolError> {
        let (reset_first, code, steps) = brightness_key_plan(level, delta);
        if let Some(target) = level {
            let clamped = target.clamp(0.0, 1.0);
            let input = format!("{:.2}", clamped);
            let shortcut_err = match self
                .shortcuts
                .run_pack_shortcut("ULTRON Brightness", &input, ar)
            {
                Ok(_) => return Ok(Some(clamped)),
                Err(err) => err,
            };
            run_brightness_key_codes(reset_first, code, steps, "AppleScript brightness fallback")
                .map_err(|_| shortcut_err)?;
            return Ok(Some(clamped));
        }
        let d = delta.unwrap_or(0.1);
        let input = format!("{:+.2}", d);
        let shortcut_err = match self
            .shortcuts
            .run_pack_shortcut("ULTRON Brightness", &input, ar)
        {
            Ok(_) => return Ok(None),
            Err(err) => err,
        };
        run_brightness_key_codes(
            reset_first,
            code,
            steps,
            "AppleScript brightness step fallback",
        )
        .map_err(|_| shortcut_err)?;
        Ok(None)
    }

    fn private_set_night_shift(&self, enabled: bool) -> Result<ToggleOutcome, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            macos_priv::core_brightness_toggle(c"CBBlueLightClient", enabled).map(|val| {
                ToggleOutcome {
                    enabled: val,
                    opened_settings_only: false,
                }
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = enabled;
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn public_night_shift_fallback(&self, enabled: bool) -> Result<ToggleOutcome, OsToolError> {
        self.public_night_shift_fallback_localized(enabled, false)
    }

    fn public_night_shift_fallback_localized(
        &self,
        enabled: bool,
        ar: bool,
    ) -> Result<ToggleOutcome, OsToolError> {
        displays_shortcut_fallback(self.shortcuts.as_ref(), "ULTRON Night Shift", enabled, ar)
    }

    fn private_set_true_tone(&self, enabled: bool) -> Result<ToggleOutcome, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            macos_priv::core_brightness_toggle(c"CBTrueToneClient", enabled).map(|val| {
                ToggleOutcome {
                    enabled: val,
                    opened_settings_only: false,
                }
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = enabled;
            Err(OsToolError::Execution("macOS only".to_string()))
        }
    }

    fn public_true_tone_fallback(&self, enabled: bool) -> Result<ToggleOutcome, OsToolError> {
        self.public_true_tone_fallback_localized(enabled, false)
    }

    fn public_true_tone_fallback_localized(
        &self,
        enabled: bool,
        ar: bool,
    ) -> Result<ToggleOutcome, OsToolError> {
        displays_shortcut_fallback(self.shortcuts.as_ref(), "ULTRON True Tone", enabled, ar)
    }
}

fn displays_shortcut_fallback(
    shortcuts: &dyn ShortcutsAdapter,
    shortcut_name: &str,
    enabled: bool,
    ar: bool,
) -> Result<ToggleOutcome, OsToolError> {
    let mode = if enabled { "on" } else { "off" };
    shortcuts.run_pack_shortcut(shortcut_name, mode, ar)?;
    Ok(ToggleOutcome {
        enabled,
        opened_settings_only: false,
    })
}

pub fn settings_pane_url(pane: &str) -> Result<&'static str, OsToolError> {
    match pane.trim().to_lowercase().replace([' ', '-'], "_").as_str() {
        "wifi" | "wi_fi" => Ok("x-apple.systempreferences:com.apple.wifi-settings-extension"),
        "bluetooth" => Ok("x-apple.systempreferences:com.apple.BluetoothSettings"),
        "network" => Ok("x-apple.systempreferences:com.apple.Network-Settings.extension"),
        "sound" | "audio" => Ok("x-apple.systempreferences:com.apple.Sound-Settings.extension"),
        "displays" | "display" => Ok("x-apple.systempreferences:com.apple.Displays-Settings.extension"),
        "battery" | "energy" => Ok("x-apple.systempreferences:com.apple.Battery-Settings.extension"),
        "privacy" | "security" | "privacy_security" => {
            Ok("x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension")
        }
        "accessibility" => Ok("x-apple.systempreferences:com.apple.Accessibility-Settings.extension"),
        "notifications" => Ok("x-apple.systempreferences:com.apple.Notifications-Settings.extension"),
        "appearance" => Ok("x-apple.systempreferences:com.apple.Appearance-Settings.extension"),
        "keyboard" => Ok("x-apple.systempreferences:com.apple.Keyboard-Settings.extension"),
        "focus" | "dnd" => Ok("x-apple.systempreferences:com.apple.Focus-Settings.extension"),
        "general" => Ok("x-apple.systempreferences:com.apple.systempreferences.GeneralSettings"),
        "software_update" | "updates" => {
            Ok("x-apple.systempreferences:com.apple.Software-Update-Settings.extension")
        }
        "time_machine" => Ok("x-apple.systempreferences:com.apple.Time-Machine-Settings.extension"),
        other => Err(OsToolError::InvalidInput(format!(
            "unsupported System Settings pane '{other}'"
        ))),
    }
}

pub struct MacOsSystemSettingsAdapter {
    main_thread: Option<Arc<dyn MainThreadRunner>>,
    shortcuts: Arc<dyn ShortcutsAdapter>,
    hooks: Box<dyn SystemPrivateHooks>,
    caffeinate_child: Mutex<Option<Child>>,
}

impl Default for MacOsSystemSettingsAdapter {
    fn default() -> Self {
        Self::new(None)
    }
}

impl Drop for MacOsSystemSettingsAdapter {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.caffeinate_child.lock() {
            if let Some(mut child) = guard.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

impl MacOsSystemSettingsAdapter {
    pub fn new(main_thread: Option<Arc<dyn MainThreadRunner>>) -> Self {
        let shortcuts: Arc<dyn ShortcutsAdapter> = Arc::new(MacOsShortcutsAdapter);
        Self {
            main_thread,
            hooks: Box::new(LiveSystemPrivateHooks {
                shortcuts: shortcuts.clone(),
            }),
            shortcuts,
            caffeinate_child: Mutex::new(None),
        }
    }

    pub fn with_shortcuts(mut self, shortcuts: Arc<dyn ShortcutsAdapter>) -> Self {
        self.hooks = Box::new(LiveSystemPrivateHooks {
            shortcuts: shortcuts.clone(),
        });
        self.shortcuts = shortcuts;
        self
    }

    #[cfg(test)]
    fn with_hooks(hooks: Box<dyn SystemPrivateHooks>) -> Self {
        Self {
            main_thread: None,
            shortcuts: Arc::new(MacOsShortcutsAdapter),
            hooks,
            caffeinate_child: Mutex::new(None),
        }
    }
}

impl SystemSettingsAdapter for MacOsSystemSettingsAdapter {
    fn lock_screen(&self) -> Result<FallbackOutcome<()>, OsToolError> {
        try_private_with_fallback(
            || self.hooks.private_lock_screen(),
            || self.hooks.public_lock_screen_fallback(),
        )
    }

    fn display_sleep(&self) -> Result<(), OsToolError> {
        run_checked_command("/usr/bin/pmset", &["displaysleepnow"], "put display to sleep")?;
        Ok(())
    }

    fn power_action(&self, action: PowerAction) -> Result<(), OsToolError> {
        let script = match action {
            PowerAction::Sleep => r#"tell application "System Events" to sleep"#,
            PowerAction::Restart => r#"tell application "System Events" to restart"#,
            PowerAction::Shutdown => r#"tell application "System Events" to shut down"#,
            PowerAction::Logout => r#"tell application "System Events" to log out"#,
        };
        run_osascript(script, &[], "execute system power action")?;
        Ok(())
    }

    fn caffeinate_start(&self, duration_secs: Option<u64>) -> Result<u64, OsToolError> {
        let secs = duration_secs.unwrap_or(3600).clamp(1, 86_400);
        let mut guard = self
            .caffeinate_child
            .lock()
            .map_err(|_| OsToolError::Execution("caffeinate lock poisoned".to_string()))?;
        if let Some(mut existing) = guard.take() {
            let _ = existing.kill();
            let _ = existing.wait();
        }
        let secs_arg = secs.to_string();
        let child = Command::new("/usr/bin/caffeinate")
            .args(["-d", "-i", "-t", &secs_arg])
            .spawn()
            .map_err(|e| OsToolError::Execution(format!("failed to start caffeinate: {e}")))?;
        *guard = Some(child);
        Ok(secs)
    }

    fn caffeinate_stop(&self) -> Result<bool, OsToolError> {
        let mut guard = self
            .caffeinate_child
            .lock()
            .map_err(|_| OsToolError::Execution("caffeinate lock poisoned".to_string()))?;
        if let Some(mut existing) = guard.take() {
            let _ = existing.kill();
            let _ = existing.wait();
            return Ok(true);
        }
        Ok(false)
    }

    fn battery_status(&self) -> Result<String, OsToolError> {
        run_checked_command("/usr/bin/pmset", &["-g", "batt"], "read battery status")
    }

    fn low_power_mode(&self, enabled: Option<bool>) -> Result<Option<bool>, OsToolError> {
        self.low_power_mode_localized(enabled, false)
    }

    fn low_power_mode_localized(
        &self,
        enabled: Option<bool>,
        ar: bool,
    ) -> Result<Option<bool>, OsToolError> {
        match enabled {
            None => {
                let raw = run_checked_command("/usr/bin/pmset", &["-g"], "read power settings")?;
                let parsed = raw
                    .lines()
                    .find(|l| l.to_lowercase().contains("lowpowermode"))
                    .and_then(|line| {
                        line.split_whitespace()
                            .last()
                            .and_then(|tok| tok.parse::<u8>().ok())
                            .map(|v| v == 1)
                    });
                Ok(parsed)
            }
            Some(flag) => {
                let arg = if flag { "1" } else { "0" };
                if run_checked_command(
                    "/usr/bin/pmset",
                    &["-a", "lowpowermode", arg],
                    "set low power mode",
                )
                .is_ok()
                {
                    return Ok(Some(flag));
                }
                let shortcut_mode = if flag { "on" } else { "off" };
                self.shortcuts
                    .run_pack_shortcut("ULTRON Low Power Mode", shortcut_mode, ar)?;
                Ok(Some(flag))
            }
        }
    }

    fn set_dark_mode(&self, enabled: Option<bool>) -> Result<bool, OsToolError> {
        let mode_arg = match enabled {
            Some(true) => "on",
            Some(false) => "off",
            None => "toggle",
        };
        let script = r#"on run argv
set desired to item 1 of argv
tell application "System Events"
    tell appearance preferences
        if desired is "on" then
            set dark mode to true
        else if desired is "off" then
            set dark mode to false
        else
            set dark mode to not dark mode
        end if
        return dark mode as text
    end tell
end tell
end run"#;
        let out = run_osascript(script, &[mode_arg], "set Dark Mode")?;
        Ok(out.trim().eq_ignore_ascii_case("true"))
    }

    fn set_brightness(
        &self,
        level: Option<f32>,
        delta: Option<f32>,
    ) -> Result<FallbackOutcome<Option<f32>>, OsToolError> {
        self.set_brightness_localized(level, delta, false)
    }

    fn set_brightness_localized(
        &self,
        level: Option<f32>,
        delta: Option<f32>,
        ar: bool,
    ) -> Result<FallbackOutcome<Option<f32>>, OsToolError> {
        try_private_with_fallback(
            || self.hooks.private_set_brightness(level, delta),
            || self.hooks.public_brightness_fallback_localized(level, delta, ar),
        )
    }

    fn set_night_shift(&self, enabled: bool) -> Result<FallbackOutcome<ToggleOutcome>, OsToolError> {
        self.set_night_shift_localized(enabled, false)
    }

    fn set_night_shift_localized(
        &self,
        enabled: bool,
        ar: bool,
    ) -> Result<FallbackOutcome<ToggleOutcome>, OsToolError> {
        try_private_with_fallback(
            || self.hooks.private_set_night_shift(enabled),
            || self.hooks.public_night_shift_fallback_localized(enabled, ar),
        )
    }

    fn set_true_tone(&self, enabled: bool) -> Result<FallbackOutcome<ToggleOutcome>, OsToolError> {
        self.set_true_tone_localized(enabled, false)
    }

    fn set_true_tone_localized(
        &self,
        enabled: bool,
        ar: bool,
    ) -> Result<FallbackOutcome<ToggleOutcome>, OsToolError> {
        try_private_with_fallback(
            || self.hooks.private_set_true_tone(enabled),
            || self.hooks.public_true_tone_fallback_localized(enabled, ar),
        )
    }

    fn set_wallpaper(&self, path: &str) -> Result<String, OsToolError> {
        let expanded = expand_tilde_path(path)?;
        if !expanded.exists() {
            return Err(OsToolError::InvalidInput(format!(
                "wallpaper file does not exist: {}",
                expanded.display()
            )));
        }
        let path_str = expanded.to_string_lossy().to_string();
        #[cfg(target_os = "macos")]
        if macos_priv::set_wallpaper_main_thread(self.main_thread.as_ref(), &path_str).is_ok() {
            return Ok(path_str);
        }
        let script = r#"on run argv
set imgPath to POSIX file (item 1 of argv)
tell application "System Events"
    tell current desktop
        set picture to imgPath
    end tell
end tell
end run"#;
        run_osascript(script, &[&path_str], "set desktop wallpaper")?;
        Ok(path_str)
    }

    fn configure_dock(
        &self,
        autohide: Option<bool>,
        position: Option<&str>,
        tile_size: Option<u32>,
    ) -> Result<String, OsToolError> {
        let mut changed = Vec::new();
        if let Some(hide) = autohide {
            let val = if hide { "true" } else { "false" };
            run_checked_command(
                "/usr/bin/defaults",
                &["write", "com.apple.dock", "autohide", "-bool", val],
                "set Dock autohide",
            )?;
            changed.push(format!("autohide={val}"));
        }
        if let Some(pos) = position {
            let clean = pos.trim().to_lowercase();
            if !matches!(clean.as_str(), "left" | "bottom" | "right") {
                return Err(OsToolError::InvalidInput(format!(
                    "unsupported Dock position '{pos}' (expected left, bottom, or right)"
                )));
            }
            run_checked_command(
                "/usr/bin/defaults",
                &["write", "com.apple.dock", "orientation", "-string", &clean],
                "set Dock orientation",
            )?;
            changed.push(format!("position={clean}"));
        }
        if let Some(size) = tile_size {
            let clamped = size.clamp(16, 128);
            let s = clamped.to_string();
            run_checked_command(
                "/usr/bin/defaults",
                &["write", "com.apple.dock", "tilesize", "-int", &s],
                "set Dock tile size",
            )?;
            changed.push(format!("tile_size={clamped}"));
        }
        if changed.is_empty() {
            return Err(OsToolError::InvalidInput(
                "at least one Dock option (autohide, position, or tile_size) is required".to_string(),
            ));
        }
        let _ = run_checked_command("/usr/bin/killall", &["Dock"], "restart Dock");
        Ok(changed.join(", "))
    }

    fn start_screen_saver(&self) -> Result<(), OsToolError> {
        run_checked_command(
            "/usr/bin/open",
            &["-a", "ScreenSaverEngine"],
            "start screen saver",
        )?;
        Ok(())
    }

    fn stop_screen_saver(&self) -> Result<(), OsToolError> {
        let primary_err = match run_osascript(
            r#"tell application "System Events" to stop current screen saver"#,
            &[],
            "stop screen saver",
        ) {
            Ok(_) => return Ok(()),
            Err(err) => err,
        };
        run_checked_command("/usr/bin/killall", &["ScreenSaverEngine"], "stop screen saver")
            .map_err(|fallback_err| {
                OsToolError::Execution(format!(
                    "{primary_err}; killall fallback failed: {fallback_err}"
                ))
            })?;
        Ok(())
    }

    fn set_focus_mode(&self, mode: Option<&str>, enabled: bool) -> Result<FocusOutcome, OsToolError> {
        self.set_focus_mode_localized(mode, enabled, false)
    }

    fn set_focus_mode_localized(
        &self,
        mode: Option<&str>,
        enabled: bool,
        ar: bool,
    ) -> Result<FocusOutcome, OsToolError> {
        let label = mode
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Do Not Disturb")
            .to_string();
        let payload = format!("{}|{}", label, if enabled { "on" } else { "off" });
        self.shortcuts
            .run_pack_shortcut("ULTRON Focus", &payload, ar)?;
        Ok(FocusOutcome {
            label,
            enabled,
            opened_settings_only: false,
        })
    }

    fn open_settings_pane(&self, pane: &str) -> Result<String, OsToolError> {
        let url = settings_pane_url(pane)?;
        run_checked_command("/usr/bin/open", &["--", url], "open System Settings pane")?;
        Ok(pane.trim().to_string())
    }

    fn system_info(&self) -> Result<String, OsToolError> {
        let os_ver = run_checked_command("/usr/bin/sw_vers", &["-productVersion"], "read macOS version")
            .unwrap_or_else(|_| "unknown".to_string());
        let hw = run_checked_command(
            "/usr/sbin/system_profiler",
            &["SPHardwareDataType"],
            "read hardware profile",
        )
        .unwrap_or_default();
        let chip = hw
            .lines()
            .find(|l| l.contains("Chip:") || l.contains("Processor Name:"))
            .map(str::trim)
            .unwrap_or("Apple Silicon");
        let mem = hw
            .lines()
            .find(|l| l.contains("Memory:"))
            .map(str::trim)
            .unwrap_or("");
        if mem.is_empty() {
            Ok(format!("macOS {os_ver}, {chip}"))
        } else {
            Ok(format!("macOS {os_ver}, {chip}, {mem}"))
        }
    }

    fn check_software_updates(&self) -> Result<String, OsToolError> {
        let out = run_checked_command(
            "/usr/sbin/softwareupdate",
            &["-l"],
            "check macOS software updates",
        )?;
        if out.is_empty() {
            Ok("No new software updates found.".to_string())
        } else {
            Ok(out)
        }
    }

    fn time_machine(&self, op: TimeMachineOp) -> Result<String, OsToolError> {
        match op {
            TimeMachineOp::Status => {
                run_checked_command("/usr/bin/tmutil", &["status"], "read Time Machine status")
            }
            TimeMachineOp::StartBackup => {
                run_checked_command("/usr/bin/tmutil", &["startbackup"], "start Time Machine backup")?;
                Ok("Time Machine backup started.".to_string())
            }
            TimeMachineOp::StopBackup => {
                run_checked_command("/usr/bin/tmutil", &["stopbackup"], "stop Time Machine backup")?;
                Ok("Time Machine backup stopped.".to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os_tools::ExecutionPath;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct MockSystemHooks {
        fail_private: AtomicBool,
        calls: Mutex<Vec<String>>,
    }

    impl MockSystemHooks {
        fn new(fail_private: bool) -> Self {
            Self {
                fail_private: AtomicBool::new(fail_private),
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl SystemPrivateHooks for MockSystemHooks {
        fn private_lock_screen(&self) -> Result<(), OsToolError> {
            self.calls.lock().unwrap().push("priv_lock".to_string());
            if self.fail_private.load(Ordering::SeqCst) {
                Err(OsToolError::Execution("private symbol failed".to_string()))
            } else {
                Ok(())
            }
        }

        fn public_lock_screen_fallback(&self) -> Result<(), OsToolError> {
            self.calls.lock().unwrap().push("pub_lock".to_string());
            Ok(())
        }

        fn private_set_brightness(
            &self,
            level: Option<f32>,
            _delta: Option<f32>,
        ) -> Result<Option<f32>, OsToolError> {
            self.calls.lock().unwrap().push("priv_bright".to_string());
            if self.fail_private.load(Ordering::SeqCst) {
                Err(OsToolError::Execution("DisplayServices unavailable".to_string()))
            } else {
                Ok(Some(level.unwrap_or(0.6).clamp(0.0, 1.0)))
            }
        }

        fn public_brightness_fallback(
            &self,
            level: Option<f32>,
            _delta: Option<f32>,
        ) -> Result<Option<f32>, OsToolError> {
            self.calls.lock().unwrap().push("pub_bright".to_string());
            Ok(level.map(|v| v.clamp(0.0, 1.0)))
        }

        fn private_set_night_shift(&self, enabled: bool) -> Result<ToggleOutcome, OsToolError> {
            self.calls.lock().unwrap().push("priv_night_shift".to_string());
            if self.fail_private.load(Ordering::SeqCst) {
                Err(OsToolError::Execution("night shift private hook failed".to_string()))
            } else {
                Ok(ToggleOutcome {
                    enabled,
                    opened_settings_only: false,
                })
            }
        }

        fn public_night_shift_fallback(&self, enabled: bool) -> Result<ToggleOutcome, OsToolError> {
            self.calls.lock().unwrap().push("pub_night_shift".to_string());
            Ok(ToggleOutcome {
                enabled,
                opened_settings_only: false,
            })
        }

        fn private_set_true_tone(&self, enabled: bool) -> Result<ToggleOutcome, OsToolError> {
            self.calls.lock().unwrap().push("priv_true_tone".to_string());
            if self.fail_private.load(Ordering::SeqCst) {
                Err(OsToolError::Execution("true tone private hook failed".to_string()))
            } else {
                Ok(ToggleOutcome {
                    enabled,
                    opened_settings_only: false,
                })
            }
        }

        fn public_true_tone_fallback(&self, enabled: bool) -> Result<ToggleOutcome, OsToolError> {
            self.calls.lock().unwrap().push("pub_true_tone".to_string());
            Ok(ToggleOutcome {
                enabled,
                opened_settings_only: false,
            })
        }
    }

    #[test]
    fn adr0004_private_apis_use_private_path_when_available_and_auto_fallback_on_error() {
        let ok_adapter = MacOsSystemSettingsAdapter::with_hooks(Box::new(MockSystemHooks::new(false)));
        let lock_ok = ok_adapter.lock_screen().unwrap();
        assert_eq!(lock_ok.path, ExecutionPath::PrivateApi);
        assert!(!lock_ok.used_fallback);

        let bright_ok = ok_adapter.set_brightness(Some(0.75), None).unwrap();
        assert_eq!(bright_ok.path, ExecutionPath::PrivateApi);
        assert!((bright_ok.value.unwrap() - 0.75).abs() < f32::EPSILON);

        let ns_ok = ok_adapter.set_night_shift(true).unwrap();
        assert_eq!(ns_ok.path, ExecutionPath::PrivateApi);
        assert!(ns_ok.value.enabled);
        assert!(!ns_ok.value.opened_settings_only);

        let tt_ok = ok_adapter.set_true_tone(false).unwrap();
        assert_eq!(tt_ok.path, ExecutionPath::PrivateApi);
        assert!(!tt_ok.value.enabled);

        // When private calls fail, ADR-0004 requires automatic public fallback
        let fb_adapter = MacOsSystemSettingsAdapter::with_hooks(Box::new(MockSystemHooks::new(true)));
        let lock_fb = fb_adapter.lock_screen().unwrap();
        assert_eq!(lock_fb.path, ExecutionPath::PublicFallback);
        assert!(lock_fb.used_fallback);

        let bright_fb = fb_adapter.set_brightness(Some(0.4), None).unwrap();
        assert_eq!(bright_fb.path, ExecutionPath::PublicFallback);
        assert!(bright_fb.used_fallback);
        assert_eq!(bright_fb.value, Some(0.4));

        // Relative delta fallback must not fabricate an absolute scalar when key-step fallback runs.
        let bright_delta_fb = fb_adapter.set_brightness(None, Some(-0.2)).unwrap();
        assert_eq!(bright_delta_fb.path, ExecutionPath::PublicFallback);
        assert!(bright_delta_fb.used_fallback);
        assert_eq!(bright_delta_fb.value, None);

        let ns_fb = fb_adapter.set_night_shift(true).unwrap();
        assert_eq!(ns_fb.path, ExecutionPath::PublicFallback);
        assert!(ns_fb.used_fallback);

        let tt_fb = fb_adapter.set_true_tone(true).unwrap();
        assert_eq!(tt_fb.path, ExecutionPath::PublicFallback);
        assert!(tt_fb.used_fallback);
    }

    #[test]
    fn settings_pane_url_and_dock_validation_reject_invalid_inputs() {
        assert_eq!(
            settings_pane_url("privacy").unwrap(),
            "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension"
        );
        assert!(settings_pane_url("unknown_pane_xyz").is_err());

        let adapter = MacOsSystemSettingsAdapter::default();
        assert!(matches!(
            adapter.configure_dock(None, Some("diagonal"), None),
            Err(OsToolError::InvalidInput(_))
        ));
    }

    #[test]
    fn brightness_key_plan_computes_reset_code_and_clamped_steps() {
        assert_eq!(brightness_key_plan(Some(0.5), None), (true, "144", 8));
        assert_eq!(brightness_key_plan(Some(0.0), None), (true, "144", 1));
        assert_eq!(brightness_key_plan(Some(2.0), None), (true, "144", 16));
        assert_eq!(brightness_key_plan(None, Some(0.25)), (false, "144", 4));
        assert_eq!(brightness_key_plan(None, Some(-0.25)), (false, "145", 4));
        assert_eq!(brightness_key_plan(None, None), (false, "144", 2));
    }
}
