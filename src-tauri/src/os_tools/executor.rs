use super::apps::{AppManagerAdapter, LaunchAppOptions, MacOsAppManager};
use super::ax_tree::{
    resolve_ax_element_center, resolve_screenshot_coords_to_quartz, AxTreeAdapter,
    AxTreeSnapshot, MacOsAxTreeAdapter, ScreenCaptureMetadata, MAX_AX_DEPTH, MAX_AX_ELEMENTS,
};
use super::browser::{
    validate_http_url, BrowserAdapter, BrowserKind, MacOsBrowserAdapter, SearchEngine,
};
use super::calendar::{
    CalendarNotesAdapter, ClockOp, CreateEventInput, CreateReminderInput, EventQuery,
    MacOsCalendarNotesAdapter,
};
use super::communication::{
    CallKind, CommunicationAdapter, ContactInfo, CreateContactInput, EmailDraftInput,
    EmailSummary, MacOsCommunicationAdapter, MessageService, UpdateContactInput,
};
use super::domain11::{
    Domain11Adapter, FindMyTarget, MacOsDomain11Adapter, MapsMode, PhotoContainer, WeatherOp,
};
use super::files::{FileManagerAdapter, ImageConvertOptions, MacOsFileManager};
use super::media::{
    normalize_media_playback_verb, MacOsMediaAdapter, MediaAdapter, MediaApp,
    MediaPlaybackCommand, RecordingKind, ScreenshotOptions,
};
use super::network::{MacOsNetworkAdapter, NetworkAdapter};
use super::replies;
use super::secure_input::{MacOsSecureInputGuard, SecureInputGuard, SecureInputState};
use super::shortcuts::{MacOsShortcutsAdapter, RunShortcutOptions, ShortcutsAdapter};
use super::system::{
    MacOsSystemSettingsAdapter, PowerAction, SystemSettingsAdapter, TimeMachineOp,
};
use super::utilities::{
    MacOsUtilityAdapter, NativePromptKind, NativePromptRequest, NotificationRequest, UtilityAdapter,
};
use super::windows::{
    parse_menu_path, MacOsWindowManager, ScreenRect, SnapPreset, SpacesView, WindowManagerAdapter,
    WindowTarget,
};
use super::{
    run_checked_command, MainThreadRunner, ModifierKey, MouseButton, OsAction, OsExecutor,
    OsToolError, SimulatedKey,
};
use crate::host::{
    AmbiguousToolPayload, PreparedSensitiveTarget, ToolExecutionOutcome, ToolExecutor,
};
use crate::ipc::{OsToolCandidate, OsToolRequest};
use crate::safety::SensitiveActionTarget;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

pub trait UrlOpenerAdapter: Send + Sync {
    fn open_url(&self, url: &str) -> Result<(), OsToolError>;
}

#[derive(Default)]
pub struct MacOsUrlOpener;

impl UrlOpenerAdapter for MacOsUrlOpener {
    fn open_url(&self, url: &str) -> Result<(), OsToolError> {
        run_checked_command("/usr/bin/open", &["--", url], "open URL").map(|_| ())
    }
}

pub struct NativeOsToolExecutor {
    apps: Arc<dyn AppManagerAdapter>,
    windows: Arc<dyn WindowManagerAdapter>,
    files: Arc<dyn FileManagerAdapter>,
    utilities: Arc<dyn UtilityAdapter>,
    os_executor: Option<Arc<OsExecutor>>,
    secure_input: Arc<dyn SecureInputGuard>,
    system: Arc<dyn SystemSettingsAdapter>,
    network: Arc<dyn NetworkAdapter>,
    media: Arc<dyn MediaAdapter>,
    calendar: Arc<dyn CalendarNotesAdapter>,
    communication: Arc<dyn CommunicationAdapter>,
    url_opener: Arc<dyn UrlOpenerAdapter>,
    has_custom_url_opener: bool,
    shortcuts: Arc<dyn ShortcutsAdapter>,
    browser: Arc<dyn BrowserAdapter>,
    domain11: Arc<dyn Domain11Adapter>,
    ax_tree: Arc<dyn AxTreeAdapter>,
    last_ax_snapshot: Mutex<Option<AxTreeSnapshot>>,
    last_capture_meta: Mutex<Option<ScreenCaptureMetadata>>,
}

impl NativeOsToolExecutor {
    pub fn new(
        apps: Arc<dyn AppManagerAdapter>,
        windows: Arc<dyn WindowManagerAdapter>,
        files: Arc<dyn FileManagerAdapter>,
        utilities: Arc<dyn UtilityAdapter>,
        os_executor: Option<Arc<OsExecutor>>,
        secure_input: Arc<dyn SecureInputGuard>,
    ) -> Self {
        let shortcuts: Arc<dyn ShortcutsAdapter> = Arc::new(MacOsShortcutsAdapter);
        Self {
            apps,
            windows,
            files,
            utilities,
            os_executor,
            secure_input,
            system: Arc::new(MacOsSystemSettingsAdapter::default().with_shortcuts(shortcuts.clone())),
            network: Arc::new(MacOsNetworkAdapter::default().with_shortcuts(shortcuts.clone())),
            media: Arc::new(MacOsMediaAdapter::default().with_shortcuts(shortcuts.clone())),
            calendar: Arc::new(MacOsCalendarNotesAdapter::new(shortcuts.clone())),
            communication: Arc::new(MacOsCommunicationAdapter),
            url_opener: Arc::new(MacOsUrlOpener),
            has_custom_url_opener: false,
            browser: Arc::new(MacOsBrowserAdapter),
            domain11: Arc::new(MacOsDomain11Adapter::new(shortcuts.clone())),
            ax_tree: Arc::new(MacOsAxTreeAdapter::new(None)),
            last_ax_snapshot: Mutex::new(None),
            last_capture_meta: Mutex::new(None),
            shortcuts,
        }
    }

    pub fn with_system(mut self, system: Arc<dyn SystemSettingsAdapter>) -> Self {
        self.system = system;
        self
    }

    pub fn with_network(mut self, network: Arc<dyn NetworkAdapter>) -> Self {
        self.network = network;
        self
    }

    pub fn with_media(mut self, media: Arc<dyn MediaAdapter>) -> Self {
        self.media = media;
        self
    }

    pub fn with_calendar(mut self, calendar: Arc<dyn CalendarNotesAdapter>) -> Self {
        self.calendar = calendar;
        self
    }

    pub fn with_communication(mut self, communication: Arc<dyn CommunicationAdapter>) -> Self {
        self.communication = communication;
        self
    }

    pub fn with_shortcuts(mut self, shortcuts: Arc<dyn ShortcutsAdapter>) -> Self {
        self.system = Arc::new(MacOsSystemSettingsAdapter::default().with_shortcuts(shortcuts.clone()));
        self.network = Arc::new(MacOsNetworkAdapter::default().with_shortcuts(shortcuts.clone()));
        self.media = Arc::new(MacOsMediaAdapter::default().with_shortcuts(shortcuts.clone()));
        self.calendar = Arc::new(MacOsCalendarNotesAdapter::new(shortcuts.clone()));
        self.domain11 = Arc::new(MacOsDomain11Adapter::new(shortcuts.clone()));
        self.shortcuts = shortcuts;
        self
    }

    pub fn with_browser(mut self, browser: Arc<dyn BrowserAdapter>) -> Self {
        self.browser = browser;
        self
    }

    pub fn with_domain11(mut self, domain11: Arc<dyn Domain11Adapter>) -> Self {
        self.domain11 = domain11;
        self
    }

    pub fn with_ax_tree(mut self, ax_tree: Arc<dyn AxTreeAdapter>) -> Self {
        self.ax_tree = ax_tree;
        self
    }

    #[cfg(test)]
    pub fn with_url_opener(mut self, url_opener: Arc<dyn UrlOpenerAdapter>) -> Self {
        self.url_opener = url_opener;
        self.has_custom_url_opener = true;
        self
    }

    pub fn macos(os_executor: Option<Arc<OsExecutor>>) -> Self {
        Self::macos_with_main_thread(os_executor, None)
    }

    pub fn macos_with_main_thread(
        os_executor: Option<Arc<OsExecutor>>,
        main_thread: Option<Arc<dyn MainThreadRunner>>,
    ) -> Self {
        let shortcuts: Arc<dyn ShortcutsAdapter> = Arc::new(MacOsShortcutsAdapter);
        Self::new(
            Arc::new(MacOsAppManager),
            Arc::new(MacOsWindowManager::new(main_thread.clone())),
            Arc::new(MacOsFileManager),
            Arc::new(MacOsUtilityAdapter),
            os_executor,
            Arc::new(MacOsSecureInputGuard::new(main_thread.clone())),
        )
        .with_shortcuts(shortcuts.clone())
        .with_ax_tree(Arc::new(MacOsAxTreeAdapter::new(main_thread.clone())))
        .with_system(Arc::new(
            MacOsSystemSettingsAdapter::new(main_thread).with_shortcuts(shortcuts),
        ))
    }

    fn arg_str<'a>(args: Option<&'a Value>, key: &str) -> Option<&'a str> {
        args?.get(key)?
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn arg_bool(args: Option<&Value>, key: &str) -> Option<bool> {
        args?.get(key)?.as_bool()
    }

    fn arg_i32(args: Option<&Value>, key: &str) -> Option<i32> {
        args?.get(key)?.as_i64().and_then(|v| i32::try_from(v).ok())
    }

    fn arg_u32(args: Option<&Value>, key: &str) -> Option<u32> {
        args?.get(key)?.as_u64().and_then(|v| u32::try_from(v).ok())
    }

    fn arg_f64(args: Option<&Value>, key: &str) -> Option<f64> {
        args?.get(key)?.as_f64()
    }

    fn arg_str_list(args: Option<&Value>, key: &str) -> Vec<String> {
        args.and_then(|a| a.get(key))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.as_str().map(str::trim))
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn window_target(args: Option<&Value>) -> WindowTarget {
        WindowTarget {
            app_name: Self::arg_str(args, "app_name").map(str::to_string),
            window_title: Self::arg_str(args, "window_title").map(str::to_string),
        }
    }

    fn handle_open_url(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = req.effective_operation().unwrap_or_default().to_lowercase();
        let browser = Self::arg_str(args, "browser")
            .map(BrowserKind::parse)
            .transpose()?;
        match op.as_str() {
            "get_active_tab" | "active_tab" => {
                let target = browser.unwrap_or(BrowserKind::Safari);
                let tab = self.browser.get_active_tab(target)?;
                Ok(replies::active_tab(ar, &tab))
            }
            "extract_page_text" | "get_page_text" | "read_page" => {
                let target = browser.unwrap_or(BrowserKind::Safari);
                let text = self.browser.extract_page_text(target)?;
                Ok(replies::page_text(ar, target.app_name(), &text))
            }
            "add_to_reading_list" | "reading_list" => {
                let raw_url = Self::arg_str(args, "url").ok_or_else(|| {
                    OsToolError::InvalidInput("url is required for add_to_reading_list".to_string())
                })?;
                let validated = validate_http_url(raw_url)?;
                let title = Self::arg_str(args, "title");
                self.browser.add_to_reading_list(&validated, title)?;
                Ok(replies::added_to_reading_list(ar, &validated))
            }
            "run_javascript" | "run_safe_javascript" | "execute_javascript" | "run_js"
            | "javascript" | "js" => {
                let js_code = Self::arg_str(args, "js_code")
                    .or_else(|| Self::arg_str(args, "script"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("js_code is required for run_javascript".to_string())
                    })?;
                let target = browser.unwrap_or(BrowserKind::Safari);
                let result = self.browser.run_javascript(target, js_code)?;
                Ok(replies::ran_javascript(ar, target.app_name(), &result))
            }
            "web_search" | "search" => {
                let query = Self::arg_str(args, "query").ok_or_else(|| {
                    OsToolError::InvalidInput("query is required for web_search".to_string())
                })?;
                let engine = SearchEngine::parse(Self::arg_str(args, "engine"))?;
                if browser.is_none() && self.has_custom_url_opener {
                    let search_url = engine.search_url(query)?;
                    self.url_opener.open_url(&search_url)?;
                } else {
                    let _ = self.browser.web_search(query, engine, browser)?;
                }
                Ok(replies::searched_web(ar, query))
            }
            "" | "open_url" | "open" => {
                if let Some(raw_url) = Self::arg_str(args, "url") {
                    let validated = validate_http_url(raw_url)?;
                    if browser.is_none() && self.has_custom_url_opener {
                        self.url_opener.open_url(&validated)?;
                    } else {
                        self.browser.open_url(&validated, browser)?;
                    }
                    return Ok(replies::opened_url(ar, &validated));
                }
                if let Some(query) = Self::arg_str(args, "query") {
                    let engine = SearchEngine::parse(Self::arg_str(args, "engine"))?;
                    if browser.is_none() && self.has_custom_url_opener {
                        let search_url = engine.search_url(query)?;
                        self.url_opener.open_url(&search_url)?;
                    } else {
                        let _ = self.browser.web_search(query, engine, browser)?;
                    }
                    return Ok(replies::searched_web(ar, query));
                }
                Err(OsToolError::InvalidInput(
                    "open_url requires a validated 'url' or 'query'".to_string(),
                ))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported open_url operation '{other}'"
            ))),
        }
    }

    fn handle_open_application(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let opts = LaunchAppOptions {
            app_name: Self::arg_str(args, "app_name").map(str::to_string),
            bundle_id: Self::arg_str(args, "bundle_id").map(str::to_string),
            new_instance: Self::arg_bool(args, "new_instance").unwrap_or(false),
            fresh: Self::arg_bool(args, "fresh").unwrap_or(false),
            background: Self::arg_bool(args, "background").unwrap_or(false),
            hidden: Self::arg_bool(args, "hidden").unwrap_or(false),
        };
        let launched = self.apps.launch_app(&opts)?;
        Ok(replies::open_app(ar, &launched))
    }

    fn handle_quit_application(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = req.effective_operation().unwrap_or_default().to_lowercase();
        let force = Self::arg_bool(args, "force").unwrap_or(false) || op.contains("force");
        let app_name = Self::arg_str(args, "app_name");
        let bundle_id = Self::arg_str(args, "bundle_id");
        let pid = Self::arg_i32(args, "pid");
        let quit_target = self.apps.quit_app(app_name, bundle_id, pid, force)?;
        Ok(replies::quit_app(ar, &quit_target, force))
    }

    fn handle_manage_applications(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = req.effective_operation().unwrap_or_default().to_lowercase();
        match op.as_str() {
            "list_running" => {
                let running = self.apps.list_running_apps()?;
                let names: Vec<String> = running.into_iter().map(|a| a.name).collect();
                Ok(replies::running_apps(ar, &names))
            }
            "frontmost" => {
                let front = self.apps.frontmost_app()?;
                Ok(replies::frontmost_app(
                    ar,
                    front.as_ref().map(|a| a.name.as_str()),
                ))
            }
            "list_installed" => {
                let query = Self::arg_str(args, "query").or_else(|| Self::arg_str(args, "app_name"));
                let apps = self.apps.list_installed_apps(query)?;
                Ok(replies::installed_apps(ar, &apps))
            }
            "hide" | "unhide" => {
                let app_name = Self::arg_str(args, "app_name").ok_or_else(|| {
                    OsToolError::InvalidInput("app_name is required to hide/unhide".to_string())
                })?;
                let visible = op == "unhide";
                let resolved = self.apps.set_app_visible(app_name, visible)?;
                Ok(replies::app_visibility(ar, &resolved, visible))
            }
            "hide_others" => {
                let keep = Self::arg_str(args, "keep_app_name")
                    .or_else(|| Self::arg_str(args, "app_name"));
                let count = self.apps.hide_other_apps(keep)?;
                Ok(replies::hid_other_apps(ar, count))
            }
            "list_login_items" => {
                let items = self.apps.list_login_items()?;
                Ok(replies::login_items(ar, &items))
            }
            "add_login_item" => {
                let path = Self::arg_str(args, "item_path")
                    .or_else(|| Self::arg_str(args, "path"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("item_path is required to add login item".to_string())
                    })?;
                let hidden = Self::arg_bool(args, "hidden").unwrap_or(false);
                let added = self.apps.add_login_item(path, hidden)?;
                Ok(replies::login_item_changed(ar, &added, true))
            }
            "remove_login_item" => {
                let name = Self::arg_str(args, "app_name")
                    .or_else(|| Self::arg_str(args, "item_path"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("app_name is required to remove login item".to_string())
                    })?;
                let removed = self.apps.remove_login_item(name)?;
                Ok(replies::login_item_changed(ar, &removed, false))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported manage_applications operation '{other}'"
            ))),
        }
    }

    fn ensure_secure_input_clear(
        &self,
        ar: bool,
        paused_target_en: &str,
        paused_target_ar: &str,
    ) -> Result<(), OsToolError> {
        match self.secure_input.check() {
            SecureInputState::Clear => Ok(()),
            SecureInputState::SecureEventInputActive => Err(OsToolError::PermissionDenied(replies::msg(
                ar,
                format!("Secure Event Input is currently active (for example in a password field or Terminal Secure Keyboard Entry); {paused_target_en} are paused."),
                format!("إدخال الأحداث الآمن نشط حاليًا؛ تم إيقاف {paused_target_ar} مؤقتًا."),
            ))),
            SecureInputState::SecureTextFieldFocused => Err(OsToolError::PermissionDenied(replies::msg(
                ar,
                format!("A secure password field is focused; {paused_target_en} are paused."),
                format!("يوجد حقل كلمة مرور آمن قيد التركيز؛ تم إيقاف {paused_target_ar} مؤقتًا."),
            ))),
        }
    }

    fn ensure_screen_capture_safe(
        &self,
        ar: bool,
        paused_target_en: &str,
        paused_target_ar: &str,
    ) -> Result<(), OsToolError> {
        self.ensure_secure_input_clear(ar, paused_target_en, paused_target_ar)?;
        if let Ok(Some(front)) = self.apps.frontmost_app() {
            if front
                .bundle_id
                .as_deref()
                .is_some_and(super::media::is_password_manager_bundle)
            {
                return Err(OsToolError::PermissionDenied(replies::msg(
                    ar,
                    format!("A password manager is currently frontmost; {paused_target_en} are paused."),
                    format!("يوجد مدير كلمات مرور نشط في المقدمة حاليًا؛ تم إيقاف {paused_target_ar} مؤقتًا."),
                )));
            }
        }
        Ok(())
    }

    fn execute_keystroke_via_os_executor(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<String, OsToolError> {
        self.ensure_secure_input_clear(ar, "synthetic keystrokes", "إرسال ضغطات المفاتيح")?;
        let executor = self.os_executor.as_ref().ok_or_else(|| {
            OsToolError::Execution("OS input executor is unavailable".to_string())
        })?;
        let args = req.arguments.as_ref();
        if let Some(text) = req
            .text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| Self::arg_str(args, "text"))
        {
            executor.execute_sequence(vec![OsAction::TypeText(text.to_string())])?;
            return Ok(replies::typed_text(ar));
        }

        let key_str = req
            .key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| Self::arg_str(args, "key"))
            .ok_or_else(|| {
                OsToolError::InvalidInput("key or text is required for send_keystroke".to_string())
            })?;
        let mapped = match key_str.to_lowercase().as_str() {
            "return" | "enter" | "kp_enter" | "\r" | "\n" => SimulatedKey::Return,
            "escape" | "esc" => SimulatedKey::Escape,
            "tab" => SimulatedKey::Tab,
            "space" | "spacebar" => SimulatedKey::Space,
            _ => {
                let mut chars = key_str.chars();
                match (chars.next(), chars.next()) {
                    (Some(ch), None) => SimulatedKey::Char(ch),
                    _ => {
                        return Err(OsToolError::InvalidInput(format!(
                            "unsupported key '{key_str}'"
                        )))
                    }
                }
            }
        };
        let raw_modifiers = if !req.modifiers.is_empty() {
            req.modifiers.clone()
        } else {
            Self::arg_str_list(args, "modifiers")
        };
        let modifiers = raw_modifiers
            .iter()
            .map(|m| ModifierKey::parse(m))
            .collect::<Result<Vec<_>, _>>()?;
        let action = if modifiers.is_empty() {
            OsAction::KeyPress(mapped)
        } else {
            OsAction::KeyCombo {
                key: mapped,
                modifiers,
            }
        };
        executor.execute_sequence(vec![action])?;
        Ok(replies::sent_keystroke(ar, key_str))
    }

    fn handle_manage_window(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = req.effective_operation().unwrap_or_default().to_lowercase();
        let target = Self::window_target(args);

        if matches!(op.as_str(), "send_keystroke" | "type_text") {
            return self.execute_keystroke_via_os_executor(req, ar);
        }

        if let Some(preset) = SnapPreset::parse(&op) {
            let app = self.windows.snap_window(&target, preset)?;
            return Ok(replies::snap_window(ar, &app, preset));
        }

        match op.as_str() {
            "list" => {
                let wins = self.windows.list_windows(target.app_name.as_deref())?;
                Ok(replies::list_windows(ar, &wins))
            }
            "focus" | "raise" => {
                let focused = self.windows.focus_window(&target)?;
                Ok(replies::focus_window(ar, &focused))
            }
            "move_resize" => {
                let bounds = ScreenRect {
                    x: Self::arg_f64(args, "x").unwrap_or(0.0),
                    y: Self::arg_f64(args, "y").unwrap_or(25.0),
                    width: Self::arg_f64(args, "width").ok_or_else(|| {
                        OsToolError::InvalidInput("width is required for move_resize".to_string())
                    })?,
                    height: Self::arg_f64(args, "height").ok_or_else(|| {
                        OsToolError::InvalidInput("height is required for move_resize".to_string())
                    })?,
                };
                let app = self.windows.move_resize_window(&target, bounds)?;
                Ok(replies::resize_window(ar, &app))
            }
            "tile_two_up" => {
                let primary = target.app_name.as_deref().ok_or_else(|| {
                    OsToolError::InvalidInput("app_name is required for tile_two_up".to_string())
                })?;
                let secondary = Self::arg_str(args, "secondary_app_name").ok_or_else(|| {
                    OsToolError::InvalidInput(
                        "secondary_app_name is required for tile_two_up".to_string(),
                    )
                })?;
                let (left, right) = self.windows.tile_two_up(primary, secondary)?;
                Ok(replies::tile_two_up(ar, &left, &right))
            }
            "three_up" | "tile_three_up" | "corners" | "tile_corners" => {
                let mut apps = Self::arg_str_list(args, "apps");
                if apps.is_empty() {
                    for key in [
                        "app_name",
                        "secondary_app_name",
                        "tertiary_app_name",
                        "quaternary_app_name",
                    ] {
                        if let Some(a) = Self::arg_str(args, key) {
                            apps.push(a.to_string());
                        }
                    }
                }
                let layout = if op.contains("corner") {
                    "corners"
                } else {
                    "three_up"
                };
                let tiled = self.windows.tile_layout(layout, &apps)?;
                Ok(replies::tile_layout(ar, layout, &tiled))
            }
            op if op == "click_menu_bar_item" || op.starts_with("click_sensitive_menu_item") => {
                let path_list = Self::arg_str_list(args, "menu_path");
                let path_raw = Self::arg_str(args, "menu_path");
                let menu_path = parse_menu_path(path_raw, &path_list)?;
                let app = self
                    .windows
                    .click_menu_bar_item(target.app_name.as_deref(), &menu_path)?;
                Ok(replies::clicked_menu_bar_item(ar, &app, &menu_path))
            }
            "minimize" | "unminimize" => {
                let minimized = op == "minimize";
                let app = self.windows.set_minimized(&target, minimized)?;
                Ok(replies::window_minimized(ar, &app, minimized))
            }
            "close" => {
                let app = self.windows.close_window(&target)?;
                Ok(replies::closed_window(ar, &app))
            }
            "toggle_fullscreen" => {
                let (app, active) = self.windows.toggle_fullscreen(&target)?;
                Ok(replies::toggle_fullscreen(ar, &app, active))
            }
            "show_desktop" => {
                let view = self.windows.trigger_spaces_view(SpacesView::Desktop)?;
                Ok(replies::spaces_view(ar, view))
            }
            "mission_control" => {
                let view = self.windows.trigger_spaces_view(SpacesView::MissionControl)?;
                Ok(replies::spaces_view(ar, view))
            }
            "app_expose" => {
                let view = self.windows.trigger_spaces_view(SpacesView::AppExpose)?;
                Ok(replies::spaces_view(ar, view))
            }
            "stage_manager" => {
                let enabled = Self::arg_bool(args, "enabled").unwrap_or(true);
                let state = self.windows.set_stage_manager(enabled)?;
                Ok(replies::stage_manager(ar, state))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported manage_window operation '{other}'"
            ))),
        }
    }

    fn handle_search_files(&self, req: &OsToolRequest, ar: bool) -> Result<ToolExecutionOutcome, OsToolError> {
        let args = req.arguments.as_ref();
        if let Some(selected_path) = Self::arg_str(args, "path")
            .or_else(|| Self::arg_str(args, "selected_path"))
        {
            if Self::arg_bool(args, "reveal").unwrap_or(false) {
                let revealed = self.files.reveal_in_finder(selected_path)?;
                return Ok(ToolExecutionOutcome::Executed(replies::revealed_path(
                    ar, &revealed,
                )));
            }
            if Self::arg_bool(args, "open_after_find").unwrap_or(false) {
                let opened = self.files.open_path(selected_path, None)?;
                return Ok(ToolExecutionOutcome::Executed(replies::opened_path(
                    ar, &opened,
                )));
            }
            return Ok(ToolExecutionOutcome::Executed(replies::search_matches(
                ar,
                &[selected_path.to_string()],
            )));
        }

        let query = Self::arg_str(args, "query")
            .or_else(|| Self::arg_str(args, "filename"))
            .ok_or_else(|| {
                OsToolError::InvalidInput("query is required for search_files".to_string())
            })?;
        let scope_dir = Self::arg_str(args, "scope_dir");
        let file_type = Self::arg_str(args, "file_type");
        let by_name = Self::arg_bool(args, "by_name").unwrap_or(false);
        let limit = Self::arg_u32(args, "limit").unwrap_or(10) as usize;

        let matches = self
            .files
            .search_files(query, scope_dir, file_type, by_name, limit)?;
        if matches.is_empty() {
            return Ok(ToolExecutionOutcome::Executed(replies::search_no_match(
                ar, query,
            )));
        }
        if matches.len() > 1 {
            let candidates = score_file_candidates(&matches, query);
            return Ok(ToolExecutionOutcome::Ambiguous(AmbiguousToolPayload {
                summary: replies::search_matches(ar, &matches),
                is_safe: true,
                rankable: true,
                candidates,
                question: None,
            }));
        }
        if Self::arg_bool(args, "reveal").unwrap_or(false) {
            let revealed = self.files.reveal_in_finder(&matches[0])?;
            return Ok(ToolExecutionOutcome::Executed(replies::revealed_path(
                ar, &revealed,
            )));
        }
        if Self::arg_bool(args, "open_after_find").unwrap_or(false) {
            let opened = self.files.open_path(&matches[0], None)?;
            return Ok(ToolExecutionOutcome::Executed(replies::opened_path(
                ar, &opened,
            )));
        }
        Ok(ToolExecutionOutcome::Executed(replies::search_matches(
            ar, &matches,
        )))
    }

    fn handle_manage_files(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let raw_op = req
            .operation
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| Self::arg_str(args, "operation"))
            .or_else(|| Self::arg_str(args, "action"))
            .unwrap_or("")
            .to_lowercase();
        match raw_op.as_str() {
            "metadata" => {
                let path = Self::arg_str(args, "path").ok_or_else(|| {
                    OsToolError::InvalidInput("path is required for metadata".to_string())
                })?;
                let meta = self.files.file_metadata(path)?;
                Ok(replies::file_metadata(ar, &meta))
            }
            "open" => {
                let path = Self::arg_str(args, "path").ok_or_else(|| {
                    OsToolError::InvalidInput("path is required for open".to_string())
                })?;
                let app_name = Self::arg_str(args, "app_name");
                let opened = self.files.open_path(path, app_name)?;
                Ok(replies::opened_path(ar, &opened))
            }
            "reveal" => {
                let path = Self::arg_str(args, "path").ok_or_else(|| {
                    OsToolError::InvalidInput("path is required for reveal".to_string())
                })?;
                let revealed = self.files.reveal_in_finder(path)?;
                Ok(replies::revealed_path(ar, &revealed))
            }
            "create_folder" => {
                let folder_name = Self::arg_str(args, "folder_name")
                    .or_else(|| Self::arg_str(args, "path"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput(
                            "folder_name is required for create_folder".to_string(),
                        )
                    })?;
                let parent = Self::arg_str(args, "parent_path");
                let created = self.files.create_folder(parent, folder_name)?;
                Ok(replies::created_folder(ar, &created))
            }
            "copy" => {
                let src = Self::arg_str(args, "source_path")
                    .or_else(|| Self::arg_str(args, "path"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("source_path is required for copy".to_string())
                    })?;
                let dst = Self::arg_str(args, "dest_path").ok_or_else(|| {
                    OsToolError::InvalidInput("dest_path is required for copy".to_string())
                })?;
                let overwrite = Self::arg_bool(args, "overwrite").unwrap_or(false);
                let out = self.files.copy_path(src, dst, overwrite)?;
                Ok(replies::copied_path(ar, &out))
            }
            "move" | "rename" => {
                let src = Self::arg_str(args, "source_path")
                    .or_else(|| Self::arg_str(args, "path"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("source_path is required for move/rename".to_string())
                    })?;
                let dst = Self::arg_str(args, "dest_path").ok_or_else(|| {
                    OsToolError::InvalidInput("dest_path is required for move/rename".to_string())
                })?;
                let out = self.files.move_or_rename(src, dst)?;
                Ok(replies::moved_path(ar, &out))
            }
            "trash" | "delete" => self.handle_trash_paths(args, ar),
            "empty_trash" => {
                let _ = self.files.empty_trash()?;
                Ok(replies::emptied_trash(ar))
            }
            "get_finder_selection" => {
                let selected = self.files.finder_selection()?;
                Ok(replies::finder_selection(ar, &selected))
            }
            "list_disks" => {
                let disks = self.files.list_disks()?;
                Ok(replies::disks_listed(ar, &disks))
            }
            "mount_disk" => {
                let disk = Self::arg_str(args, "disk")
                    .or_else(|| Self::arg_str(args, "path"))
                    .or_else(|| Self::arg_str(args, "disk_name"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("disk identifier is required for mount_disk".to_string())
                    })?;
                let mounted = self.files.mount_disk(disk)?;
                Ok(replies::disk_mounted(ar, &mounted))
            }
            "eject_disk" => {
                let disk = Self::arg_str(args, "disk")
                    .or_else(|| Self::arg_str(args, "path"))
                    .or_else(|| Self::arg_str(args, "disk_name"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("disk identifier is required for eject_disk".to_string())
                    })?;
                let ejected = self.files.eject_disk(disk)?;
                Ok(replies::disk_ejected(ar, &ejected))
            }
            "compress" => {
                let mut sources = Self::arg_str_list(args, "source_paths");
                if sources.is_empty() {
                    if let Some(single) = Self::arg_str(args, "source_path")
                        .or_else(|| Self::arg_str(args, "path"))
                    {
                        sources.push(single.to_string());
                    }
                }
                let out = Self::arg_str(args, "output_path")
                    .or_else(|| Self::arg_str(args, "dest_path"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("output_path is required for compress".to_string())
                    })?;
                let overwrite = Self::arg_bool(args, "overwrite").unwrap_or(false);
                let zip_out = self.files.compress_paths(&sources, out, overwrite)?;
                Ok(replies::compressed_archive(ar, &zip_out))
            }
            "convert_image" => {
                let input_path = Self::arg_str(args, "input_path")
                    .or_else(|| Self::arg_str(args, "source_path"))
                    .or_else(|| Self::arg_str(args, "path"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput(
                            "input_path is required for convert_image".to_string(),
                        )
                    })?
                    .to_string();
                let output_path = Self::arg_str(args, "output_path")
                    .or_else(|| Self::arg_str(args, "dest_path"))
                    .unwrap_or(&input_path)
                    .to_string();
                let overwrite = Self::arg_bool(args, "overwrite").unwrap_or(false)
                    || output_path == input_path;
                let opts = ImageConvertOptions {
                    input_path,
                    output_path,
                    format: Self::arg_str(args, "format").map(str::to_string),
                    max_dimension: Self::arg_u32(args, "max_dimension"),
                    width: Self::arg_u32(args, "width"),
                    height: Self::arg_u32(args, "height"),
                    overwrite,
                };
                let out = self.files.convert_image(&opts)?;
                Ok(replies::converted_image(ar, &out))
            }
            "convert_document" => {
                let input_path = Self::arg_str(args, "input_path")
                    .or_else(|| Self::arg_str(args, "source_path"))
                    .or_else(|| Self::arg_str(args, "path"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput(
                            "input_path is required for convert_document".to_string(),
                        )
                    })?;
                let fmt = Self::arg_str(args, "format").ok_or_else(|| {
                    OsToolError::InvalidInput("format is required for convert_document".to_string())
                })?;
                let output_path = Self::arg_str(args, "output_path")
                    .or_else(|| Self::arg_str(args, "dest_path"));
                let overwrite = Self::arg_bool(args, "overwrite").unwrap_or(false)
                    || output_path == Some(input_path);
                let out = self
                    .files
                    .convert_document(input_path, fmt, output_path, overwrite)?;
                Ok(replies::converted_document(ar, &out))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported manage_files operation '{other}'"
            ))),
        }
    }

    fn handle_trash_paths(&self, args: Option<&Value>, ar: bool) -> Result<String, OsToolError> {
        if Self::arg_bool(args, "empty_trash").unwrap_or(false) {
            let _ = self.files.empty_trash()?;
            return Ok(replies::emptied_trash(ar));
        }
        let mut paths = Self::arg_str_list(args, "paths");
        if paths.is_empty() {
            if let Some(single) = Self::arg_str(args, "path") {
                paths.push(single.to_string());
            }
        }
        let trashed = self.files.trash_paths(&paths)?;
        Ok(replies::trashed_paths(ar, &trashed))
    }

    fn handle_clipboard_action(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = req.effective_operation().unwrap_or_default().to_lowercase();
        match op.as_str() {
            "read" | "get" => {
                let text = self.utilities.read_clipboard()?;
                Ok(replies::clipboard_read(ar, text))
            }
            "write" | "set" | "copy" => {
                let value = Self::arg_str(args, "value")
                    .or_else(|| Self::arg_str(args, "text"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("value is required to write to clipboard".to_string())
                    })?;
                self.utilities.write_clipboard(value)?;
                Ok(replies::clipboard_written(ar))
            }
            "notify" | "notification" | "show_notification" => {
                let title = Self::arg_str(args, "title")
                    .unwrap_or("ULTRON")
                    .to_string();
                let body = Self::arg_str(args, "body")
                    .or_else(|| Self::arg_str(args, "value"))
                    .unwrap_or("")
                    .to_string();
                let subtitle = Self::arg_str(args, "subtitle").map(str::to_string);
                let _delivery = self.utilities.send_notification(&NotificationRequest {
                    title: title.clone(),
                    body,
                    subtitle,
                })?;
                Ok(replies::sent_notification(ar, &title))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported clipboard_action operation '{other}'"
            ))),
        }
    }

    fn parse_opt_bool(args: Option<&Value>, keys: &[&str]) -> Option<bool> {
        for key in keys {
            if let Some(b) = Self::arg_bool(args, key) {
                return Some(b);
            }
            if let Some(s) = Self::arg_str(args, key) {
                match s.to_lowercase().as_str() {
                    "on" | "true" | "enable" | "enabled" | "yes" | "1" | "mute" | "connect" => {
                        return Some(true)
                    }
                    "off" | "false" | "disable" | "disabled" | "no" | "0" | "unmute"
                    | "disconnect" => return Some(false),
                    _ => {}
                }
            }
        }
        None
    }

    fn parse_u8_arg(args: Option<&Value>, keys: &[&str]) -> Option<u8> {
        for key in keys {
            if let Some(n) = args.and_then(|a| a.get(*key)).and_then(|v| v.as_f64()) {
                return Some(n.round().clamp(0.0, 100.0) as u8);
            }
            if let Some(s) = Self::arg_str(args, key) {
                if let Ok(n) = s.trim_end_matches('%').trim().parse::<f64>() {
                    return Some(n.round().clamp(0.0, 100.0) as u8);
                }
            }
        }
        None
    }

    fn parse_brightness_scalar(args: Option<&Value>, keys: &[&str]) -> Option<f32> {
        for key in keys {
            let num = args
                .and_then(|a| a.get(*key))
                .and_then(|v| v.as_f64())
                .or_else(|| {
                    Self::arg_str(args, key)
                        .and_then(|s| s.trim_end_matches('%').trim().parse::<f64>().ok())
                });
            if let Some(v) = num {
                let normalized = if v.abs() > 1.0 { v / 100.0 } else { v };
                return Some(normalized as f32);
            }
        }
        None
    }

    fn handle_set_system_setting(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = req
            .effective_operation()
            .or_else(|| Self::arg_str(args, "setting").map(str::to_lowercase))
            .unwrap_or_default()
            .to_lowercase();
        match op.as_str() {
            "lock_screen" | "lock" => {
                let _ = self.system.lock_screen()?;
                Ok(replies::locked_screen(ar))
            }
            "display_sleep" | "sleep_display" => {
                self.system.display_sleep()?;
                Ok(replies::display_asleep(ar))
            }
            "sleep" | "sleep_computer" => {
                self.system.power_action(PowerAction::Sleep)?;
                Ok(replies::power_action(ar, "sleep", "وضع السكون"))
            }
            "restart" | "reboot" => {
                self.system.power_action(PowerAction::Restart)?;
                Ok(replies::power_action(ar, "restart", "إعادة التشغيل"))
            }
            "shutdown" | "shut_down" => {
                self.system.power_action(PowerAction::Shutdown)?;
                Ok(replies::power_action(ar, "shutdown", "إيقاف التشغيل"))
            }
            "logout" | "log_out" => {
                self.system.power_action(PowerAction::Logout)?;
                Ok(replies::power_action(ar, "log out", "تسجيل الخروج"))
            }
            "caffeinate" | "caffeinate_start" => {
                let dur = Self::arg_u32(args, "duration_seconds").map(u64::from);
                let secs = self.system.caffeinate_start(dur)?;
                Ok(replies::caffeinate_started(ar, secs))
            }
            "caffeinate_stop" => {
                let stopped = self.system.caffeinate_stop()?;
                Ok(replies::caffeinate_stopped(ar, stopped))
            }
            "battery" | "battery_status" => {
                let status = self.system.battery_status()?;
                Ok(replies::text_status(ar, "حالة البطارية", &status))
            }
            "get_low_power_mode" => {
                let state = self.system.low_power_mode_localized(None, ar)?;
                Ok(replies::low_power_mode(ar, state))
            }
            "set_low_power_mode" | "low_power_mode" => {
                let enabled = Self::parse_opt_bool(args, &["enabled", "value"]);
                let state = self.system.low_power_mode_localized(enabled, ar)?;
                Ok(replies::low_power_mode(ar, state))
            }
            "dark_mode" => {
                let desired = Self::parse_opt_bool(args, &["enabled", "value"]);
                let state = self.system.set_dark_mode(desired)?;
                Ok(replies::dark_mode(ar, state))
            }
            "brightness" => {
                let level = Self::parse_brightness_scalar(args, &["level", "value"]);
                let delta = Self::parse_brightness_scalar(args, &["delta"]);
                let outcome = self.system.set_brightness_localized(level, delta, ar)?;
                Ok(replies::brightness(ar, outcome.value, delta))
            }
            "night_shift" => {
                let enabled = Self::parse_opt_bool(args, &["enabled", "value"]).unwrap_or(true);
                let outcome = self.system.set_night_shift_localized(enabled, ar)?;
                Ok(replies::feature_toggled_or_opened(
                    ar,
                    "Night Shift",
                    "الوضع الليلي للشاشة",
                    outcome.value.enabled,
                    outcome.value.opened_settings_only,
                ))
            }
            "true_tone" => {
                let enabled = Self::parse_opt_bool(args, &["enabled", "value"]).unwrap_or(true);
                let outcome = self.system.set_true_tone_localized(enabled, ar)?;
                Ok(replies::feature_toggled_or_opened(
                    ar,
                    "True Tone",
                    "انسجام الألوان التلقائي",
                    outcome.value.enabled,
                    outcome.value.opened_settings_only,
                ))
            }
            "wallpaper" => {
                let path = Self::arg_str(args, "path")
                    .or_else(|| Self::arg_str(args, "value"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("path is required for wallpaper".to_string())
                    })?;
                let saved = self.system.set_wallpaper(path)?;
                Ok(replies::wallpaper_set(ar, &saved))
            }
            "dock" => {
                let autohide = Self::parse_opt_bool(args, &["autohide", "enabled"]);
                let pos = Self::arg_str(args, "position");
                let size = Self::arg_u32(args, "tile_size");
                let summary = self.system.configure_dock(autohide, pos, size)?;
                Ok(replies::dock_updated(ar, &summary))
            }
            "screen_saver" => {
                self.system.start_screen_saver()?;
                Ok(replies::screen_saver_started(ar))
            }
            "stop_screen_saver" => {
                self.system.stop_screen_saver()?;
                Ok(replies::screen_saver_stopped(ar))
            }
            "focus" | "dnd" | "do_not_disturb" => {
                let enabled = Self::parse_opt_bool(args, &["enabled", "value"]).unwrap_or(true);
                let mode = Self::arg_str(args, "mode").or_else(|| {
                    Self::arg_str(args, "value").filter(|v| {
                        !matches!(
                            v.to_lowercase().as_str(),
                            "on" | "off" | "true" | "false" | "enable" | "disable"
                        )
                    })
                });
                let out = self.system.set_focus_mode_localized(mode, enabled, ar)?;
                Ok(replies::feature_toggled_or_opened(
                    ar,
                    &format!("Focus ({})", out.label),
                    &format!("وضع التركيز ({})", out.label),
                    out.enabled,
                    out.opened_settings_only,
                ))
            }
            "open_settings_pane" => {
                let pane = Self::arg_str(args, "pane")
                    .or_else(|| Self::arg_str(args, "value"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("pane is required for open_settings_pane".to_string())
                    })?;
                let opened = self.system.open_settings_pane(pane)?;
                Ok(replies::opened_settings_pane(ar, &opened))
            }
            "system_info" => {
                let info = self.system.system_info()?;
                Ok(replies::text_status(ar, "معلومات النظام", &info))
            }
            "check_updates" | "check_software_updates" => {
                let out = self.system.check_software_updates()?;
                Ok(replies::text_status(ar, "تحديثات النظام", &out))
            }
            "time_machine_status" | "start_backup" | "stop_backup" => {
                let tm_op = match op.as_str() {
                    "start_backup" => TimeMachineOp::StartBackup,
                    "stop_backup" => TimeMachineOp::StopBackup,
                    _ => TimeMachineOp::Status,
                };
                let out = self.system.time_machine(tm_op)?;
                Ok(replies::text_status(ar, "النسخ الاحتياطي", &out))
            }
            "wifi_status" | "toggle_wifi" | "connect_wifi" | "bluetooth_status"
            | "toggle_bluetooth" | "list_vpn" | "vpn_connect" | "vpn_disconnect" | "ip_info"
            | "set_airdrop" => self.handle_network_op(&op, args, ar),
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported set_system_setting operation '{other}'"
            ))),
        }
    }

    fn handle_manage_network(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = req.effective_operation().unwrap_or_default().to_lowercase();
        self.handle_network_op(&op, args, ar)
    }

    fn handle_network_op(
        &self,
        op: &str,
        args: Option<&Value>,
        ar: bool,
    ) -> Result<String, OsToolError> {
        match op {
            "wifi_status" => {
                let status = self.network.wifi_status()?;
                Ok(replies::text_status(ar, "حالة الواي فاي", &status))
            }
            "list_wifi" => {
                let nets = self.network.list_wifi()?;
                Ok(replies::string_list(
                    ar,
                    "No Wi-Fi networks found.",
                    "لم يتم العثور على شبكات واي فاي.",
                    "Wi-Fi networks",
                    "شبكات الواي فاي",
                    &nets,
                ))
            }
            "toggle_wifi" => {
                let enabled = Self::parse_opt_bool(args, &["enabled", "value"]).unwrap_or(true);
                let state = self.network.toggle_wifi(enabled)?;
                Ok(replies::feature_toggled(ar, "Wi-Fi", "الواي فاي", state))
            }
            "connect_wifi" => {
                let ssid = Self::arg_str(args, "ssid")
                    .or_else(|| Self::arg_str(args, "value"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("ssid is required for connect_wifi".to_string())
                    })?;
                let pw = Self::arg_str(args, "password").or_else(|| Self::arg_str(args, "wifi_password"));
                let connected = self.network.connect_wifi(ssid, pw)?;
                Ok(replies::wifi_connected(ar, &connected))
            }
            "bluetooth_status" => {
                let on = self.network.bluetooth_status()?;
                Ok(replies::bluetooth_status(ar, on))
            }
            "toggle_bluetooth" => {
                let enabled = Self::parse_opt_bool(args, &["enabled", "value"]).unwrap_or(true);
                let outcome = self.network.toggle_bluetooth_localized(enabled, ar)?;
                Ok(replies::feature_toggled(
                    ar,
                    "Bluetooth",
                    "البلوتوث",
                    outcome.value,
                ))
            }
            "list_vpn" => {
                let vpns = self.network.list_vpn()?;
                Ok(replies::string_list(
                    ar,
                    "No VPN services configured.",
                    "لا توجد خدمات شبكة خاصة مُعدّة.",
                    "VPN services",
                    "خدمات الشبكة الخاصة",
                    &vpns,
                ))
            }
            "vpn_connect" | "vpn_disconnect" => {
                let name = Self::arg_str(args, "vpn_name")
                    .or_else(|| Self::arg_str(args, "service"))
                    .or_else(|| Self::arg_str(args, "value"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("vpn_name is required for VPN operation".to_string())
                    })?;
                if op == "vpn_connect" {
                    let res = self.network.vpn_connect(name)?;
                    Ok(replies::vpn_changed(ar, &res, true))
                } else {
                    let res = self.network.vpn_disconnect(name)?;
                    Ok(replies::vpn_changed(ar, &res, false))
                }
            }
            "ip_info" => {
                let info = self.network.ip_info()?;
                Ok(replies::text_status(ar, "بيانات الشبكة", &info))
            }
            "list_network_services" => {
                let svcs = self.network.list_network_services()?;
                Ok(replies::string_list(
                    ar,
                    "No active network services found.",
                    "لم يتم العثور على خدمات شبكة نشطة.",
                    "Network services",
                    "خدمات الشبكة",
                    &svcs,
                ))
            }
            "get_dns" => {
                let svc = Self::arg_str(args, "service").unwrap_or("Wi-Fi");
                let servers = self.network.get_dns(svc)?;
                Ok(replies::dns_listed(ar, svc, &servers))
            }
            "set_dns" => {
                let svc = Self::arg_str(args, "service").unwrap_or("Wi-Fi");
                let mut servers = Self::arg_str_list(args, "servers");
                if servers.is_empty() {
                    if let Some(s) = Self::arg_str(args, "value") {
                        servers.push(s.to_string());
                    }
                }
                let updated = self.network.set_dns(svc, &servers)?;
                Ok(replies::dns_updated(ar, &updated))
            }
            "get_proxy" => {
                let svc = Self::arg_str(args, "service").unwrap_or("Wi-Fi");
                let info = self.network.get_proxy(svc)?;
                Ok(replies::proxy_info(ar, &info))
            }
            "set_proxy" => {
                let svc = Self::arg_str(args, "service").unwrap_or("Wi-Fi");
                let host = Self::arg_str(args, "host");
                let enabled = Self::parse_opt_bool(args, &["enabled", "value"])
                    .unwrap_or_else(|| host.is_some());
                let raw_port = args.and_then(|a| a.get("port")).and_then(|v| v.as_i64());
                let port = match raw_port {
                    Some(p) if (1..=65535).contains(&p) => Some(p as u16),
                    Some(_) => {
                        return Err(OsToolError::InvalidInput(
                            "proxy port must be between 1 and 65535".to_string(),
                        ))
                    }
                    None => None,
                };
                let updated = self.network.set_proxy(svc, enabled, host, port)?;
                Ok(replies::feature_toggled(
                    ar,
                    &format!("Web proxy on {updated}"),
                    &format!("الوسيط الشبكي لخدمة {updated}"),
                    enabled,
                ))
            }
            "get_location" => {
                let loc = self.network.get_location()?;
                Ok(replies::location_current(ar, &loc))
            }
            "switch_location" => {
                let loc = Self::arg_str(args, "location")
                    .or_else(|| Self::arg_str(args, "value"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("location is required".to_string())
                    })?;
                let out = self.network.switch_location(loc)?;
                Ok(replies::msg(
                    ar,
                    format!("Switched network location to {out}."),
                    format!("تم تبديل موقع الشبكة إلى {out}."),
                ))
            }
            "set_airdrop" => {
                let mode = Self::arg_str(args, "mode")
                    .or_else(|| Self::arg_str(args, "value"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("mode is required for AirDrop".to_string())
                    })?;
                let applied = self.network.set_airdrop_localized(mode, ar)?;
                Ok(replies::airdrop_set(ar, &applied))
            }
            "speed_test" => {
                let res = self.network.speed_test()?;
                Ok(replies::speed_test_result(ar, &res))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported manage_network operation '{other}'"
            ))),
        }
    }

    fn media_playback_ar_msg(
        cmd: MediaPlaybackCommand,
        value: &str,
        include_now_playing_value: bool,
    ) -> String {
        match cmd {
            MediaPlaybackCommand::Play => "تم تشغيل الوسائط.".to_string(),
            MediaPlaybackCommand::Pause => "تم إيقاف التشغيل مؤقتًا.".to_string(),
            MediaPlaybackCommand::NextTrack => "تم الانتقال إلى المقطع التالي.".to_string(),
            MediaPlaybackCommand::PreviousTrack => "تمت العودة إلى المقطع السابق.".to_string(),
            MediaPlaybackCommand::NowPlaying if include_now_playing_value => {
                format!("المقطع الحالي: {value}")
            }
            MediaPlaybackCommand::NowPlaying => "تم التحقق من المقطع الحالي.".to_string(),
            MediaPlaybackCommand::PlayPause => "تم تبديل حالة التشغيل.".to_string(),
        }
    }

    fn handle_media_control(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = req.effective_operation().unwrap_or_default().to_lowercase();
        match op.as_str() {
            "get_volume" => {
                let state = self.media.get_volume()?;
                Ok(replies::volume_state(ar, &state))
            }
            "volume_set" | "set_volume" => {
                let level = Self::parse_u8_arg(args, &["level", "value"]).ok_or_else(|| {
                    OsToolError::InvalidInput("volume level (0-100) is required".to_string())
                })?;
                let applied = self.media.set_volume(level)?;
                Ok(replies::volume_set(ar, applied))
            }
            "volume_up" => {
                let d = Self::arg_i32(args, "delta")
                    .unwrap_or(10)
                    .clamp(-100, 100)
                    .unsigned_abs() as i16;
                let applied = self.media.adjust_volume(d)?;
                Ok(replies::volume_set(ar, applied))
            }
            "volume_down" => {
                let d = Self::arg_i32(args, "delta")
                    .unwrap_or(10)
                    .clamp(-100, 100)
                    .unsigned_abs() as i16;
                let applied = self.media.adjust_volume(-d)?;
                Ok(replies::volume_set(ar, applied))
            }
            "mute" => {
                let muted = self.media.set_mute(Some(true))?;
                Ok(replies::feature_toggled(ar, "Audio mute", "كتم الصوت", muted))
            }
            "unmute" => {
                let muted = self.media.set_mute(Some(false))?;
                Ok(replies::feature_toggled(ar, "Audio mute", "كتم الصوت", muted))
            }
            "toggle_mute" => {
                let desired = Self::parse_opt_bool(args, &["muted", "enabled", "value"]);
                let muted = self.media.set_mute(desired)?;
                Ok(replies::feature_toggled(ar, "Audio mute", "كتم الصوت", muted))
            }
            "mic_volume" | "set_mic_volume" => {
                let level = Self::parse_u8_arg(args, &["level", "value"]).ok_or_else(|| {
                    OsToolError::InvalidInput("microphone volume (0-100) is required".to_string())
                })?;
                let applied = self.media.set_mic_volume(level)?;
                Ok(replies::mic_volume_set(ar, applied))
            }
            "list_audio_devices" => {
                let devices = self.media.list_audio_devices()?;
                Ok(replies::audio_devices(ar, &devices))
            }
            "switch_audio_device" => {
                let name = Self::arg_str(args, "device_name")
                    .or_else(|| Self::arg_str(args, "value"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("device_name is required".to_string())
                    })?;
                let is_input = Self::arg_bool(args, "is_input").unwrap_or(false);
                let switched = self.media.switch_audio_device(name, is_input)?;
                Ok(replies::audio_device_switched(ar, &switched))
            }
            "play_pause" | "play" | "pause" | "next" | "next_track" | "previous"
            | "previous_track" | "now_playing" => {
                let cmd = normalize_media_playback_verb(&op);
                let outcome = self.media.media_playback(cmd)?;
                let ar_msg = Self::media_playback_ar_msg(cmd, &outcome.value, true);
                Ok(replies::msg(ar, outcome.value, ar_msg))
            }
            "music" | "spotify" | "apple_tv" | "tv" => {
                let app = match op.as_str() {
                    "spotify" => MediaApp::Spotify,
                    "apple_tv" | "tv" => MediaApp::Tv,
                    _ => MediaApp::Music,
                };
                let sub = Self::arg_str(args, "subcommand")
                    .or_else(|| Self::arg_str(args, "value"))
                    .unwrap_or("playpause");
                let query = Self::arg_str(args, "query");
                let res = self.media.control_media_app(app, sub, query)?;
                let cmd_norm = normalize_media_playback_verb(sub);
                let ar_msg = Self::media_playback_ar_msg(cmd_norm, &res, false);
                Ok(replies::msg(ar, res, ar_msg))
            }
            "say" | "speak" => {
                let text = Self::arg_str(args, "text")
                    .or_else(|| Self::arg_str(args, "value"))
                    .ok_or_else(|| OsToolError::InvalidInput("text is required for say".to_string()))?;
                let voice = Self::arg_str(args, "voice");
                let rate = Self::arg_u32(args, "rate");
                self.media.speak_text(text, voice, rate)?;
                Ok(replies::spoke_text(ar))
            }
            "play_sound" => {
                let path = Self::arg_str(args, "path")
                    .or_else(|| Self::arg_str(args, "value"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("path is required for play_sound".to_string())
                    })?;
                let played = self.media.play_sound(path)?;
                Ok(replies::played_sound(ar, &played))
            }
            "screenshot" => {
                self.ensure_screen_capture_safe(ar, "screenshots", "التقاط الشاشة")?;
                let opts = ScreenshotOptions {
                    output_path: Self::arg_str(args, "output_path")
                        .or_else(|| Self::arg_str(args, "path"))
                        .map(str::to_string),
                    to_clipboard: Self::arg_bool(args, "to_clipboard").unwrap_or(false),
                    selection: Self::arg_bool(args, "selection").unwrap_or(false),
                    window_id: Self::arg_u32(args, "window_id"),
                };
                let outcome = self.media.take_screenshot(&opts)?;
                Ok(replies::screenshot_saved(ar, &outcome.value))
            }
            "record_screen" | "record_audio" | "record_voice_memo" | "voice_memo"
            | "record_movie" | "start_recording" => {
                let kind = match op.as_str() {
                    "record_voice_memo" | "voice_memo" => RecordingKind::VoiceMemo,
                    "record_audio" => RecordingKind::Audio,
                    "record_movie" => RecordingKind::Movie,
                    _ => match Self::arg_str(args, "kind")
                        .map(str::to_lowercase)
                        .as_deref()
                    {
                        Some("voice_memo") => RecordingKind::VoiceMemo,
                        Some("audio") => RecordingKind::Audio,
                        Some("movie") | Some("video") => RecordingKind::Movie,
                        _ => RecordingKind::Screen,
                    },
                };
                if matches!(kind, RecordingKind::Screen) {
                    self.ensure_screen_capture_safe(ar, "screen recordings", "تسجيل الشاشة")?;
                }
                let out = Self::arg_str(args, "output_path").or_else(|| Self::arg_str(args, "title"));
                let started = self.media.start_recording_localized(kind, out, ar)?;
                Ok(replies::msg(
                    ar,
                    format!("Started {started} recording."),
                    "تم بدء التسجيل المطلوب.".to_string(),
                ))
            }
            "stop_recording" => {
                let _ = self.media.stop_recording_localized(ar)?;
                Ok(replies::msg(
                    ar,
                    "Stopped active recording.".to_string(),
                    "تم إيقاف التسجيل النشط.".to_string(),
                ))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported media_control operation '{other}'"
            ))),
        }
    }

    fn handle_calendar_and_reminders(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = req.effective_operation().unwrap_or_default().to_lowercase();
        match op.as_str() {
            "list_calendars" => {
                let cals = self.calendar.list_calendars()?;
                Ok(replies::string_list(
                    ar,
                    "No calendars available.",
                    "لا توجد تقويمات متاحة.",
                    "Calendars",
                    "التقويمات",
                    &cals,
                ))
            }
            "list" | "query" | "search" | "get" | "read" | "show" | "check" | "list_events" => {
                let query = EventQuery {
                    when: Self::arg_str(args, "when").map(str::to_string),
                    start: Self::arg_str(args, "start").map(str::to_string),
                    end: Self::arg_str(args, "end").map(str::to_string),
                    calendar_name: Self::arg_str(args, "calendar_name").map(str::to_string),
                    query: Self::arg_str(args, "query")
                        .or_else(|| Self::arg_str(args, "title"))
                        .map(str::to_string),
                    limit: Self::arg_u32(args, "limit").unwrap_or(20) as usize,
                };
                let events = self.calendar.list_events(&query)?;
                Ok(replies::events_listed(ar, &events))
            }
            "create" | "create_event" | "add_event" | "create_event_with_invites" => {
                let title = Self::arg_str(args, "title")
                    .ok_or_else(|| OsToolError::InvalidInput("title is required".to_string()))?
                    .to_string();
                let mut attendees = Self::arg_str_list(args, "attendees");
                if attendees.is_empty() {
                    if let Some(s) = Self::arg_str(args, "attendees") {
                        attendees.extend(
                            s.split(',')
                                .map(str::trim)
                                .filter(|v| !v.is_empty())
                                .map(str::to_string),
                        );
                    }
                }
                let mut invitees = Self::arg_str_list(args, "invitees");
                if invitees.is_empty() {
                    if let Some(s) = Self::arg_str(args, "invitees") {
                        invitees.extend(
                            s.split(',')
                                .map(str::trim)
                                .filter(|v| !v.is_empty())
                                .map(str::to_string),
                        );
                    }
                }
                for inv in invitees {
                    if !attendees.contains(&inv) {
                        attendees.push(inv);
                    }
                }
                if op == "create"
                    && attendees.is_empty()
                    && Self::arg_str(args, "list_name").is_some()
                    && Self::arg_str(args, "start").is_none()
                    && Self::arg_str(args, "calendar_name").is_none()
                {
                    let rem = self.calendar.create_reminder(&CreateReminderInput {
                        title,
                        when: Self::arg_str(args, "when").map(str::to_string),
                        list_name: Self::arg_str(args, "list_name").map(str::to_string),
                        notes: Self::arg_str(args, "notes").map(str::to_string),
                    })?;
                    return Ok(replies::reminder_created(ar, &rem));
                }
                let ev = self.calendar.create_event(&CreateEventInput {
                    title,
                    start: Self::arg_str(args, "start").map(str::to_string),
                    end: Self::arg_str(args, "end").map(str::to_string),
                    when: Self::arg_str(args, "when").map(str::to_string),
                    calendar_name: Self::arg_str(args, "calendar_name").map(str::to_string),
                    location: Self::arg_str(args, "location").map(str::to_string),
                    notes: Self::arg_str(args, "notes").map(str::to_string),
                    attendees,
                })?;
                Ok(replies::event_created(ar, &ev))
            }
            "delete_event" => {
                let target = Self::arg_str(args, "title")
                    .or_else(|| Self::arg_str(args, "query"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("title is required for delete_event".to_string())
                    })?;
                let removed = self.calendar.delete_event(target, Self::arg_str(args, "when"))?;
                Ok(replies::msg(
                    ar,
                    format!("Deleted event '{removed}'."),
                    format!("تم حذف الموعد '{removed}'."),
                ))
            }
            "list_reminders" => {
                let list_name = Self::arg_str(args, "list_name");
                let include_completed = Self::arg_bool(args, "include_completed").unwrap_or(false);
                let items = self.calendar.list_reminders(list_name, include_completed)?;
                Ok(replies::reminders_listed(ar, &items))
            }
            "create_reminder" => {
                let title = Self::arg_str(args, "title")
                    .ok_or_else(|| OsToolError::InvalidInput("title is required".to_string()))?
                    .to_string();
                let rem = self.calendar.create_reminder(&CreateReminderInput {
                    title,
                    when: Self::arg_str(args, "when").map(str::to_string),
                    list_name: Self::arg_str(args, "list_name").map(str::to_string),
                    notes: Self::arg_str(args, "notes").map(str::to_string),
                })?;
                Ok(replies::reminder_created(ar, &rem))
            }
            "complete_reminder" => {
                let target = Self::arg_str(args, "title")
                    .or_else(|| Self::arg_str(args, "query"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("title is required for complete_reminder".to_string())
                    })?;
                let done = self
                    .calendar
                    .complete_reminder(target, Self::arg_str(args, "list_name"))?;
                Ok(replies::msg(
                    ar,
                    format!("Completed reminder '{done}'."),
                    format!("تم إكمال التذكير '{done}'."),
                ))
            }
            "delete_reminder" => {
                let target = Self::arg_str(args, "title")
                    .or_else(|| Self::arg_str(args, "query"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("title is required for delete_reminder".to_string())
                    })?;
                let removed = self
                    .calendar
                    .delete_reminder(target, Self::arg_str(args, "list_name"))?;
                Ok(replies::msg(
                    ar,
                    format!("Deleted reminder '{removed}'."),
                    format!("تم حذف التذكير '{removed}'."),
                ))
            }
            "open_calendar_view" => {
                let view = Self::arg_str(args, "view").unwrap_or("week");
                let switched = self
                    .calendar
                    .open_calendar_view(view, Self::arg_str(args, "when"))?;
                Ok(replies::msg(
                    ar,
                    format!("Switched Calendar to {switched}."),
                    "تم تغيير عرض تطبيق التقويم.".to_string(),
                ))
            }
            "list_notes" => {
                let folder = Self::arg_str(args, "folder");
                let limit = Self::arg_u32(args, "limit").unwrap_or(20) as usize;
                let notes = self.calendar.list_notes(folder, limit)?;
                Ok(replies::notes_listed(ar, &notes))
            }
            "search_notes" => {
                let q = Self::arg_str(args, "query")
                    .or_else(|| Self::arg_str(args, "title"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("query is required for search_notes".to_string())
                    })?;
                let limit = Self::arg_u32(args, "limit").unwrap_or(20) as usize;
                let notes = self.calendar.search_notes(q, limit)?;
                Ok(replies::notes_listed(ar, &notes))
            }
            "get_note" | "read_note" => {
                let title = Self::arg_str(args, "title").ok_or_else(|| {
                    OsToolError::InvalidInput("title is required to read a note".to_string())
                })?;
                let note = self.calendar.get_note(title, Self::arg_str(args, "folder"))?;
                Ok(replies::note_read(ar, &note))
            }
            "create_note" => {
                let title = Self::arg_str(args, "title").ok_or_else(|| {
                    OsToolError::InvalidInput("title is required to create a note".to_string())
                })?;
                let body = Self::arg_str(args, "body")
                    .or_else(|| Self::arg_str(args, "notes"))
                    .unwrap_or("");
                let created = self
                    .calendar
                    .create_note(title, body, Self::arg_str(args, "folder"))?;
                Ok(replies::msg(
                    ar,
                    format!("Created note '{created}'."),
                    format!("تم إنشاء الملاحظة '{created}'."),
                ))
            }
            "append_note" => {
                let title = Self::arg_str(args, "title").ok_or_else(|| {
                    OsToolError::InvalidInput("title is required to append to a note".to_string())
                })?;
                let text = Self::arg_str(args, "body")
                    .or_else(|| Self::arg_str(args, "text"))
                    .or_else(|| Self::arg_str(args, "notes"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("body/text is required for append_note".to_string())
                    })?;
                let updated = self
                    .calendar
                    .append_note(title, text, Self::arg_str(args, "folder"))?;
                Ok(replies::msg(
                    ar,
                    format!("Appended text to note '{updated}'."),
                    format!("تمت إضافة النص إلى الملاحظة '{updated}'."),
                ))
            }
            "delete_note" => {
                let title = Self::arg_str(args, "title").ok_or_else(|| {
                    OsToolError::InvalidInput("title is required to delete a note".to_string())
                })?;
                let deleted = self.calendar.delete_note(title, Self::arg_str(args, "folder"))?;
                Ok(replies::msg(
                    ar,
                    format!("Deleted note '{deleted}'."),
                    format!("تم حذف الملاحظة '{deleted}'."),
                ))
            }
            other if ClockOp::parse(other).is_some() => {
                let clock_op = ClockOp::parse(other).expect("checked Some");
                let when_or_secs = Self::arg_str(args, "when")
                    .or_else(|| Self::arg_str(args, "alarm_id"))
                    .map(str::to_string)
                    .or_else(|| Self::arg_u32(args, "duration_seconds").map(|s| s.to_string()));
                if clock_op.requires_value() && when_or_secs.is_none() {
                    return Err(OsToolError::InvalidInput(
                        "when or duration_seconds is required".to_string(),
                    ));
                }
                let outcome = self.calendar.execute_clock_op(
                    clock_op,
                    Self::arg_str(args, "title"),
                    when_or_secs.as_deref(),
                    ar,
                )?;
                Ok(replies::clock_op_result(ar, clock_op, &outcome))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported calendar_and_reminders operation '{other}'"
            ))),
        }
    }

    fn handle_send_message(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let recipient = Self::arg_str(args, "recipient");
        let op_raw = req.effective_operation().unwrap_or_default().to_lowercase();
        let op = if op_raw.is_empty() && recipient.is_some() {
            match Self::arg_str(args, "channel")
                .map(str::to_lowercase)
                .as_deref()
            {
                Some("email" | "mail" | "mailto") => "send_email".to_string(),
                Some("facetime" | "facetime_audio" | "facetime_video" | "facetime-audio") => {
                    "facetime_call".to_string()
                }
                Some("phone" | "tel" | "call") => "phone_call".to_string(),
                _ => "send".to_string(),
            }
        } else {
            op_raw
        };
        let body = Self::arg_str(args, "body")
            .or_else(|| Self::arg_str(args, "text"))
            .unwrap_or("");
        match op.as_str() {
            "search" | "search_contacts" | "get_contact" | "list" | "lookup" => {
                let q = Self::arg_str(args, "query")
                    .or(recipient)
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("query or recipient is required".to_string())
                    })?;
                let limit = Self::arg_u32(args, "limit").unwrap_or(10) as usize;
                let matches = self.communication.search_contacts(q, limit)?;
                Ok(replies::contacts_listed(ar, &matches))
            }
            "send" | "send_message" | "send_imessage" | "send_sms" => {
                let to = recipient.ok_or_else(|| {
                    OsToolError::InvalidInput("recipient is required to send message".to_string())
                })?;
                let svc = match Self::arg_str(args, "channel")
                    .map(str::to_lowercase)
                    .as_deref()
                {
                    Some("sms") => MessageService::Sms,
                    Some("imessage") => MessageService::IMessage,
                    _ if op == "send_sms" => MessageService::Sms,
                    _ if op == "send_imessage" => MessageService::IMessage,
                    _ => MessageService::Auto,
                };
                let sent_to = self.communication.send_message(to, body, svc)?;
                Ok(replies::msg(
                    ar,
                    format!("Sent message to {sent_to}."),
                    format!("تم إرسال الرسالة إلى {sent_to}."),
                ))
            }
            "open_chat" => {
                let to = recipient.ok_or_else(|| {
                    OsToolError::InvalidInput("recipient is required for open_chat".to_string())
                })?;
                let opened = self.communication.open_chat(
                    to,
                    Self::arg_str(args, "body").or_else(|| Self::arg_str(args, "text")),
                )?;
                Ok(replies::msg(
                    ar,
                    format!("Opened chat compose view for {opened}."),
                    format!("تم فتح نافذة المحادثة مع {opened}."),
                ))
            }
            "list_unread_emails" | "read" | "check" => {
                let limit = Self::arg_u32(args, "limit").unwrap_or(10) as usize;
                let emails = self.communication.list_unread_emails(limit)?;
                Ok(replies::emails_listed(ar, &emails))
            }
            "search_emails" => {
                let q = Self::arg_str(args, "query")
                    .or(recipient)
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("query is required for search_emails".to_string())
                    })?;
                let limit = Self::arg_u32(args, "limit").unwrap_or(10) as usize;
                let emails = self.communication.search_emails(q, limit)?;
                Ok(replies::emails_listed(ar, &emails))
            }
            "draft" | "draft_email" | "open_mailto" => {
                let to = recipient.ok_or_else(|| {
                    OsToolError::InvalidInput("recipient is required to draft email".to_string())
                })?;
                let subject = Self::arg_str(args, "subject").unwrap_or("");
                let cc = Self::arg_str(args, "cc").map(str::to_string);
                let bcc = Self::arg_str(args, "bcc").map(str::to_string);
                let saved = self.communication.draft_email(&EmailDraftInput {
                    recipient: to.to_string(),
                    subject: subject.to_string(),
                    body: body.to_string(),
                    cc,
                    bcc,
                })?;
                Ok(replies::msg(
                    ar,
                    format!("Opened email draft to {saved}."),
                    format!("تم فتح مسودة بريد إلكتروني إلى {saved}."),
                ))
            }
            "send_email" => {
                let to = recipient.ok_or_else(|| {
                    OsToolError::InvalidInput("recipient is required to send email".to_string())
                })?;
                let subject = Self::arg_str(args, "subject").unwrap_or("");
                let cc = Self::arg_str(args, "cc").map(str::to_string);
                let bcc = Self::arg_str(args, "bcc").map(str::to_string);
                let sent_to = self.communication.send_email(&EmailDraftInput {
                    recipient: to.to_string(),
                    subject: subject.to_string(),
                    body: body.to_string(),
                    cc,
                    bcc,
                })?;
                Ok(replies::msg(
                    ar,
                    format!("Sent email to {sent_to}."),
                    format!("تم إرسال البريد الإلكتروني إلى {sent_to}."),
                ))
            }
            "flag_email" | "mark_read" => {
                let needle = Self::arg_str(args, "query")
                    .or_else(|| Self::arg_str(args, "subject"))
                    .or(recipient)
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("query or subject is required".to_string())
                    })?;
                let flag = Self::arg_bool(args, "flag");
                let read = Self::arg_bool(args, "read");
                let subj = self.communication.flag_or_mark_email(needle, flag, read)?;
                Ok(replies::msg(
                    ar,
                    format!("Updated email '{subj}'."),
                    format!("تم تحديث حالة رسالة البريد '{subj}'."),
                ))
            }
            "archive_email" => {
                let subj = if let Some(msg_id) = Self::arg_str(args, "message_id") {
                    self.communication.archive_email_by_id(msg_id)?
                } else {
                    let needle = Self::arg_str(args, "query")
                        .or_else(|| Self::arg_str(args, "subject"))
                        .or(recipient)
                        .ok_or_else(|| {
                            OsToolError::InvalidInput(
                                "message_id, query, or subject is required for archive_email"
                                    .to_string(),
                            )
                        })?;
                    self.communication.archive_email(needle)?
                };
                Ok(replies::email_archived(ar, &subj))
            }
            "move_email" | "move_email_sensitive" => {
                let dest = Self::arg_str(args, "destination_mailbox")
                    .or_else(|| Self::arg_str(args, "mailbox"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput(
                            "destination_mailbox is required for move_email".to_string(),
                        )
                    })?;
                let subj = if let Some(msg_id) = Self::arg_str(args, "message_id") {
                    self.communication.move_email_by_id(msg_id, dest)?
                } else {
                    let needle = Self::arg_str(args, "query")
                        .or_else(|| Self::arg_str(args, "subject"))
                        .or(recipient)
                        .ok_or_else(|| {
                            OsToolError::InvalidInput(
                                "message_id, query, or subject is required for move_email"
                                    .to_string(),
                            )
                        })?;
                    self.communication.move_email(needle, dest)?
                };
                Ok(replies::email_moved(ar, &subj, dest))
            }
            "facetime_call" | "phone_call" | "call" => {
                let to = recipient.ok_or_else(|| {
                    OsToolError::InvalidInput("recipient is required to place a call".to_string())
                })?;
                let ch = Self::arg_str(args, "channel")
                    .map(str::to_lowercase)
                    .unwrap_or_default();
                let kind = if ch == "facetime_audio" || ch == "facetime-audio" {
                    CallKind::FaceTimeAudio
                } else if op == "facetime_call" || ch.contains("facetime") {
                    CallKind::FaceTimeVideo
                } else {
                    CallKind::Phone
                };
                let target = self.communication.place_call(to, kind)?;
                Ok(replies::call_placed(ar, &target, kind))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported send_message operation '{other}'"
            ))),
        }
    }

    fn handle_manage_contacts(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = req.effective_operation().unwrap_or_default().to_lowercase();
        match op.as_str() {
            "search" | "search_contacts" | "get" | "get_contact" | "list" => {
                let q = Self::arg_str(args, "query")
                    .or_else(|| Self::arg_str(args, "given_name"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("query is required to search contacts".to_string())
                    })?;
                let limit = Self::arg_u32(args, "limit").unwrap_or(10) as usize;
                let matches = self.communication.search_contacts(q, limit)?;
                Ok(replies::contacts_listed(ar, &matches))
            }
            "create" | "create_contact" => {
                let given_name = Self::arg_str(args, "given_name")
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("given_name is required for create_contact".to_string())
                    })?
                    .to_string();
                let created = self.communication.create_contact(&CreateContactInput {
                    given_name,
                    family_name: Self::arg_str(args, "family_name").map(str::to_string),
                    phone: Self::arg_str(args, "phone").map(str::to_string),
                    email: Self::arg_str(args, "email").map(str::to_string),
                    organization: Self::arg_str(args, "organization").map(str::to_string),
                })?;
                Ok(replies::msg(
                    ar,
                    format!("Created contact '{}'.", created.full_name),
                    format!("تم إنشاء جهة الاتصال '{}'.", created.full_name),
                ))
            }
            "update" | "update_contact" => {
                let input = UpdateContactInput {
                    contact_id: Self::arg_str(args, "contact_id").map(str::to_string),
                    query: Self::arg_str(args, "query").map(str::to_string),
                    given_name: Self::arg_str(args, "given_name").map(str::to_string),
                    family_name: Self::arg_str(args, "family_name").map(str::to_string),
                    phone: Self::arg_str(args, "phone").map(str::to_string),
                    email: Self::arg_str(args, "email").map(str::to_string),
                    organization: Self::arg_str(args, "organization").map(str::to_string),
                };
                if input.contact_id.is_none() && input.query.is_none() {
                    return Err(OsToolError::InvalidInput(
                        "contact_id or query is required for update_contact".to_string(),
                    ));
                }
                let has_field = [
                    &input.given_name,
                    &input.family_name,
                    &input.phone,
                    &input.email,
                    &input.organization,
                ]
                .iter()
                .any(|f| f.is_some());
                if !has_field {
                    return Err(OsToolError::InvalidInput(
                        "at least one field (given_name, family_name, phone, email, organization) is required to update a contact".to_string(),
                    ));
                }
                let updated = self.communication.update_contact(&input)?;
                Ok(replies::msg(
                    ar,
                    format!("Updated contact '{}'.", updated.full_name),
                    format!("تم تحديث جهة الاتصال '{}'.", updated.full_name),
                ))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported manage_contacts operation '{other}'"
            ))),
        }
    }

    fn handle_list_shortcuts(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let folder = Self::arg_str(req.arguments.as_ref(), "folder");
        let items = self.shortcuts.list_shortcuts(folder)?;
        Ok(replies::shortcuts_listed(ar, &items))
    }

    fn handle_run_shortcut(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let name = Self::arg_str(args, "shortcut_name")
            .or_else(|| Self::arg_str(args, "name"))
            .ok_or_else(|| {
                OsToolError::InvalidInput("shortcut_name is required for run_shortcut".to_string())
            })?;
        let opts = RunShortcutOptions {
            input_text: Self::arg_str(args, "input_text"),
            input_path: Self::arg_str(args, "input_path"),
            output_path: Self::arg_str(args, "output_path"),
        };
        let out = self.shortcuts.run_named_shortcut(name, &opts, ar)?;
        Ok(replies::shortcut_ran(ar, name, &out))
    }

    fn handle_run_terminal_command(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let cmd = Self::arg_str(args, "command").ok_or_else(|| {
            OsToolError::InvalidInput("command is required for run_terminal_command".to_string())
        })?;
        let terminal_app = Self::arg_str(args, "terminal_app");
        let app = self.utilities.run_terminal_command(cmd, terminal_app)?;
        Ok(replies::terminal_command_ran(ar, &app, cmd))
    }

    fn handle_connect_screen_sharing(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let host = Self::arg_str(args, "host").ok_or_else(|| {
            OsToolError::InvalidInput("host is required for connect_screen_sharing".to_string())
        })?;
        let connected = self.utilities.connect_screen_sharing(host)?;
        Ok(replies::screen_sharing_opened(ar, &connected))
    }

    fn handle_show_native_prompt(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let kind = NativePromptKind::parse(req.effective_operation().as_deref())?;
        let prompt = NativePromptRequest {
            kind,
            title: Self::arg_str(args, "title").unwrap_or("ULTRON").to_string(),
            message: Self::arg_str(args, "message")
                .or_else(|| Self::arg_str(args, "body"))
                .unwrap_or("")
                .to_string(),
            buttons: Self::arg_str_list(args, "buttons"),
            items: Self::arg_str_list(args, "items"),
            default_answer: Self::arg_str(args, "default_answer").map(str::to_string),
        };
        let out = self.utilities.show_native_prompt(&prompt)?;
        Ok(replies::native_prompt_result(ar, &out))
    }

    fn handle_lookup_definition(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<String, OsToolError> {
        let word = Self::arg_str(req.arguments.as_ref(), "word").ok_or_else(|| {
            OsToolError::InvalidInput("word is required for lookup_definition".to_string())
        })?;
        let outcome = self.domain11.lookup_definition(word)?;
        Ok(replies::definition_result(ar, &outcome.value))
    }

    fn handle_open_maps(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = req.effective_operation().unwrap_or_default().to_lowercase();
        let destination = Self::arg_str(args, "destination");
        if op == "directions" || destination.is_some() {
            let dest = destination
                .or_else(|| Self::arg_str(args, "query"))
                .ok_or_else(|| {
                    OsToolError::InvalidInput("destination is required for Maps directions".to_string())
                })?;
            let mode = MapsMode::parse(Self::arg_str(args, "mode"))?;
            let source = Self::arg_str(args, "source");
            self.domain11.open_maps_directions(dest, source, mode)?;
            return Ok(replies::maps_opened(ar, dest, true));
        }
        let query = Self::arg_str(args, "query").ok_or_else(|| {
            OsToolError::InvalidInput("query or destination is required for open_maps".to_string())
        })?;
        self.domain11.open_maps_search(query)?;
        Ok(replies::maps_opened(ar, query, false))
    }

    fn handle_open_weather(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = WeatherOp::parse(req.effective_operation().as_deref())?;
        let loc = Self::arg_str(args, "location");
        let output = self.domain11.open_weather(op, loc, ar)?;
        Ok(replies::weather_result(ar, &output, loc))
    }

    fn handle_open_find_my(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let target = FindMyTarget::parse(Self::arg_str(req.arguments.as_ref(), "target"))?;
        let opened = self.domain11.open_find_my(target)?;
        Ok(replies::find_my_opened(ar, opened))
    }

    fn handle_open_podcasts(&self, ar: bool) -> Result<String, OsToolError> {
        self.domain11.open_podcasts()?;
        Ok(replies::podcasts_opened(ar))
    }

    fn resolve_photo_container_target(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<Result<PhotoContainer, AmbiguousToolPayload>, OsToolError> {
        let args = req.arguments.as_ref();
        if let Some(target_id) = Self::arg_str(args, "target_id") {
            let kind = Self::arg_str(args, "target_type")
                .unwrap_or("album")
                .to_lowercase();
            let name = Self::arg_str(args, "album_name")
                .or_else(|| Self::arg_str(args, "query"))
                .unwrap_or(target_id)
                .to_string();
            return Ok(Ok(PhotoContainer {
                id: target_id.to_string(),
                name,
                kind,
            }));
        }
        let q = Self::arg_str(args, "album_name")
            .or_else(|| Self::arg_str(args, "query"))
            .ok_or_else(|| {
                OsToolError::InvalidInput(
                    "album_name, query, or target_id is required for delete_photos".to_string(),
                )
            })?;
        let kind = Self::arg_str(args, "target_type");
        let matches = self.domain11.list_photo_containers(q, kind)?;
        if matches.is_empty() {
            return Err(OsToolError::Execution(format!(
                "no Photos album or folder matched '{q}'"
            )));
        }
        if matches.len() == 1 {
            return Ok(Ok(matches.into_iter().next().unwrap()));
        }
        let candidates: Vec<OsToolCandidate> = matches
            .iter()
            .take(5)
            .map(|c| {
                let mut arg_map = serde_json::Map::new();
                arg_map.insert("operation".to_string(), json!("delete_photos"));
                arg_map.insert("target_id".to_string(), json!(c.id));
                arg_map.insert("target_type".to_string(), json!(c.kind));
                arg_map.insert("album_name".to_string(), json!(c.name));
                OsToolCandidate {
                    label: format!("{} ({})", c.name, c.kind),
                    score: None,
                    arguments: Some(Value::Object(arg_map)),
                }
            })
            .collect();
        let choice_labels: Vec<String> = candidates.iter().take(3).map(|c| c.label.clone()).collect();
        let question = if ar {
            format!(
                "تم العثور على عدة ألبومات أو مجلدات صور مطابقة لـ '{q}'. أيّها تريد حذفه: {}؟",
                choice_labels.join("، ")
            )
        } else {
            format!(
                "Multiple Photos albums or folders matched '{q}'. Which one should I delete: {}?",
                choice_labels.join(", ")
            )
        };
        let summary = if ar {
            format!("تم العثور على {} عناصر مطابقة في الصور لـ '{q}'.", matches.len())
        } else {
            format!("Multiple Photos items ({}) matched '{q}'.", matches.len())
        };
        Ok(Err(AmbiguousToolPayload {
            summary,
            is_safe: false,
            rankable: false,
            candidates,
            question: Some(question),
        }))
    }

    fn handle_manage_photos_outcome(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<ToolExecutionOutcome, OsToolError> {
        let args = req.arguments.as_ref();
        let op = req.effective_operation().unwrap_or_default().to_lowercase();
        match op.as_str() {
            "search" | "search_photos" => {
                let q = Self::arg_str(args, "query").ok_or_else(|| {
                    OsToolError::InvalidInput("query is required for search_photos".to_string())
                })?;
                let limit = Self::arg_u32(args, "limit").unwrap_or(10) as usize;
                let items = self.domain11.search_photos(q, limit)?;
                Ok(ToolExecutionOutcome::Executed(replies::photos_listed(ar, &items)))
            }
            "slideshow" | "start_slideshow" => {
                let album = Self::arg_str(args, "album_name");
                let q = Self::arg_str(args, "query");
                let started = self.domain11.start_slideshow(album, q)?;
                Ok(ToolExecutionOutcome::Executed(replies::slideshow_started(ar, &started)))
            }
            "export" | "export_photos" => {
                let q = Self::arg_str(args, "query")
                    .or_else(|| Self::arg_str(args, "album_name"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("query is required for export_photos".to_string())
                    })?;
                let dest = Self::arg_str(args, "dest_dir")
                    .or_else(|| Self::arg_str(args, "output_path"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("dest_dir is required for export_photos".to_string())
                    })?;
                let originals = Self::arg_bool(args, "originals").unwrap_or(false);
                let summary = self.domain11.export_photos(q, dest, originals)?;
                Ok(ToolExecutionOutcome::Executed(replies::photos_exported(ar, &summary)))
            }
            "delete" | "delete_photos" | "delete_album" | "delete_folder" => {
                match self.resolve_photo_container_target(req, ar)? {
                    Err(ambiguous) => Ok(ToolExecutionOutcome::Ambiguous(ambiguous)),
                    Ok(container) => {
                        let removed = self
                            .domain11
                            .delete_photo_container(&container.id, &container.kind)?;
                        Ok(ToolExecutionOutcome::Executed(replies::photo_container_deleted(
                            ar,
                            &container.kind,
                            &removed,
                        )))
                    }
                }
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported manage_photos operation '{other}'"
            ))),
        }
    }

    fn handle_books_shortcut(
        &self,
        req: &OsToolRequest,
        ar: bool,
        is_audiobook: bool,
    ) -> Result<String, OsToolError> {
        let title = Self::arg_str(req.arguments.as_ref(), "book_title")
            .or_else(|| Self::arg_str(req.arguments.as_ref(), "title"));
        let out = if is_audiobook {
            self.domain11.play_audiobook(title, ar)?
        } else {
            self.domain11.open_book(title, ar)?
        };
        let (label_en, label_ar) = match (is_audiobook, title) {
            (false, Some(t)) => (
                format!("Opened book '{t}' in Apple Books."),
                format!("تم فتح الكتاب '{t}' في Apple Books."),
            ),
            (false, None) => (
                "Opened most recent book in Apple Books.".to_string(),
                "تم فتح أحدث كتاب في Apple Books.".to_string(),
            ),
            (true, Some(t)) => (
                format!("Playing audiobook '{t}' in Apple Books."),
                format!("تم تشغيل الكتاب الصوتي '{t}' في Apple Books."),
            ),
            (true, None) => (
                "Resumed most recent audiobook in Apple Books.".to_string(),
                "تم استئناف أحدث كتاب صوتي في Apple Books.".to_string(),
            ),
        };
        Ok(replies::shortcut_action_done(ar, label_en, label_ar, &out))
    }

    fn handle_open_book(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        self.handle_books_shortcut(req, ar, false)
    }

    fn handle_play_audiobook(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        self.handle_books_shortcut(req, ar, true)
    }

    fn handle_play_podcast(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let name = Self::arg_str(req.arguments.as_ref(), "podcast_name")
            .or_else(|| Self::arg_str(req.arguments.as_ref(), "query"))
            .ok_or_else(|| {
                OsToolError::InvalidInput("podcast_name is required for play_podcast".to_string())
            })?;
        let out = self.domain11.play_podcast(name, ar)?;
        Ok(replies::shortcut_action_done(
            ar,
            format!("Playing podcast '{name}'."),
            format!("تم تشغيل البودكاست '{name}'."),
            &out,
        ))
    }

    fn handle_control_home(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let home_url = Self::arg_str(args, "home_url");
        let target = Self::arg_str(args, "target");
        let out = self.domain11.control_home(home_url, target, ar)?;
        let label = target.or(home_url).unwrap_or("Home");
        Ok(replies::shortcut_action_done(
            ar,
            format!("Executed Home action for '{label}'."),
            format!("تم تنفيذ إجراء تطبيق المنزل لـ '{label}'."),
            &out,
        ))
    }

    fn resolve_click_quartz_coords(
        &self,
        args: Option<&Value>,
    ) -> Result<(i32, i32, Option<super::ax_tree::AxElementNode>), OsToolError> {
        if let Some(element_id) = Self::arg_str(args, "element_id") {
            let guard = self
                .last_ax_snapshot
                .lock()
                .map_err(|_| OsToolError::Execution("AX snapshot lock poisoned".to_string()))?;
            let snapshot = guard.as_ref().ok_or_else(|| {
                OsToolError::InvalidInput(
                    "no AX tree snapshot captured yet; call get_ax_tree before clicking by element_id"
                        .to_string(),
                )
            })?;
            let (cx, cy, node) = resolve_ax_element_center(snapshot, element_id)?;
            return Ok((cx, cy, Some(node)));
        }

        let raw_x = Self::arg_f64(args, "x").ok_or_else(|| {
            OsToolError::InvalidInput(
                "computer_use click requires element_id or (x, y) coordinates".to_string(),
            )
        })?;
        let raw_y = Self::arg_f64(args, "y").ok_or_else(|| {
            OsToolError::InvalidInput(
                "computer_use click requires element_id or (x, y) coordinates".to_string(),
            )
        })?;
        let coord_space = Self::arg_str(args, "coordinate_space")
            .unwrap_or("screenshot_px")
            .to_lowercase();
        let (gx, gy) = if coord_space == "quartz_pt" {
            if !raw_x.is_finite() || !raw_y.is_finite() {
                return Err(OsToolError::InvalidInput(
                    "quartz coordinates must be finite numbers".to_string(),
                ));
            }
            (raw_x.round() as i32, raw_y.round() as i32)
        } else {
            let guard = self
                .last_capture_meta
                .lock()
                .map_err(|_| OsToolError::Execution("capture metadata lock poisoned".to_string()))?;
            let meta = guard.as_ref().ok_or_else(|| {
                OsToolError::InvalidInput(
                    "no screenshot metadata available; call capture_screen before screenshot_px click"
                        .to_string(),
                )
            })?;
            resolve_screenshot_coords_to_quartz(raw_x, raw_y, meta)?
        };
        Ok((gx, gy, None))
    }

    fn handle_computer_use_outcome(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<ToolExecutionOutcome, OsToolError> {
        let args = req.arguments.as_ref();
        let op = req.effective_operation().unwrap_or_default().to_lowercase();
        match op.as_str() {
            "get_ax_tree" => {
                let max_depth = Self::arg_u32(args, "max_depth")
                    .map(|v| v as usize)
                    .unwrap_or(MAX_AX_DEPTH);
                let max_elements = Self::arg_u32(args, "max_elements")
                    .map(|v| v as usize)
                    .unwrap_or(MAX_AX_ELEMENTS);
                let snap = self
                    .ax_tree
                    .extract_frontmost_ax_tree(max_depth, max_elements)?;
                let count = snap.elements.len();
                let data = serde_json::to_value(&snap).map_err(|e| {
                    OsToolError::Execution(format!("failed to serialize AX snapshot: {e}"))
                })?;
                if let Ok(mut guard) = self.last_ax_snapshot.lock() {
                    *guard = Some(snap);
                }
                let summary = replies::msg(
                    ar,
                    format!("Captured AX tree ({count} elements)."),
                    format!("تم التقاط شجرة عناصر الواجهة ({count} عنصر)."),
                );
                Ok(ToolExecutionOutcome::ExecutedWithData { summary, data })
            }
            "capture_screen" => {
                let frame = self.ax_tree.capture_screen_for_computer_use(ar)?;
                let meta = frame.metadata.clone();
                let data = serde_json::to_value(&frame).map_err(|e| {
                    OsToolError::Execution(format!("failed to serialize screenshot frame: {e}"))
                })?;
                if let Ok(mut guard) = self.last_capture_meta.lock() {
                    *guard = Some(meta.clone());
                }
                let summary = replies::msg(
                    ar,
                    format!(
                        "Captured screen ({}x{} px @ {:.1}x).",
                        meta.pixel_width, meta.pixel_height, meta.backing_scale_factor
                    ),
                    format!(
                        "تم التقاط الشاشة ({}×{} بكسل @ {:.1}x).",
                        meta.pixel_width, meta.pixel_height, meta.backing_scale_factor
                    ),
                );
                Ok(ToolExecutionOutcome::ExecutedWithData { summary, data })
            }
            "click" | "press" => {
                let executor = self.os_executor.as_ref().ok_or_else(|| {
                    OsToolError::Execution("OS input executor is unavailable".to_string())
                })?;
                let (gx, gy, resolved_node) = self.resolve_click_quartz_coords(args)?;
                let button = match Self::arg_str(args, "button")
                    .unwrap_or("left")
                    .to_lowercase()
                    .as_str()
                {
                    "right" => MouseButton::Right,
                    "middle" => MouseButton::Middle,
                    _ => MouseButton::Left,
                };
                executor.execute_sequence(vec![
                    OsAction::MoveMouseAbs { x: gx, y: gy },
                    OsAction::Click(button),
                ])?;
                let target_desc = resolved_node
                    .map(|n| format!("'{}' ({})", n.label, n.element_id))
                    .or_else(|| {
                        req.element_label
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .map(|s| format!("'{s}'"))
                    })
                    .unwrap_or_else(|| format!("({gx}, {gy})"));
                Ok(ToolExecutionOutcome::Executed(replies::msg(
                    ar,
                    format!("Clicked {target_desc} at ({gx}, {gy})."),
                    format!("تم النقر على {target_desc} عند ({gx}, {gy})."),
                )))
            }
            "type" | "type_text" => {
                let text = req
                    .text
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| args.and_then(|a| a.get("text")).and_then(|v| v.as_str()))
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        OsToolError::InvalidInput(
                            "text is required for computer_use type".to_string(),
                        )
                    })?;
                let mut typed_req = req.clone();
                typed_req.text = Some(text.to_string());
                self.execute_keystroke_via_os_executor(&typed_req, ar)
                    .map(ToolExecutionOutcome::Executed)
            }
            "hotkey" | "keystroke" | "press_key" => {
                let key = req
                    .key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or_else(|| Self::arg_str(args, "key"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput(
                            "key is required for computer_use hotkey".to_string(),
                        )
                    })?;
                let mut key_req = req.clone();
                key_req.text = None;
                key_req.key = Some(key.to_string());
                self.execute_keystroke_via_os_executor(&key_req, ar)
                    .map(ToolExecutionOutcome::Executed)
            }
            "scroll" => {
                let executor = self.os_executor.as_ref().ok_or_else(|| {
                    OsToolError::Execution("OS input executor is unavailable".to_string())
                })?;
                let dx = Self::arg_i32(args, "dx").unwrap_or(0).clamp(-2000, 2000);
                let dy = Self::arg_i32(args, "dy").unwrap_or(0).clamp(-2000, 2000);
                executor.execute_sequence(vec![OsAction::Scroll { dx, dy }])?;
                Ok(ToolExecutionOutcome::Executed(replies::msg(
                    ar,
                    format!("Scrolled by ({dx}, {dy})."),
                    format!("تم التمرير بمقدار ({dx}، {dy})."),
                )))
            }
            "wait" => {
                let executor = self.os_executor.as_ref().ok_or_else(|| {
                    OsToolError::Execution("OS input executor is unavailable".to_string())
                })?;
                let ms = Self::arg_u32(args, "ms").unwrap_or(500).min(10_000) as u64;
                executor.execute_sequence(vec![OsAction::WaitMs(ms)])?;
                Ok(ToolExecutionOutcome::Executed(replies::msg(
                    ar,
                    format!("Waited {ms} ms."),
                    format!("تم الانتظار لمدة {ms} مللي ثانية."),
                )))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported computer_use operation '{other}'"
            ))),
        }
    }

    fn handle_send_message_outcome(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<ToolExecutionOutcome, OsToolError> {
        let op = req.effective_operation().unwrap_or_default().to_lowercase();
        if op == "delete_email" {
            return match self.resolve_delete_email_target(req, ar)? {
                Err(ambiguous) => Ok(ToolExecutionOutcome::Ambiguous(ambiguous)),
                Ok((email, needle)) => {
                    let deleted = if let Some(ref msg_id) = email.message_id {
                        self.communication.delete_email_by_id(msg_id)?
                    } else {
                        self.communication.delete_email(&needle)?
                    };
                    Ok(ToolExecutionOutcome::Executed(replies::msg(
                        ar,
                        format!("Deleted email '{deleted}'."),
                        format!("تم حذف رسالة البريد '{deleted}'."),
                    )))
                }
            };
        }
        self.handle_send_message(req, ar)
            .map(ToolExecutionOutcome::Executed)
    }

    fn handle_manage_contacts_outcome(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<ToolExecutionOutcome, OsToolError> {
        let op = req.effective_operation().unwrap_or_default().to_lowercase();
        if op == "delete_contact" {
            return match self.resolve_contact_target(req, ar, "delete_contact", "delete", "حذفه", false)? {
                Err(ambiguous) => Ok(ToolExecutionOutcome::Ambiguous(ambiguous)),
                Ok((contact, explicit_id, query_used)) => {
                    let removed = if explicit_id || !contact.identifier.trim().is_empty() {
                        self.communication.delete_contact_by_id(&contact.identifier)?
                    } else {
                        self.communication.delete_contact(&query_used)?
                    };
                    Ok(ToolExecutionOutcome::Executed(replies::msg(
                        ar,
                        format!("Deleted contact '{removed}'."),
                        format!("تم حذف جهة الاتصال '{removed}'."),
                    )))
                }
            };
        }
        if matches!(op.as_str(), "update" | "update_contact") {
            let args = req.arguments.as_ref();
            let has_field = ["given_name", "family_name", "phone", "email", "organization"]
                .iter()
                .any(|k| Self::arg_str(args, k).is_some());
            if !has_field {
                return Err(OsToolError::InvalidInput(
                    "at least one field (given_name, family_name, phone, email, organization) is required to update a contact".to_string(),
                ));
            }
            return match self.resolve_contact_target(req, ar, "update_contact", "update", "تحديثه", true)? {
                Err(ambiguous) => Ok(ToolExecutionOutcome::Ambiguous(ambiguous)),
                Ok((contact, _, query_used)) => {
                    let contact_id = (!contact.identifier.trim().is_empty())
                        .then(|| contact.identifier.clone());
                    let updated = self.communication.update_contact(&UpdateContactInput {
                        contact_id,
                        query: Some(query_used),
                        given_name: Self::arg_str(args, "given_name").map(str::to_string),
                        family_name: Self::arg_str(args, "family_name").map(str::to_string),
                        phone: Self::arg_str(args, "phone").map(str::to_string),
                        email: Self::arg_str(args, "email").map(str::to_string),
                        organization: Self::arg_str(args, "organization").map(str::to_string),
                    })?;
                    Ok(ToolExecutionOutcome::Executed(replies::msg(
                        ar,
                        format!("Updated contact '{}'.", updated.full_name),
                        format!("تم تحديث جهة الاتصال '{}'.", updated.full_name),
                    )))
                }
            };
        }
        self.handle_manage_contacts(req, ar)
            .map(ToolExecutionOutcome::Executed)
    }

    fn resolve_contact_target(
        &self,
        req: &OsToolRequest,
        ar: bool,
        op_name: &str,
        verb_en: &str,
        verb_ar: &str,
        is_safe: bool,
    ) -> Result<Result<(ContactInfo, bool, String), AmbiguousToolPayload>, OsToolError> {
        let args = req.arguments.as_ref();
        if let Some(contact_id) = Self::arg_str(args, "contact_id") {
            let contact = self
                .communication
                .find_contact_by_id(contact_id)?
                .ok_or_else(|| {
                    OsToolError::Execution(format!("no contact matched contact_id '{contact_id}'"))
                })?;
            return Ok(Ok((contact, true, contact_id.to_string())));
        }

        let q = Self::arg_str(args, "query")
            .or_else(|| Self::arg_str(args, "given_name"))
            .ok_or_else(|| {
                OsToolError::InvalidInput(format!("query is required for {op_name}"))
            })?;
        let matches = self.communication.search_contacts(q, 10)?;
        if matches.is_empty() {
            return Err(OsToolError::Execution(format!("no contact matched '{q}'")));
        }
        if matches.len() == 1 {
            return Ok(Ok((
                matches.into_iter().next().unwrap(),
                false,
                q.to_string(),
            )));
        }

        let candidates: Vec<OsToolCandidate> = matches
            .iter()
            .take(5)
            .map(|c| {
                let mut cand_args = args.cloned().unwrap_or_else(|| json!({}));
                if let Some(obj) = cand_args.as_object_mut() {
                    obj.insert("operation".into(), json!(op_name));
                    obj.insert("contact_id".into(), json!(c.identifier));
                    obj.insert("query".into(), json!(c.full_name));
                }
                OsToolCandidate {
                    label: contact_candidate_label(c),
                    score: None,
                    arguments: Some(cand_args),
                }
            })
            .collect();
        let choice_labels: Vec<String> = candidates.iter().take(3).map(|c| c.label.clone()).collect();
        let question = if ar {
            format!(
                "تم العثور على عدة جهات اتصال مطابقة لـ '{q}'. أيّها تريد {verb_ar}: {}؟",
                choice_labels.join("، ")
            )
        } else {
            format!(
                "Multiple contacts matched '{q}'. Which one should I {verb_en}: {}?",
                choice_labels.join(", ")
            )
        };
        let summary = if ar {
            format!("تم العثور على {} جهات اتصال مطابقة لـ '{q}'.", matches.len())
        } else {
            format!("Multiple contacts ({}) matched '{q}'.", matches.len())
        };
        Ok(Err(AmbiguousToolPayload {
            summary,
            is_safe,
            rankable: false,
            candidates,
            question: Some(question),
        }))
    }

    fn resolve_delete_email_target(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<Result<(EmailSummary, String), AmbiguousToolPayload>, OsToolError> {
        let args = req.arguments.as_ref();
        if let Some(message_id) = Self::arg_str(args, "message_id") {
            let email = self
                .communication
                .find_email_by_id(message_id)?
                .ok_or_else(|| {
                    OsToolError::Execution(format!("no email matched message_id '{message_id}'"))
                })?;
            return Ok(Ok((email, message_id.to_string())));
        }

        let recipient = Self::arg_str(args, "recipient");
        let needle = Self::arg_str(args, "query")
            .or_else(|| Self::arg_str(args, "subject"))
            .or(recipient)
            .ok_or_else(|| {
                OsToolError::InvalidInput(
                    "query or subject is required to delete email".to_string(),
                )
            })?;
        let matches = self.communication.search_emails(needle, 10)?;
        if matches.is_empty() {
            return Err(OsToolError::Execution(format!(
                "no email matched '{needle}'"
            )));
        }
        if matches.len() == 1 {
            return Ok(Ok((
                matches.into_iter().next().unwrap(),
                needle.to_string(),
            )));
        }

        let candidates: Vec<OsToolCandidate> = matches
            .iter()
            .take(5)
            .map(|e| {
                let mut arg_map = serde_json::Map::new();
                arg_map.insert("operation".to_string(), json!("delete_email"));
                arg_map.insert("subject".to_string(), json!(e.subject));
                arg_map.insert("query".to_string(), json!(needle));
                if let Some(ref id) = e.message_id {
                    arg_map.insert("message_id".to_string(), json!(id));
                }
                OsToolCandidate {
                    label: email_candidate_label(e),
                    score: None,
                    arguments: Some(Value::Object(arg_map)),
                }
            })
            .collect();
        let choice_labels: Vec<String> = candidates.iter().take(3).map(|c| c.label.clone()).collect();
        let question = if ar {
            format!(
                "تم العثور على عدة رسائل بريد مطابقة لـ '{needle}'. أيّها تريد حذفه: {}؟",
                choice_labels.join("، ")
            )
        } else {
            format!(
                "Multiple emails matched '{needle}'. Which one should I delete: {}?",
                choice_labels.join(", ")
            )
        };
        let summary = if ar {
            format!(
                "تم العثور على {} رسائل بريد مطابقة لـ '{needle}'.",
                matches.len()
            )
        } else {
            format!("Multiple emails ({}) matched '{needle}'.", matches.len())
        };
        Ok(Err(AmbiguousToolPayload {
            summary,
            is_safe: false,
            rankable: false,
            candidates,
            question: Some(question),
        }))
    }
}

fn contact_candidate_label(c: &ContactInfo) -> String {
    let mut details = Vec::new();
    if let Some(phone) = c.phones.first().filter(|s| !s.trim().is_empty()) {
        details.push(phone.trim().to_string());
    }
    if let Some(email) = c.emails.first().filter(|s| !s.trim().is_empty()) {
        details.push(email.trim().to_string());
    }
    if details.is_empty() {
        if let Some(org) = c.organization.as_deref().filter(|s| !s.trim().is_empty()) {
            details.push(org.trim().to_string());
        } else {
            let short_id: String = c.identifier.chars().take(8).collect();
            details.push(format!("id:{short_id}"));
        }
    }
    format!("{} ({})", c.full_name, details.join(", "))
}

fn email_candidate_label(e: &EmailSummary) -> String {
    match e.date_received.as_deref().filter(|d| !d.trim().is_empty()) {
        Some(date) => format!("'{}' from {} ({})", e.subject, e.sender, date.trim()),
        None => format!("'{}' from {}", e.subject, e.sender),
    }
}

fn score_file_candidates(matches: &[String], query: &str) -> Vec<OsToolCandidate> {
    let q_lower = query.trim().to_lowercase();
    let mut name_counts: HashMap<String, usize> = HashMap::new();
    for p in matches {
        let fname = Path::new(p)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(p.as_str())
            .to_string();
        *name_counts.entry(fname).or_insert(0) += 1;
    }

    let mtimes: Vec<Option<u64>> = matches
        .iter()
        .map(|p| {
            std::fs::metadata(p)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
        })
        .collect();
    let min_mtime = mtimes.iter().flatten().copied().min();
    let max_mtime = mtimes.iter().flatten().copied().max();
    let total = matches.len().max(1) as f64;

    let mut scored: Vec<OsToolCandidate> = matches
        .iter()
        .enumerate()
        .map(|(idx, p)| {
            let path = Path::new(p);
            let fname = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(p.as_str());
            let stem = path
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or(fname);
            let fname_low = fname.to_lowercase();
            let stem_low = stem.to_lowercase();

            let match_score = if fname_low == q_lower || stem_low == q_lower {
                0.60
            } else if fname_low.starts_with(&q_lower) {
                0.45
            } else if fname_low.contains(&q_lower) {
                0.35
            } else {
                0.20
            };

            let recency_score = match (mtimes[idx], min_mtime, max_mtime) {
                (Some(mt), Some(lo), Some(hi)) if hi > lo => {
                    0.30 * ((mt - lo) as f64 / (hi - lo) as f64)
                }
                (Some(_), _, _) => 0.15,
                _ => 0.0,
            };

            let order_score = 0.08 * (1.0 - (idx as f64 / total));
            let score = ((match_score + recency_score + order_score).clamp(0.0, 1.0) * 1000.0)
                .round()
                / 1000.0;

            let label = if name_counts.get(fname).copied().unwrap_or(0) > 1 {
                if let Some(parent) = path
                    .parent()
                    .and_then(|par| par.file_name())
                    .and_then(|n| n.to_str())
                {
                    format!("{fname} ({parent})")
                } else {
                    p.clone()
                }
            } else {
                fname.to_string()
            };

            OsToolCandidate {
                label,
                score: Some(score),
                arguments: Some(json!({ "path": p })),
            }
        })
        .collect();

    scored.sort_by(|a, b| {
        b.score
            .unwrap_or(0.0)
            .partial_cmp(&a.score.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    scored
}

impl ToolExecutor for NativeOsToolExecutor {
    fn resolve_action_target(
        &self,
        request: &OsToolRequest,
    ) -> Result<Option<SensitiveActionTarget>, String> {
        if !request.tool_name.trim().eq_ignore_ascii_case("computer_use") {
            return Ok(None);
        }
        let op = request
            .effective_operation()
            .unwrap_or_default()
            .to_lowercase();
        let args = request.arguments.as_ref();
        match op.as_str() {
            "click" | "press" => {
                let (gx, gy, resolved_node) = self
                    .resolve_click_quartz_coords(args)
                    .map_err(|e| e.to_string())?;
                let inspected = match resolved_node {
                    Some(node) => Some(node),
                    None => self.ax_tree.hit_test_element(f64::from(gx), f64::from(gy)).ok().flatten(),
                };
                let req_label = request
                    .element_label
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("");
                let (element_label, element_role) = if let Some(node) = inspected {
                    let combined_label = if !node.label.trim().is_empty()
                        && !req_label.is_empty()
                        && !node.label.eq_ignore_ascii_case(req_label)
                    {
                        format!("{} {req_label}", node.label)
                    } else if !node.label.trim().is_empty() {
                        node.label
                    } else {
                        req_label.to_string()
                    };
                    (combined_label, node.role)
                } else {
                    (
                        req_label.to_string(),
                        request
                            .element_role
                            .clone()
                            .unwrap_or_else(|| "AXUnknown".to_string()),
                    )
                };
                Ok(Some(SensitiveActionTarget::ComputerUseClick {
                    element_label,
                    element_role,
                }))
            }
            "hotkey" | "keystroke" | "press_key" => {
                let key = request
                    .key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or_else(|| Self::arg_str(args, "key"))
                    .unwrap_or("")
                    .to_string();
                let modifiers = if !request.modifiers.is_empty() {
                    request.modifiers.clone()
                } else {
                    Self::arg_str_list(args, "modifiers")
                };
                let snapshot_focused = self
                    .last_ax_snapshot
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|s| s.focused_text_input))
                    .unwrap_or(false);
                let live_focused = self
                    .ax_tree
                    .focused_element()
                    .ok()
                    .flatten()
                    .is_some_and(|el| el.is_text_input);
                // Fail closed: any true signal marks a text input as focused.
                let text_input_focused =
                    request.text_input_focused || snapshot_focused || live_focused;
                Ok(Some(SensitiveActionTarget::ComputerUseKeystroke {
                    key,
                    modifiers,
                    text_input_focused,
                }))
            }
            "type" | "type_text" => {
                let text = request
                    .text
                    .as_deref()
                    .or_else(|| args.and_then(|a| a.get("text")).and_then(|v| v.as_str()))
                    .unwrap_or("")
                    .to_string();
                // Embedded newlines in `type` submit forms/messages just like pressing Return.
                if text.contains('\n') || text.contains('\r') {
                    let snapshot_focused = self
                        .last_ax_snapshot
                        .lock()
                        .ok()
                        .and_then(|g| g.as_ref().map(|s| s.focused_text_input))
                        .unwrap_or(false);
                    let live_focused = self
                        .ax_tree
                        .focused_element()
                        .ok()
                        .flatten()
                        .is_some_and(|el| el.is_text_input);
                    let text_input_focused =
                        request.text_input_focused || snapshot_focused || live_focused;
                    return Ok(Some(SensitiveActionTarget::ComputerUseKeystroke {
                        key: "return".to_string(),
                        modifiers: Vec::new(),
                        text_input_focused,
                    }));
                }
                Ok(Some(SensitiveActionTarget::ComputerUseTypeText { text }))
            }
            _ => Ok(None),
        }
    }

    fn prepare_sensitive_target(
        &self,
        request: &OsToolRequest,
    ) -> Result<Option<PreparedSensitiveTarget>, String> {
        let ar = request.is_arabic();
        let tool_lower = request.tool_name.trim().to_lowercase();
        let op = request.effective_operation().unwrap_or_default().to_lowercase();
        match (tool_lower.as_str(), op.as_str()) {
            ("manage_contacts", "delete_contact") => {
                match self
                    .resolve_contact_target(request, ar, "delete_contact", "delete", "حذفه", false)
                    .map_err(|e| replies::format_error(ar, e))?
                {
                    Err(ambiguous) => Ok(Some(PreparedSensitiveTarget::Ambiguous(ambiguous))),
                    Ok((contact, _, _)) => {
                        let label = contact_candidate_label(&contact);
                        let confirmation_label = if ar {
                            format!("حذف جهة الاتصال {label}")
                        } else {
                            format!("Delete contact {label}")
                        };
                        Ok(Some(PreparedSensitiveTarget::Ready { confirmation_label }))
                    }
                }
            }
            ("send_message", "delete_email") => {
                match self
                    .resolve_delete_email_target(request, ar)
                    .map_err(|e| replies::format_error(ar, e))?
                {
                    Err(ambiguous) => Ok(Some(PreparedSensitiveTarget::Ambiguous(ambiguous))),
                    Ok((email, _)) => {
                        let label = email_candidate_label(&email);
                        let confirmation_label = if ar {
                            format!("حذف رسالة البريد {label}")
                        } else {
                            format!("Delete email {label}")
                        };
                        Ok(Some(PreparedSensitiveTarget::Ready { confirmation_label }))
                    }
                }
            }
            ("manage_photos", "delete" | "delete_photos" | "delete_album" | "delete_folder") => {
                match self
                    .resolve_photo_container_target(request, ar)
                    .map_err(|e| replies::format_error(ar, e))?
                {
                    Err(ambiguous) => Ok(Some(PreparedSensitiveTarget::Ambiguous(ambiguous))),
                    Ok(container) => {
                        let confirmation_label = if ar {
                            format!("حذف {} الصور '{}'", container.kind, container.name)
                        } else {
                            format!("Delete Photos {} '{}'", container.kind, container.name)
                        };
                        Ok(Some(PreparedSensitiveTarget::Ready { confirmation_label }))
                    }
                }
            }
            _ => Ok(None),
        }
    }

    fn execute_outcome(&self, request: &OsToolRequest) -> Result<ToolExecutionOutcome, String> {
        let ar = request.is_arabic();
        let result = match request.tool_name.trim().to_lowercase().as_str() {
            "open_application" => self
                .handle_open_application(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "quit_application" => self
                .handle_quit_application(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "manage_applications" => self
                .handle_manage_applications(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "manage_window" => self
                .handle_manage_window(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "search_files" => self.handle_search_files(request, ar),
            "manage_files" => self
                .handle_manage_files(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "trash_file" => {
                if request
                    .effective_operation()
                    .as_deref()
                    .is_some_and(|op| op.eq_ignore_ascii_case("empty_trash"))
                {
                    self.files
                        .empty_trash()
                        .map(|_| ToolExecutionOutcome::Executed(replies::emptied_trash(ar)))
                } else {
                    self.handle_trash_paths(request.arguments.as_ref(), ar)
                        .map(ToolExecutionOutcome::Executed)
                }
            }
            "clipboard_action" => self
                .handle_clipboard_action(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "set_system_setting" => self
                .handle_set_system_setting(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "manage_network" => self
                .handle_manage_network(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "media_control" => self
                .handle_media_control(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "calendar_and_reminders" => self
                .handle_calendar_and_reminders(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "send_message" => self.handle_send_message_outcome(request, ar),
            "manage_contacts" => self.handle_manage_contacts_outcome(request, ar),
            "open_url" => self
                .handle_open_url(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "list_shortcuts" => self
                .handle_list_shortcuts(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "run_shortcut" => self
                .handle_run_shortcut(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "run_terminal_command" => self
                .handle_run_terminal_command(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "connect_screen_sharing" => self
                .handle_connect_screen_sharing(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "show_native_prompt" => self
                .handle_show_native_prompt(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "lookup_definition" => self
                .handle_lookup_definition(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "open_maps" => self
                .handle_open_maps(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "open_weather" => self
                .handle_open_weather(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "open_find_my" => self
                .handle_open_find_my(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "open_podcasts" => self
                .handle_open_podcasts(ar)
                .map(ToolExecutionOutcome::Executed),
            "manage_photos" => self.handle_manage_photos_outcome(request, ar),
            "open_book" => self
                .handle_open_book(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "play_audiobook" => self
                .handle_play_audiobook(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "play_podcast" => self
                .handle_play_podcast(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "control_home" => self
                .handle_control_home(request, ar)
                .map(ToolExecutionOutcome::Executed),
            "computer_use" => self.handle_computer_use_outcome(request, ar),
            other => Err(OsToolError::InvalidInput(format!(
                "tool '{other}' is not handled by native OS executor"
            ))),
        };
        result.map_err(|e| replies::format_error(ar, e))
    }

    fn execute(&self, request: &OsToolRequest) -> Result<String, String> {
        match self.execute_outcome(request)? {
            ToolExecutionOutcome::Executed(summary) => Ok(summary),
            ToolExecutionOutcome::ExecutedWithData { summary, .. } => Ok(summary),
            ToolExecutionOutcome::Ambiguous(ambiguous) => Err(ambiguous.summary),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os_tools::apps::RunningAppInfo;
    use crate::os_tools::files::FileMetadataInfo;
    use crate::os_tools::network::{ProxyInfo, SpeedTestResult};
    use crate::os_tools::utilities::{NotificationBackend, NotificationDelivery};
    use crate::os_tools::windows::WindowInfo;
    use crate::os_tools::{InputSimulatorAdapter, InputSimulatorFactory};
    use crate::safety::override_monitor::{
        generate_session_nonce, InputOverrideConfig, PhysicalInputOverrideMonitor,
    };
    use serde_json::json;
    use std::sync::Mutex;

    struct StaticSecureInput(SecureInputState);
    impl SecureInputGuard for StaticSecureInput {
        fn check(&self) -> SecureInputState {
            self.0.clone()
        }
    }

    #[derive(Default)]
    struct MockApps {
        calls: Mutex<Vec<String>>,
        frontmost_bundle_id: Option<String>,
    }

    impl AppManagerAdapter for MockApps {
        fn launch_app(&self, opts: &LaunchAppOptions) -> Result<String, OsToolError> {
            let name = opts.app_name.clone().unwrap_or_else(|| "Safari".to_string());
            self.calls.lock().unwrap().push(format!("launch:{name}"));
            Ok(name)
        }
        fn quit_app(
            &self,
            app_name: Option<&str>,
            _: Option<&str>,
            _: Option<i32>,
            force: bool,
        ) -> Result<String, OsToolError> {
            let name = app_name.unwrap_or("App").to_string();
            self.calls
                .lock()
                .unwrap()
                .push(format!("quit:{name}:force={force}"));
            Ok(name)
        }
        fn set_app_visible(&self, app_name: &str, visible: bool) -> Result<String, OsToolError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("visible:{app_name}:{visible}"));
            Ok(app_name.to_string())
        }
        fn hide_other_apps(&self, keep: Option<&str>) -> Result<usize, OsToolError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("hide_others:{keep:?}"));
            Ok(3)
        }
        fn list_running_apps(&self) -> Result<Vec<RunningAppInfo>, OsToolError> {
            Ok(vec![RunningAppInfo {
                name: "Safari".to_string(),
                bundle_id: Some("com.apple.Safari".to_string()),
                pid: 42,
                is_frontmost: true,
            }])
        }
        fn frontmost_app(&self) -> Result<Option<RunningAppInfo>, OsToolError> {
            Ok(Some(RunningAppInfo {
                name: "Xcode".to_string(),
                bundle_id: self.frontmost_bundle_id.clone(),
                pid: 99,
                is_frontmost: true,
            }))
        }
        fn list_installed_apps(&self, query: Option<&str>) -> Result<Vec<String>, OsToolError> {
            Ok(vec![query.unwrap_or("Obsidian").to_string()])
        }
        fn list_login_items(&self) -> Result<Vec<String>, OsToolError> {
            Ok(vec!["Raycast".to_string()])
        }
        fn add_login_item(&self, item_path: &str, _: bool) -> Result<String, OsToolError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("add_login:{item_path}"));
            Ok("Spotify".to_string())
        }
        fn remove_login_item(&self, name: &str) -> Result<String, OsToolError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("remove_login:{name}"));
            Ok(name.to_string())
        }
    }

    #[derive(Default)]
    struct MockWindows {
        calls: Mutex<Vec<String>>,
        deny_ax: bool,
    }

    impl WindowManagerAdapter for MockWindows {
        fn list_windows(&self, _: Option<&str>) -> Result<Vec<WindowInfo>, OsToolError> {
            Ok(vec![WindowInfo {
                window_id: 1,
                owner_name: "Safari".to_string(),
                owner_pid: 42,
                title: "Docs".to_string(),
                bounds: ScreenRect {
                    x: 0.0,
                    y: 25.0,
                    width: 720.0,
                    height: 875.0,
                },
                is_onscreen: true,
            }])
        }
        fn focus_window(&self, target: &WindowTarget) -> Result<String, OsToolError> {
            Ok(target
                .app_name
                .clone()
                .unwrap_or_else(|| "Safari".to_string()))
        }
        fn snap_window(
            &self,
            target: &WindowTarget,
            preset: SnapPreset,
        ) -> Result<String, OsToolError> {
            if self.deny_ax {
                return Err(OsToolError::PermissionDenied(
                    "Accessibility denied".to_string(),
                ));
            }
            let app = target
                .app_name
                .clone()
                .unwrap_or_else(|| "Frontmost".to_string());
            self.calls
                .lock()
                .unwrap()
                .push(format!("snap:{app}:{}", preset.label()));
            Ok(app)
        }
        fn move_resize_window(
            &self,
            target: &WindowTarget,
            _: ScreenRect,
        ) -> Result<String, OsToolError> {
            Ok(target
                .app_name
                .clone()
                .unwrap_or_else(|| "Frontmost".to_string()))
        }
        fn tile_two_up(
            &self,
            primary: &str,
            secondary: &str,
        ) -> Result<(String, String), OsToolError> {
            Ok((primary.to_string(), secondary.to_string()))
        }
        fn set_minimized(
            &self,
            target: &WindowTarget,
            min: bool,
        ) -> Result<String, OsToolError> {
            self.calls.lock().unwrap().push(format!("min:{min}"));
            Ok(target
                .app_name
                .clone()
                .unwrap_or_else(|| "Frontmost".to_string()))
        }
        fn close_window(&self, target: &WindowTarget) -> Result<String, OsToolError> {
            Ok(target
                .app_name
                .clone()
                .unwrap_or_else(|| "Frontmost".to_string()))
        }
        fn toggle_fullscreen(
            &self,
            target: &WindowTarget,
        ) -> Result<(String, bool), OsToolError> {
            Ok((
                target
                    .app_name
                    .clone()
                    .unwrap_or_else(|| "Frontmost".to_string()),
                true,
            ))
        }
        fn trigger_spaces_view(&self, view: SpacesView) -> Result<SpacesView, OsToolError> {
            Ok(view)
        }
        fn set_stage_manager(&self, enabled: bool) -> Result<bool, OsToolError> {
            Ok(enabled)
        }
    }

    #[derive(Default)]
    struct MockFiles {
        calls: Mutex<Vec<String>>,
    }

    impl FileManagerAdapter for MockFiles {
        fn search_files(
            &self,
            q: &str,
            _: Option<&str>,
            _: Option<&str>,
            _: bool,
            _: usize,
        ) -> Result<Vec<String>, OsToolError> {
            Ok(vec![format!("/Users/owner/Documents/{q}")])
        }
        fn file_metadata(&self, path: &str) -> Result<FileMetadataInfo, OsToolError> {
            Ok(FileMetadataInfo {
                path: path.to_string(),
                is_dir: false,
                size_bytes: 1024,
                modified_epoch_secs: Some(1_700_000_000),
                kind: Some("PDF".to_string()),
            })
        }
        fn open_path(&self, path: &str, _: Option<&str>) -> Result<String, OsToolError> {
            Ok(path.to_string())
        }
        fn reveal_in_finder(&self, path: &str) -> Result<String, OsToolError> {
            Ok(path.to_string())
        }
        fn create_folder(&self, _: Option<&str>, name: &str) -> Result<String, OsToolError> {
            Ok(format!("/Users/owner/Desktop/{name}"))
        }
        fn copy_path(&self, _: &str, dst: &str, _: bool) -> Result<String, OsToolError> {
            Ok(dst.to_string())
        }
        fn move_or_rename(&self, _: &str, dst: &str) -> Result<String, OsToolError> {
            Ok(dst.to_string())
        }
        fn trash_paths(&self, paths: &[String]) -> Result<Vec<String>, OsToolError> {
            self.calls.lock().unwrap().push(format!("trash:{paths:?}"));
            Ok(paths.to_vec())
        }
        fn empty_trash(&self) -> Result<String, OsToolError> {
            Ok("Trash emptied".to_string())
        }
        fn compress_paths(
            &self,
            _: &[String],
            out: &str,
            overwrite: bool,
        ) -> Result<String, OsToolError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("compress:{out}:overwrite={overwrite}"));
            Ok(out.to_string())
        }
        fn convert_image(&self, opts: &ImageConvertOptions) -> Result<String, OsToolError> {
            Ok(opts.output_path.clone())
        }
        fn convert_document(
            &self,
            _: &str,
            fmt: &str,
            _: Option<&str>,
            _: bool,
        ) -> Result<String, OsToolError> {
            Ok(format!("/tmp/doc.{fmt}"))
        }
    }

    #[derive(Default)]
    struct MockUtilities {
        clipboard: Mutex<Option<String>>,
        notifications: Mutex<Vec<NotificationRequest>>,
    }

    impl UtilityAdapter for MockUtilities {
        fn read_clipboard(&self) -> Result<Option<String>, OsToolError> {
            Ok(self.clipboard.lock().unwrap().clone())
        }
        fn write_clipboard(&self, text: &str) -> Result<(), OsToolError> {
            *self.clipboard.lock().unwrap() = Some(text.to_string());
            Ok(())
        }
        fn send_notification(
            &self,
            n: &NotificationRequest,
        ) -> Result<NotificationDelivery, OsToolError> {
            self.notifications.lock().unwrap().push(n.clone());
            Ok(NotificationDelivery {
                backend: NotificationBackend::UserNotifications(
                    "com.ultron.assistant".to_string(),
                ),
            })
        }
    }

    struct MockSim(i64, Arc<Mutex<Vec<OsAction>>>);
    impl InputSimulatorAdapter for MockSim {
        fn session_nonce(&self) -> i64 {
            self.0
        }
        fn perform(&mut self, action: &OsAction) -> Result<(), OsToolError> {
            self.1.lock().unwrap().push(action.clone());
            Ok(())
        }
    }
    struct MockFactory(Arc<Mutex<Vec<OsAction>>>);
    impl InputSimulatorFactory for MockFactory {
        fn create(&self, nonce: i64) -> Result<Box<dyn InputSimulatorAdapter>, OsToolError> {
            Ok(Box::new(MockSim(nonce, self.0.clone())))
        }
    }

    #[test]
    fn executor_handles_all_tier1_domains_localized_replies_secure_input_and_errors() {
        let apps = Arc::new(MockApps::default());
        let windows = Arc::new(MockWindows::default());
        let files = Arc::new(MockFiles::default());
        let utilities = Arc::new(MockUtilities::default());
        let sim_actions = Arc::new(Mutex::new(Vec::new()));
        let monitor = Arc::new(PhysicalInputOverrideMonitor::new(
            generate_session_nonce().unwrap(),
            1,
            InputOverrideConfig::default(),
        ));
        let os_exec = Arc::new(OsExecutor::new(
            monitor,
            Arc::new(MockFactory(sim_actions.clone())),
        ));
        let clear_guard = Arc::new(StaticSecureInput(SecureInputState::Clear));
        let exec = NativeOsToolExecutor::new(
            apps.clone(),
            windows.clone(),
            files.clone(),
            utilities.clone(),
            Some(os_exec.clone()),
            clear_guard,
        );

        // Domain 1: launch + Arabic reply
        let out = exec
            .execute(&OsToolRequest {
                request_id: "1".into(),
                tool_name: "open_application".into(),
                language: Some("ar".into()),
                arguments: Some(json!({"app_name": "Safari"})),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(out, "تم فتح Safari.");

        // Domain 1: force quit
        let out_q = exec
            .execute(&OsToolRequest {
                request_id: "2".into(),
                tool_name: "quit_application".into(),
                arguments: Some(json!({"app_name": "Chrome", "force": true})),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(out_q, "Force quit Chrome.");

        // Domain 2: snap in pure Arabic (no English arrows/labels) + keystroke combo with ModifierKey
        let out_w_ar = exec
            .execute(&OsToolRequest {
                request_id: "3".into(),
                tool_name: "manage_window".into(),
                language: Some("ar".into()),
                operation: Some("snap_left".into()),
                arguments: Some(json!({"action": "snap_left", "app_name": "Safari"})),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(out_w_ar, "تمت محاذاة نافذة Safari إلى النصف الأيسر.");
        assert!(!out_w_ar.contains("left half") && !out_w_ar.contains("->"));

        let out_fs_ar = exec
            .execute(&OsToolRequest {
                request_id: "3b".into(),
                tool_name: "manage_window".into(),
                language: Some("ar".into()),
                operation: Some("toggle_fullscreen".into()),
                arguments: Some(json!({"action": "toggle_fullscreen", "app_name": "Safari"})),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(out_fs_ar, "تم تفعيل وضع ملء الشاشة لتطبيق Safari.");

        let out_k = exec
            .execute(&OsToolRequest {
                request_id: "4".into(),
                tool_name: "manage_window".into(),
                operation: Some("send_keystroke".into()),
                key: Some("s".into()),
                modifiers: vec!["Cmd".into()],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(out_k, "Sent keystroke s.");
        assert!(matches!(
            sim_actions.lock().unwrap().as_slice(),
            [OsAction::KeyCombo {
                key: SimulatedKey::Char('s'),
                modifiers
            }] if modifiers == &vec![ModifierKey::Command]
        ));

        // Unknown modifier rejected cleanly instead of silently dropped
        assert!(exec
            .execute(&OsToolRequest {
                request_id: "4b".into(),
                tool_name: "manage_window".into(),
                operation: Some("send_keystroke".into()),
                key: Some("s".into()),
                modifiers: vec!["BogusMod".into()],
                ..Default::default()
            })
            .is_err());

        // Domain 3: search, trash, compress overwrite forwarding
        let out_s = exec
            .execute(&OsToolRequest {
                request_id: "5".into(),
                tool_name: "search_files".into(),
                arguments: Some(json!({"query": "ULTRON.md"})),
                ..Default::default()
            })
            .unwrap();
        assert!(out_s.contains("Found 1 matching files"));

        let out_t = exec
            .execute(&OsToolRequest {
                request_id: "6".into(),
                tool_name: "trash_file".into(),
                arguments: Some(json!({"path": "~/Desktop/old.txt"})),
                ..Default::default()
            })
            .unwrap();
        assert!(out_t.contains("Moved to Trash"));

        exec.execute(&OsToolRequest {
            request_id: "6b".into(),
            tool_name: "manage_files".into(),
            operation: Some("compress".into()),
            arguments: Some(json!({
                "operation": "compress",
                "source_path": "/tmp/a",
                "output_path": "/tmp/a.zip",
                "overwrite": true
            })),
            ..Default::default()
        })
        .unwrap();
        assert!(files
            .calls
            .lock()
            .unwrap()
            .contains(&"compress:/tmp/a.zip:overwrite=true".to_string()));

        // Domain 10a: clipboard write, read, notify (no backend leak)
        exec.execute(&OsToolRequest {
            request_id: "7".into(),
            tool_name: "clipboard_action".into(),
            operation: Some("write".into()),
            arguments: Some(json!({"operation": "write", "value": "192.168.1.5"})),
            ..Default::default()
        })
        .unwrap();
        let read_out = exec
            .execute(&OsToolRequest {
                request_id: "8".into(),
                tool_name: "clipboard_action".into(),
                operation: Some("read".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(read_out.contains("192.168.1.5"));

        let notify_out = exec
            .execute(&OsToolRequest {
                request_id: "9".into(),
                tool_name: "clipboard_action".into(),
                operation: Some("notify".into()),
                arguments: Some(json!({"operation": "notify", "title": "Build", "body": "Passed"})),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(notify_out, "Sent notification 'Build'.");
        assert!(!notify_out.contains("user_notifications"));

        // SecureInputGuard blocks both SecureEventInputActive and AXSecureTextField
        for state in [
            SecureInputState::SecureEventInputActive,
            SecureInputState::SecureTextFieldFocused,
        ] {
            let blocked_exec = NativeOsToolExecutor::new(
                apps.clone(),
                windows.clone(),
                files.clone(),
                utilities.clone(),
                Some(os_exec.clone()),
                Arc::new(StaticSecureInput(state)),
            );
            let err = blocked_exec
                .execute(&OsToolRequest {
                    request_id: "sec-1".into(),
                    tool_name: "manage_window".into(),
                    operation: Some("type_text".into()),
                    text: Some("secret".into()),
                    ..Default::default()
                })
                .unwrap_err();
            assert!(err.contains("permission denied"));
        }

        // Permission error localized in Arabic
        let denied_exec = NativeOsToolExecutor::new(
            apps,
            Arc::new(MockWindows {
                deny_ax: true,
                ..Default::default()
            }),
            files,
            utilities,
            None,
            Arc::new(StaticSecureInput(SecureInputState::Clear)),
        );
        let err_ar = denied_exec
            .execute(&OsToolRequest {
                request_id: "10".into(),
                tool_name: "manage_window".into(),
                language: Some("ar".into()),
                operation: Some("left_half".into()),
                ..Default::default()
            })
            .unwrap_err();
        assert!(err_ar.contains("يلزم منح الإذن المطلوب"));
    }

    #[derive(Default)]
    struct MockSystem {
        calls: Mutex<Vec<String>>,
    }
    impl SystemSettingsAdapter for MockSystem {
        fn lock_screen(&self) -> Result<super::super::FallbackOutcome<()>, OsToolError> {
            self.calls.lock().unwrap().push("lock_screen".to_string());
            Ok(super::super::FallbackOutcome::public_fallback(()))
        }
        fn display_sleep(&self) -> Result<(), OsToolError> {
            Ok(())
        }
        fn power_action(&self, action: PowerAction) -> Result<(), OsToolError> {
            self.calls.lock().unwrap().push(format!("power:{action:?}"));
            Ok(())
        }
        fn caffeinate_start(&self, duration_secs: Option<u64>) -> Result<u64, OsToolError> {
            Ok(duration_secs.unwrap_or(3600))
        }
        fn caffeinate_stop(&self) -> Result<bool, OsToolError> {
            Ok(true)
        }
        fn battery_status(&self) -> Result<String, OsToolError> {
            Ok("92% charged".to_string())
        }
        fn low_power_mode(&self, enabled: Option<bool>) -> Result<Option<bool>, OsToolError> {
            Ok(enabled.or(Some(false)))
        }
        fn set_dark_mode(&self, enabled: Option<bool>) -> Result<bool, OsToolError> {
            Ok(enabled.unwrap_or(true))
        }
        fn set_brightness(
            &self,
            level: Option<f32>,
            _delta: Option<f32>,
        ) -> Result<super::super::FallbackOutcome<Option<f32>>, OsToolError> {
            Ok(super::super::FallbackOutcome::private_api(level))
        }
        fn set_night_shift(&self, enabled: bool) -> Result<super::super::FallbackOutcome<super::super::system::ToggleOutcome>, OsToolError> {
            Ok(super::super::FallbackOutcome::public_fallback(
                super::super::system::ToggleOutcome {
                    enabled,
                    opened_settings_only: false,
                },
            ))
        }
        fn set_true_tone(&self, enabled: bool) -> Result<super::super::FallbackOutcome<super::super::system::ToggleOutcome>, OsToolError> {
            Ok(super::super::FallbackOutcome::private_api(
                super::super::system::ToggleOutcome {
                    enabled,
                    opened_settings_only: false,
                },
            ))
        }
        fn set_wallpaper(&self, path: &str) -> Result<String, OsToolError> {
            Ok(path.to_string())
        }
        fn configure_dock(
            &self,
            _autohide: Option<bool>,
            _position: Option<&str>,
            _tile_size: Option<u32>,
        ) -> Result<String, OsToolError> {
            Ok("autohide=true".to_string())
        }
        fn start_screen_saver(&self) -> Result<(), OsToolError> {
            Ok(())
        }
        fn set_focus_mode(&self, mode: Option<&str>, enabled: bool) -> Result<super::super::system::FocusOutcome, OsToolError> {
            Ok(super::super::system::FocusOutcome {
                label: mode.unwrap_or("Do Not Disturb").to_string(),
                enabled,
                opened_settings_only: false,
            })
        }
        fn open_settings_pane(&self, pane: &str) -> Result<String, OsToolError> {
            Ok(pane.to_string())
        }
        fn system_info(&self) -> Result<String, OsToolError> {
            Ok("macOS 15.4, Apple Silicon".to_string())
        }
        fn check_software_updates(&self) -> Result<String, OsToolError> {
            Ok("No updates".to_string())
        }
        fn time_machine(&self, _op: TimeMachineOp) -> Result<String, OsToolError> {
            Ok("Idle".to_string())
        }
    }

    #[derive(Default)]
    struct MockNetwork {
        calls: Mutex<Vec<String>>,
    }
    impl NetworkAdapter for MockNetwork {
        fn wifi_status(&self) -> Result<String, OsToolError> {
            Ok("Wi-Fi On: OfficeNet".to_string())
        }
        fn list_wifi(&self) -> Result<Vec<String>, OsToolError> {
            Ok(vec!["OfficeNet".to_string(), "Guest5G".to_string()])
        }
        fn toggle_wifi(&self, enabled: bool) -> Result<bool, OsToolError> {
            self.calls.lock().unwrap().push(format!("wifi:{enabled}"));
            Ok(enabled)
        }
        fn connect_wifi(&self, ssid: &str, _password: Option<&str>) -> Result<String, OsToolError> {
            Ok(ssid.to_string())
        }
        fn bluetooth_status(&self) -> Result<bool, OsToolError> {
            Ok(true)
        }
        fn toggle_bluetooth(&self, enabled: bool) -> Result<super::super::FallbackOutcome<bool>, OsToolError> {
            Ok(super::super::FallbackOutcome::public_fallback(enabled))
        }
        fn list_vpn(&self) -> Result<Vec<String>, OsToolError> {
            Ok(vec!["WorkVPN".to_string()])
        }
        fn vpn_connect(&self, service_name: &str) -> Result<String, OsToolError> {
            Ok(service_name.to_string())
        }
        fn vpn_disconnect(&self, service_name: &str) -> Result<String, OsToolError> {
            Ok(service_name.to_string())
        }
        fn ip_info(&self) -> Result<String, OsToolError> {
            Ok("en0: 192.168.1.10".to_string())
        }
        fn list_network_services(&self) -> Result<Vec<String>, OsToolError> {
            Ok(vec!["Wi-Fi".to_string()])
        }
        fn get_dns(&self, _service: &str) -> Result<Vec<String>, OsToolError> {
            Ok(vec!["1.1.1.1".to_string()])
        }
        fn set_dns(&self, service: &str, _servers: &[String]) -> Result<String, OsToolError> {
            Ok(service.to_string())
        }
        fn get_proxy(&self, service: &str) -> Result<ProxyInfo, OsToolError> {
            Ok(ProxyInfo {
                service: service.to_string(),
                enabled: true,
                server: Some("127.0.0.1".to_string()),
                port: Some("8080".to_string()),
            })
        }
        fn set_proxy(
            &self,
            service: &str,
            _enabled: bool,
            _host: Option<&str>,
            _port: Option<u16>,
        ) -> Result<String, OsToolError> {
            Ok(service.to_string())
        }
        fn get_location(&self) -> Result<String, OsToolError> {
            Ok("Automatic".to_string())
        }
        fn switch_location(&self, location: &str) -> Result<String, OsToolError> {
            Ok(location.to_string())
        }
        fn set_airdrop(&self, mode: &str) -> Result<String, OsToolError> {
            Ok(mode.to_string())
        }
        fn speed_test(&self) -> Result<SpeedTestResult, OsToolError> {
            Ok(SpeedTestResult {
                download_mbps: Some(300.0),
                upload_mbps: Some(100.0),
                responsiveness_rpm: Some(450.0),
                fallback_text: None,
            })
        }
    }

    #[derive(Default)]
    struct MockMedia;
    impl MediaAdapter for MockMedia {
        fn get_volume(&self) -> Result<super::super::media::AudioVolumeState, OsToolError> {
            Ok(super::super::media::AudioVolumeState {
                output_volume: 65,
                muted: false,
                input_volume: Some(80),
            })
        }
        fn set_volume(&self, percent: u8) -> Result<u8, OsToolError> {
            Ok(percent.min(100))
        }
        fn adjust_volume(&self, delta: i16) -> Result<u8, OsToolError> {
            Ok((65 + delta).clamp(0, 100) as u8)
        }
        fn set_mute(&self, muted: Option<bool>) -> Result<bool, OsToolError> {
            Ok(muted.unwrap_or(true))
        }
        fn set_mic_volume(&self, percent: u8) -> Result<u8, OsToolError> {
            Ok(percent.min(100))
        }
        fn list_audio_devices(&self) -> Result<Vec<super::super::media::AudioDeviceInfo>, OsToolError> {
            Ok(vec![super::super::media::AudioDeviceInfo {
                id: 1,
                name: "AirPods Pro".to_string(),
                is_output: true,
                is_input: true,
            }])
        }
        fn switch_audio_device(&self, name: &str, _is_input: bool) -> Result<String, OsToolError> {
            Ok(name.to_string())
        }
        fn media_playback(
            &self,
            _cmd: MediaPlaybackCommand,
        ) -> Result<super::super::FallbackOutcome<String>, OsToolError> {
            Ok(super::super::FallbackOutcome::public_fallback(
                "Playing track on Music".to_string(),
            ))
        }
        fn control_media_app(
            &self,
            _app: MediaApp,
            action: &str,
            _query: Option<&str>,
        ) -> Result<String, OsToolError> {
            Ok(action.to_string())
        }
        fn speak_text(&self, _text: &str, _voice: Option<&str>, _rate: Option<u32>) -> Result<(), OsToolError> {
            Ok(())
        }
        fn play_sound(&self, path: &str) -> Result<String, OsToolError> {
            Ok(path.to_string())
        }
        fn take_screenshot(
            &self,
            opts: &ScreenshotOptions,
        ) -> Result<super::super::FallbackOutcome<String>, OsToolError> {
            Ok(super::super::FallbackOutcome::public_fallback(
                opts.output_path
                    .clone()
                    .unwrap_or_else(|| "/tmp/shot.png".to_string()),
            ))
        }
        fn start_recording(&self, _kind: RecordingKind, _output_path: Option<&str>) -> Result<String, OsToolError> {
            Ok("screen".to_string())
        }
        fn stop_recording(&self) -> Result<String, OsToolError> {
            Ok("stopped".to_string())
        }
    }

    #[derive(Default)]
    struct MockCalendar {
        deny_tcc: bool,
    }
    impl CalendarNotesAdapter for MockCalendar {
        fn list_calendars(&self) -> Result<Vec<String>, OsToolError> {
            if self.deny_tcc {
                return Err(OsToolError::PermissionDenied("Calendar denied".to_string()));
            }
            Ok(vec!["Work".to_string()])
        }
        fn list_events(
            &self,
            _range: &EventQuery,
        ) -> Result<Vec<super::super::calendar::CalendarEventInfo>, OsToolError> {
            if self.deny_tcc {
                return Err(OsToolError::PermissionDenied("Calendar denied".to_string()));
            }
            Ok(vec![super::super::calendar::CalendarEventInfo {
                id: "ev-1".to_string(),
                title: "Standup".to_string(),
                calendar: "Work".to_string(),
                start_epoch: 100,
                end_epoch: 200,
                location: None,
            }])
        }
        fn create_event(
            &self,
            input: &CreateEventInput,
        ) -> Result<super::super::calendar::CalendarEventInfo, OsToolError> {
            Ok(super::super::calendar::CalendarEventInfo {
                id: "ev-2".to_string(),
                title: input.title.clone(),
                calendar: "Work".to_string(),
                start_epoch: 100,
                end_epoch: 200,
                location: None,
            })
        }
        fn delete_event(&self, title_or_id: &str, _when: Option<&str>) -> Result<String, OsToolError> {
            Ok(title_or_id.to_string())
        }
        fn list_reminders(
            &self,
            _list_name: Option<&str>,
            _include_completed: bool,
        ) -> Result<Vec<super::super::calendar::ReminderInfo>, OsToolError> {
            Ok(vec![super::super::calendar::ReminderInfo {
                id: "r-1".to_string(),
                title: "Pay rent".to_string(),
                list_name: "Personal".to_string(),
                completed: false,
                due_epoch: None,
            }])
        }
        fn create_reminder(
            &self,
            input: &CreateReminderInput,
        ) -> Result<super::super::calendar::ReminderInfo, OsToolError> {
            Ok(super::super::calendar::ReminderInfo {
                id: "r-2".to_string(),
                title: input.title.clone(),
                list_name: "Personal".to_string(),
                completed: false,
                due_epoch: None,
            })
        }
        fn complete_reminder(&self, title_or_id: &str, _list_name: Option<&str>) -> Result<String, OsToolError> {
            Ok(title_or_id.to_string())
        }
        fn delete_reminder(&self, title_or_id: &str, _list_name: Option<&str>) -> Result<String, OsToolError> {
            Ok(title_or_id.to_string())
        }
        fn open_calendar_view(&self, view: &str, _date: Option<&str>) -> Result<String, OsToolError> {
            Ok(view.to_string())
        }
        fn list_notes(
            &self,
            _folder: Option<&str>,
            _limit: usize,
        ) -> Result<Vec<super::super::calendar::NoteSummary>, OsToolError> {
            Ok(vec![super::super::calendar::NoteSummary {
                title: "Roadmap".to_string(),
                folder: "Notes".to_string(),
            }])
        }
        fn search_notes(
            &self,
            _query: &str,
            _limit: usize,
        ) -> Result<Vec<super::super::calendar::NoteSummary>, OsToolError> {
            Ok(vec![])
        }
        fn get_note(&self, title: &str, _folder: Option<&str>) -> Result<super::super::calendar::NoteContent, OsToolError> {
            Ok(super::super::calendar::NoteContent {
                title: title.to_string(),
                folder: "Notes".to_string(),
                body: "Body".to_string(),
            })
        }
        fn create_note(&self, title: &str, _body: &str, _folder: Option<&str>) -> Result<String, OsToolError> {
            Ok(title.to_string())
        }
        fn append_note(&self, title: &str, _text: &str, _folder: Option<&str>) -> Result<String, OsToolError> {
            Ok(title.to_string())
        }
        fn delete_note(&self, title: &str, _folder: Option<&str>) -> Result<String, OsToolError> {
            Ok(title.to_string())
        }
        fn set_timer_or_alarm(
            &self,
            _op: ClockOp,
            _label: Option<&str>,
            when_or_seconds: &str,
        ) -> Result<super::super::calendar::ClockOutcome, OsToolError> {
            Ok(super::super::calendar::ClockOutcome {
                target: when_or_seconds.to_string(),
                opened_clock_only: false,
            })
        }
    }

    #[derive(Default)]
    struct MockCommunication;
    impl CommunicationAdapter for MockCommunication {
        fn search_contacts(&self, _query: &str, _limit: usize) -> Result<Vec<super::super::communication::ContactInfo>, OsToolError> {
            Ok(vec![super::super::communication::ContactInfo {
                identifier: "c-1".to_string(),
                full_name: "Alice Smith".to_string(),
                phones: vec!["+15550100".to_string()],
                emails: vec!["alice@example.com".to_string()],
                organization: None,
            }])
        }
        fn create_contact(&self, input: &CreateContactInput) -> Result<super::super::communication::ContactInfo, OsToolError> {
            Ok(super::super::communication::ContactInfo {
                identifier: "c-2".to_string(),
                full_name: input.given_name.clone(),
                phones: vec![],
                emails: vec![],
                organization: None,
            })
        }
        fn delete_contact(&self, query: &str) -> Result<String, OsToolError> {
            Ok(query.to_string())
        }
        fn send_message(&self, recipient: &str, _body: &str, _service: MessageService) -> Result<String, OsToolError> {
            Ok(recipient.to_string())
        }
        fn open_chat(&self, recipient: &str, _body: Option<&str>) -> Result<String, OsToolError> {
            Ok(recipient.to_string())
        }
        fn list_unread_emails(&self, _limit: usize) -> Result<Vec<super::super::communication::EmailSummary>, OsToolError> {
            Ok(vec![super::super::communication::EmailSummary {
                message_id: Some("101".to_string()),
                sender: "alice@example.com".to_string(),
                subject: "Quarterly report".to_string(),
                date_received: Some("2026-12-18".to_string()),
            }])
        }
        fn search_emails(&self, _query: &str, _limit: usize) -> Result<Vec<super::super::communication::EmailSummary>, OsToolError> {
            Ok(vec![])
        }
        fn draft_email(&self, input: &EmailDraftInput) -> Result<String, OsToolError> {
            Ok(input.recipient.clone())
        }
        fn send_email(&self, input: &EmailDraftInput) -> Result<String, OsToolError> {
            Ok(input.recipient.clone())
        }
        fn flag_or_mark_email(&self, s: &str, _flag: Option<bool>, _read: Option<bool>) -> Result<String, OsToolError> {
            Ok(s.to_string())
        }
        fn delete_email(&self, s: &str) -> Result<String, OsToolError> {
            Ok(s.to_string())
        }
        fn place_call(&self, recipient: &str, _kind: CallKind) -> Result<String, OsToolError> {
            Ok(recipient.to_string())
        }
    }

    #[test]
    fn executor_routes_domains_4_to_8_in_en_and_ar_with_tcc_and_fallback_handling() {
        let exec = NativeOsToolExecutor::new(
            Arc::new(MockApps::default()),
            Arc::new(MockWindows::default()),
            Arc::new(MockFiles::default()),
            Arc::new(MockUtilities::default()),
            None,
            Arc::new(StaticSecureInput(SecureInputState::Clear)),
        )
        .with_system(Arc::new(MockSystem::default()))
        .with_network(Arc::new(MockNetwork::default()))
        .with_media(Arc::new(MockMedia))
        .with_calendar(Arc::new(MockCalendar::default()))
        .with_communication(Arc::new(MockCommunication));

        let sys_ar = exec
            .execute(&OsToolRequest {
                request_id: "d4".into(),
                tool_name: "set_system_setting".into(),
                language: Some("ar".into()),
                arguments: Some(json!({"setting": "night_shift", "enabled": true})),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(sys_ar, "تم تفعيل الوضع الليلي للشاشة.");

        let net_en = exec
            .execute(&OsToolRequest {
                request_id: "d5".into(),
                tool_name: "manage_network".into(),
                operation: Some("speed_test".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(net_en.contains("300.0 Mbps"));

        let media_ar = exec
            .execute(&OsToolRequest {
                request_id: "d6".into(),
                tool_name: "media_control".into(),
                language: Some("ar".into()),
                operation: Some("play_pause".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(media_ar, "تم تبديل حالة التشغيل.");

        let cal_en = exec
            .execute(&OsToolRequest {
                request_id: "d7".into(),
                tool_name: "calendar_and_reminders".into(),
                operation: Some("list_events".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(cal_en.contains("Standup"));

        let comm_ar = exec
            .execute(&OsToolRequest {
                request_id: "d8".into(),
                tool_name: "manage_contacts".into(),
                language: Some("ar".into()),
                operation: Some("search_contacts".into()),
                arguments: Some(json!({"operation": "search_contacts", "query": "Alice"})),
                ..Default::default()
            })
            .unwrap();
        assert!(comm_ar.contains("Alice Smith"));

        // get_dns / get_proxy / get_location / set_dns (pure AR) / volume_down extreme delta
        let dns_en = exec
            .execute(&OsToolRequest {
                request_id: "net-dns".into(),
                tool_name: "manage_network".into(),
                operation: Some("get_dns".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(dns_en.contains("1.1.1.1"));

        let set_dns_ar = exec
            .execute(&OsToolRequest {
                request_id: "net-sdns".into(),
                tool_name: "manage_network".into(),
                language: Some("ar".into()),
                operation: Some("set_dns".into()),
                arguments: Some(json!({"operation": "set_dns", "service": "Wi-Fi", "servers": ["1.1.1.1"]})),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(set_dns_ar, "تم تحديث خوادم أسماء النطاقات لخدمة Wi-Fi.");
        assert!(!set_dns_ar.contains("Updated DNS"));

        let proxy_en = exec
            .execute(&OsToolRequest {
                request_id: "net-proxy".into(),
                tool_name: "manage_network".into(),
                operation: Some("get_proxy".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(proxy_en.contains("127.0.0.1:8080"));

        let loc_en = exec
            .execute(&OsToolRequest {
                request_id: "net-loc".into(),
                tool_name: "manage_network".into(),
                operation: Some("get_location".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(loc_en.contains("Automatic"));

        let vol_clamp = exec
            .execute(&OsToolRequest {
                request_id: "med-delta".into(),
                tool_name: "media_control".into(),
                operation: Some("volume_down".into()),
                arguments: Some(json!({"action": "volume_down", "delta": -32768})),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(vol_clamp, "Volume set to 0%.");

        let mail_ch = exec
            .execute(&OsToolRequest {
                request_id: "mail-send".into(),
                tool_name: "send_message".into(),
                arguments: Some(json!({
                    "operation": "send",
                    "channel": "email",
                    "recipient": "bob@example.com",
                    "subject": "Hi",
                    "body": "Body",
                    "bcc": "audit@example.com"
                })),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(mail_ch, "Sent email to bob@example.com.");

        // Denied EventKit TCC surfaces clean Arabic error
        let denied_cal = exec.with_calendar(Arc::new(MockCalendar { deny_tcc: true }));
        let err = denied_cal
            .execute(&OsToolRequest {
                request_id: "d7-err".into(),
                tool_name: "calendar_and_reminders".into(),
                language: Some("ar".into()),
                operation: Some("list_events".into()),
                ..Default::default()
            })
            .unwrap_err();
        assert!(err.contains("يلزم منح الإذن المطلوب"));
    }

    #[test]
    fn secure_input_blocks_screen_capture_and_media_subcommand_routes_cleanly() {
        let build_exec = |state: SecureInputState| {
            NativeOsToolExecutor::new(
                Arc::new(MockApps::default()),
                Arc::new(MockWindows::default()),
                Arc::new(MockFiles::default()),
                Arc::new(MockUtilities::default()),
                None,
                Arc::new(StaticSecureInput(state)),
            )
            .with_system(Arc::new(MockSystem::default()))
            .with_network(Arc::new(MockNetwork::default()))
            .with_media(Arc::new(MockMedia))
            .with_calendar(Arc::new(MockCalendar::default()))
            .with_communication(Arc::new(MockCommunication))
        };

        for state in [
            SecureInputState::SecureEventInputActive,
            SecureInputState::SecureTextFieldFocused,
        ] {
            let blocked_exec = build_exec(state);
            let shot_err = blocked_exec
                .execute(&OsToolRequest {
                    request_id: "shot-blocked".into(),
                    tool_name: "media_control".into(),
                    arguments: Some(json!({"action": "screenshot"})),
                    ..Default::default()
                })
                .unwrap_err();
            assert!(
                shot_err.contains("screenshots are paused"),
                "expected screenshots pause error, got: {shot_err}"
            );

            let rec_err = blocked_exec
                .execute(&OsToolRequest {
                    request_id: "rec-blocked".into(),
                    tool_name: "media_control".into(),
                    arguments: Some(json!({"action": "record_screen"})),
                    ..Default::default()
                })
                .unwrap_err();
            assert!(
                rec_err.contains("screen recordings are paused"),
                "expected screen recordings pause error, got: {rec_err}"
            );

            let audio_ok = blocked_exec
                .execute(&OsToolRequest {
                    request_id: "rec-audio-ok".into(),
                    tool_name: "media_control".into(),
                    arguments: Some(json!({"action": "record_audio"})),
                    ..Default::default()
                })
                .unwrap();
            assert!(audio_ok.contains("Started"));
        }

        let exec = build_exec(SecureInputState::Clear);
        let playlist_res = exec
            .execute(&OsToolRequest {
                request_id: "med-sub".into(),
                tool_name: "media_control".into(),
                arguments: Some(json!({
                    "action": "music",
                    "subcommand": "play_playlist",
                    "query": "Chill"
                })),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(playlist_res, "play_playlist");

        let vol_res = exec
            .execute(&OsToolRequest {
                request_id: "med-vol".into(),
                tool_name: "media_control".into(),
                arguments: Some(json!({"action": "get_volume"})),
                ..Default::default()
            })
            .unwrap();
        assert!(vol_res.contains("65%"));

        let send_bare = exec
            .execute(&OsToolRequest {
                request_id: "msg-bare".into(),
                tool_name: "send_message".into(),
                arguments: Some(json!({"recipient": "alice", "body": "Hi"})),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(send_bare, "Sent message to alice.");

        let rel_bright = exec
            .execute(&OsToolRequest {
                request_id: "bright-rel".into(),
                tool_name: "set_system_setting".into(),
                arguments: Some(json!({"setting": "brightness", "delta": -0.2})),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(rel_bright, "Decreased display brightness.");

        let pm_exec = NativeOsToolExecutor::new(
            Arc::new(MockApps {
                frontmost_bundle_id: Some("com.1password.1password".to_string()),
                ..Default::default()
            }),
            Arc::new(MockWindows::default()),
            Arc::new(MockFiles::default()),
            Arc::new(MockUtilities::default()),
            None,
            Arc::new(StaticSecureInput(SecureInputState::Clear)),
        )
        .with_media(Arc::new(MockMedia));
        let pm_shot = pm_exec
            .execute(&OsToolRequest {
                request_id: "pm-shot".into(),
                tool_name: "media_control".into(),
                arguments: Some(json!({"action": "screenshot"})),
                ..Default::default()
            })
            .unwrap_err();
        assert!(pm_shot.contains("password manager is currently frontmost"));
        let pm_rec = pm_exec
            .execute(&OsToolRequest {
                request_id: "pm-rec".into(),
                tool_name: "media_control".into(),
                arguments: Some(json!({"action": "record_screen"})),
                ..Default::default()
            })
            .unwrap_err();
        assert!(pm_rec.contains("password manager is currently frontmost"));
        let pm_audio = pm_exec
            .execute(&OsToolRequest {
                request_id: "pm-aud".into(),
                tool_name: "media_control".into(),
                arguments: Some(json!({"action": "record_audio"})),
                ..Default::default()
            })
            .unwrap();
        assert!(pm_audio.contains("Started"));
    }

    #[test]
    fn disambiguation_for_delete_contact_delete_email_and_search_files() {
        use std::sync::Mutex;

        struct MultiComm {
            deleted_contacts: Mutex<Vec<String>>,
            deleted_emails: Mutex<Vec<String>>,
        }

        impl CommunicationAdapter for MultiComm {
            fn search_contacts(
                &self,
                query: &str,
                _limit: usize,
            ) -> Result<Vec<ContactInfo>, OsToolError> {
                if query.eq_ignore_ascii_case("Ahmed") {
                    Ok(vec![
                        ContactInfo {
                            identifier: "cid-1".to_string(),
                            full_name: "Ahmed Ali".to_string(),
                            phones: vec!["+20100111222".to_string()],
                            emails: vec![],
                            organization: None,
                        },
                        ContactInfo {
                            identifier: "cid-2".to_string(),
                            full_name: "Ahmed Hassan".to_string(),
                            phones: vec![],
                            emails: vec!["ahmed.h@example.com".to_string()],
                            organization: None,
                        },
                    ])
                } else {
                    Ok(vec![])
                }
            }
            fn find_contact_by_id(
                &self,
                contact_id: &str,
            ) -> Result<Option<ContactInfo>, OsToolError> {
                Ok(match contact_id {
                    "cid-2" => Some(ContactInfo {
                        identifier: "cid-2".to_string(),
                        full_name: "Ahmed Hassan".to_string(),
                        phones: vec![],
                        emails: vec!["ahmed.h@example.com".to_string()],
                        organization: None,
                    }),
                    _ => None,
                })
            }
            fn create_contact(&self, _input: &CreateContactInput) -> Result<ContactInfo, OsToolError> {
                unreachable!()
            }
            fn delete_contact(&self, query: &str) -> Result<String, OsToolError> {
                self.deleted_contacts.lock().unwrap().push(format!("query:{query}"));
                Ok(query.to_string())
            }
            fn delete_contact_by_id(&self, contact_id: &str) -> Result<String, OsToolError> {
                self.deleted_contacts.lock().unwrap().push(contact_id.to_string());
                Ok("Ahmed Hassan".to_string())
            }
            fn send_message(&self, r: &str, _: &str, _: MessageService) -> Result<String, OsToolError> {
                Ok(r.to_string())
            }
            fn open_chat(&self, r: &str, _: Option<&str>) -> Result<String, OsToolError> {
                Ok(r.to_string())
            }
            fn list_unread_emails(&self, _: usize) -> Result<Vec<EmailSummary>, OsToolError> {
                Ok(vec![])
            }
            fn search_emails(&self, query: &str, _limit: usize) -> Result<Vec<EmailSummary>, OsToolError> {
                if query.eq_ignore_ascii_case("Invoice") {
                    Ok(vec![
                        EmailSummary {
                            message_id: Some("9001".to_string()),
                            sender: "billing@acme.com".to_string(),
                            subject: "Q3 Invoice".to_string(),
                            date_received: Some("Dec 1, 2026".to_string()),
                        },
                        EmailSummary {
                            message_id: Some("9002".to_string()),
                            sender: "finance@globex.com".to_string(),
                            subject: "Q4 Invoice".to_string(),
                            date_received: Some("Dec 15, 2026".to_string()),
                        },
                    ])
                } else {
                    Ok(vec![])
                }
            }
            fn find_email_by_id(&self, message_id: &str) -> Result<Option<EmailSummary>, OsToolError> {
                Ok(match message_id {
                    "9002" => Some(EmailSummary {
                        message_id: Some("9002".to_string()),
                        sender: "finance@globex.com".to_string(),
                        subject: "Q4 Invoice".to_string(),
                        date_received: Some("Dec 15, 2026".to_string()),
                    }),
                    _ => None,
                })
            }
            fn draft_email(&self, input: &EmailDraftInput) -> Result<String, OsToolError> {
                Ok(input.recipient.clone())
            }
            fn send_email(&self, input: &EmailDraftInput) -> Result<String, OsToolError> {
                Ok(input.recipient.clone())
            }
            fn flag_or_mark_email(&self, s: &str, _: Option<bool>, _: Option<bool>) -> Result<String, OsToolError> {
                Ok(s.to_string())
            }
            fn delete_email(&self, s: &str) -> Result<String, OsToolError> {
                self.deleted_emails.lock().unwrap().push(format!("query:{s}"));
                Ok(s.to_string())
            }
            fn delete_email_by_id(&self, message_id: &str) -> Result<String, OsToolError> {
                self.deleted_emails.lock().unwrap().push(message_id.to_string());
                Ok("Q4 Invoice".to_string())
            }
            fn place_call(&self, r: &str, _: CallKind) -> Result<String, OsToolError> {
                Ok(r.to_string())
            }
        }

        struct MultiFiles {
            opened: Mutex<Vec<String>>,
            paths: Vec<String>,
        }
        impl FileManagerAdapter for MultiFiles {
            fn search_files(&self, _: &str, _: Option<&str>, _: Option<&str>, _: bool, _: usize) -> Result<Vec<String>, OsToolError> {
                Ok(self.paths.clone())
            }
            fn file_metadata(&self, p: &str) -> Result<FileMetadataInfo, OsToolError> {
                Ok(FileMetadataInfo { path: p.to_string(), is_dir: false, size_bytes: 10, modified_epoch_secs: None, kind: None })
            }
            fn open_path(&self, p: &str, _: Option<&str>) -> Result<String, OsToolError> {
                self.opened.lock().unwrap().push(p.to_string());
                Ok(p.to_string())
            }
            fn reveal_in_finder(&self, p: &str) -> Result<String, OsToolError> {
                Ok(p.to_string())
            }
            fn create_folder(&self, _: Option<&str>, n: &str) -> Result<String, OsToolError> { Ok(n.to_string()) }
            fn copy_path(&self, _: &str, d: &str, _: bool) -> Result<String, OsToolError> { Ok(d.to_string()) }
            fn move_or_rename(&self, _: &str, d: &str) -> Result<String, OsToolError> { Ok(d.to_string()) }
            fn trash_paths(&self, p: &[String]) -> Result<Vec<String>, OsToolError> { Ok(p.to_vec()) }
            fn empty_trash(&self) -> Result<String, OsToolError> { Ok("emptied".to_string()) }
            fn compress_paths(&self, _: &[String], o: &str, _: bool) -> Result<String, OsToolError> { Ok(o.to_string()) }
            fn convert_image(&self, o: &ImageConvertOptions) -> Result<String, OsToolError> { Ok(o.output_path.clone()) }
            fn convert_document(&self, _: &str, f: &str, _: Option<&str>, _: bool) -> Result<String, OsToolError> { Ok(f.to_string()) }
        }

        let comm = Arc::new(MultiComm {
            deleted_contacts: Mutex::new(Vec::new()),
            deleted_emails: Mutex::new(Vec::new()),
        });
        let files = Arc::new(MultiFiles {
            opened: Mutex::new(Vec::new()),
            paths: vec![
                "/Users/owner/Documents/Draft report notes.txt".to_string(),
                "/Users/owner/Documents/report.pdf".to_string(),
            ],
        });
        let exec = NativeOsToolExecutor::new(
            Arc::new(MockApps::default()),
            Arc::new(MockWindows::default()),
            files.clone(),
            Arc::new(MockUtilities::default()),
            None,
            Arc::new(StaticSecureInput(SecureInputState::Clear)),
        )
        .with_communication(comm.clone());

        // 1) delete_contact: 0 matches -> error; >1 matches -> Ambiguous (never deletes); targeted contact_id -> deletes exact ID
        assert!(exec
            .prepare_sensitive_target(&OsToolRequest {
                request_id: "c-0".into(),
                tool_name: "manage_contacts".into(),
                operation: Some("delete_contact".into()),
                arguments: Some(json!({"operation": "delete_contact", "query": "Nobody"})),
                ..Default::default()
            })
            .is_err());

        let c_ambig = exec
            .prepare_sensitive_target(&OsToolRequest {
                request_id: "c-ambig".into(),
                tool_name: "manage_contacts".into(),
                operation: Some("delete_contact".into()),
                arguments: Some(json!({"operation": "delete_contact", "query": "Ahmed"})),
                ..Default::default()
            })
            .unwrap()
            .expect("ambiguous outcome");
        match c_ambig {
            PreparedSensitiveTarget::Ambiguous(AmbiguousToolPayload {
                is_safe,
                rankable,
                candidates,
                question,
                ..
            }) => {
                assert!(!is_safe);
                assert!(!rankable);
                assert_eq!(candidates.len(), 2);
                assert!(candidates[0].label.contains("Ahmed Ali"));
                assert!(candidates[0].label.contains("+20100111222"));
                assert_eq!(
                    candidates[1].arguments.as_ref().unwrap()["contact_id"],
                    json!("cid-2")
                );
                assert!(question.unwrap().contains("Ahmed Ali"));
            }
            other => panic!("expected Ambiguous, got {other:?}"),
        }
        assert!(comm.deleted_contacts.lock().unwrap().is_empty());

        let c_target_req = OsToolRequest {
            request_id: "c-res".into(),
            tool_name: "manage_contacts".into(),
            operation: Some("delete_contact".into()),
            arguments: Some(json!({"operation": "delete_contact", "contact_id": "cid-2", "query": "Ahmed Hassan"})),
            ..Default::default()
        };
        let label = exec.prepare_sensitive_target(&c_target_req).unwrap().unwrap();
        assert!(matches!(
            label,
            PreparedSensitiveTarget::Ready { ref confirmation_label }
                if confirmation_label.contains("Ahmed Hassan")
                    && confirmation_label.contains("ahmed.h@example.com")
        ));
        let c_exec = exec.execute_outcome(&c_target_req).unwrap();
        assert!(matches!(c_exec, ToolExecutionOutcome::Executed(ref s) if s.contains("Ahmed Hassan")));
        assert_eq!(*comm.deleted_contacts.lock().unwrap(), vec!["cid-2"]);

        // 2) delete_email: 0 matches -> error; >1 matches -> Ambiguous (AR & EN); targeted message_id -> deletes exact ID
        assert!(exec
            .prepare_sensitive_target(&OsToolRequest {
                request_id: "e-0".into(),
                tool_name: "send_message".into(),
                operation: Some("delete_email".into()),
                arguments: Some(json!({"operation": "delete_email", "query": "Nonexistent"})),
                ..Default::default()
            })
            .is_err());

        let e_ambig_ar = exec
            .prepare_sensitive_target(&OsToolRequest {
                request_id: "e-ambig-ar".into(),
                tool_name: "send_message".into(),
                language: Some("ar".into()),
                operation: Some("delete_email".into()),
                arguments: Some(json!({"operation": "delete_email", "query": "Invoice"})),
                ..Default::default()
            })
            .unwrap()
            .expect("ambiguous email outcome");
        match e_ambig_ar {
            PreparedSensitiveTarget::Ambiguous(AmbiguousToolPayload {
                is_safe,
                rankable,
                candidates,
                question,
                ..
            }) => {
                assert!(!is_safe);
                assert!(!rankable);
                assert_eq!(candidates.len(), 2);
                assert!(candidates[1].label.contains("Q4 Invoice"));
                assert!(candidates[1].label.contains("finance@globex.com"));
                assert!(candidates[1].label.contains("Dec 15, 2026"));
                assert_eq!(
                    candidates[1].arguments.as_ref().unwrap()["message_id"],
                    json!("9002")
                );
                assert!(question.unwrap().contains("عدة رسائل بريد"));
            }
            other => panic!("expected Ambiguous, got {other:?}"),
        }
        assert!(comm.deleted_emails.lock().unwrap().is_empty());

        let e_target_req = OsToolRequest {
            request_id: "e-res".into(),
            tool_name: "send_message".into(),
            operation: Some("delete_email".into()),
            arguments: Some(json!({"operation": "delete_email", "message_id": "9002"})),
            ..Default::default()
        };
        let e_label = exec.prepare_sensitive_target(&e_target_req).unwrap().unwrap();
        assert!(matches!(
            e_label,
            PreparedSensitiveTarget::Ready { ref confirmation_label }
                if confirmation_label.contains("Q4 Invoice")
                    && confirmation_label.contains("finance@globex.com")
        ));
        let e_exec = exec.execute_outcome(&e_target_req).unwrap();
        assert!(matches!(e_exec, ToolExecutionOutcome::Executed(ref s) if s.contains("Q4 Invoice")));
        assert_eq!(*comm.deleted_emails.lock().unwrap(), vec!["9002"]);

        // 3) search_files: >1 matches -> Ambiguous (is_safe=true, rankable=true, scored); targeted path -> opens exact file
        let f_ambig = exec
            .execute_outcome(&OsToolRequest {
                request_id: "f-ambig".into(),
                tool_name: "search_files".into(),
                arguments: Some(json!({"query": "report", "open_after_find": true})),
                ..Default::default()
            })
            .unwrap();
        match f_ambig {
            ToolExecutionOutcome::Ambiguous(AmbiguousToolPayload {
                is_safe,
                rankable,
                candidates,
                question,
                ..
            }) => {
                assert!(is_safe);
                assert!(rankable);
                assert!(question.is_none());
                assert_eq!(candidates.len(), 2);
                assert_eq!(candidates[0].label, "report.pdf");
                assert!(candidates[0].score.unwrap() > candidates[1].score.unwrap());
                assert_eq!(
                    candidates[0].arguments.as_ref().unwrap()["path"],
                    json!("/Users/owner/Documents/report.pdf")
                );
            }
            other => panic!("expected Ambiguous, got {other:?}"),
        }
        assert!(files.opened.lock().unwrap().is_empty(), "must not blindly open matches[0]");

        let f_exec = exec
            .execute_outcome(&OsToolRequest {
                request_id: "f-res".into(),
                tool_name: "search_files".into(),
                arguments: Some(json!({
                    "query": "report",
                    "open_after_find": true,
                    "path": "/Users/owner/Documents/report.pdf"
                })),
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(f_exec, ToolExecutionOutcome::Executed(ref s) if s.contains("report.pdf")));
        assert_eq!(
            *files.opened.lock().unwrap(),
            vec!["/Users/owner/Documents/report.pdf"]
        );
    }

    #[test]
    fn open_url_validates_urls_builds_google_search_and_localizes_replies() {
        #[derive(Default)]
        struct MockUrlOpener {
            opened: Mutex<Vec<String>>,
        }
        impl UrlOpenerAdapter for MockUrlOpener {
            fn open_url(&self, url: &str) -> Result<(), OsToolError> {
                self.opened.lock().unwrap().push(url.to_string());
                Ok(())
            }
        }

        let opener = Arc::new(MockUrlOpener::default());
        let exec = NativeOsToolExecutor::new(
            Arc::new(MockApps::default()),
            Arc::new(MockWindows::default()),
            Arc::new(MockFiles::default()),
            Arc::new(MockUtilities::default()),
            None,
            Arc::new(StaticSecureInput(SecureInputState::Clear)),
        )
        .with_communication(Arc::new(MockCommunication))
        .with_url_opener(opener.clone());

        let out_https = exec
            .execute(&OsToolRequest {
                request_id: "u1".into(),
                tool_name: "open_url".into(),
                arguments: Some(json!({"url": "https://example.com/docs?v=1"})),
                ..Default::default()
            })
            .unwrap();
        assert!(out_https.contains("https://example.com/docs?v=1"));

        let out_http = exec
            .execute(&OsToolRequest {
                request_id: "u1b".into(),
                tool_name: "open_url".into(),
                arguments: Some(json!({"url": "http://localhost:3000/health"})),
                ..Default::default()
            })
            .unwrap();
        assert!(out_http.contains("http://localhost:3000/health"));

        let out_query_ar = exec
            .execute(&OsToolRequest {
                request_id: "u2".into(),
                tool_name: "open_url".into(),
                language: Some("ar".into()),
                arguments: Some(json!({"query": "weather Cairo & Giza"})),
                ..Default::default()
            })
            .unwrap();
        assert!(out_query_ar.contains("weather Cairo & Giza"));
        assert!(out_query_ar.contains("تم البحث"));

        let recorded = opener.opened.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec![
                "https://example.com/docs?v=1".to_string(),
                "http://localhost:3000/health".to_string(),
                "https://www.google.com/search?q=weather%20Cairo%20%26%20Giza".to_string(),
            ]
        );

        // Dangerous schemes, malformed hosts, control chars, or empty arguments must be rejected cleanly
        for bad_args in [
            json!({"url": "javascript:alert(1)"}),
            json!({"url": "file:///etc/passwd"}),
            json!({"url": "https://"}),
            json!({"url": "https://.example.com"}),
            json!({"url": "https://user@"}),
            json!({"url": "https://example.com/with space"}),
            json!({"url": "https://example.com/\x07"}),
            json!({"query": "bad\x00query"}),
            json!({}),
        ] {
            assert!(
                exec.execute(&OsToolRequest {
                    request_id: "bad".into(),
                    tool_name: "open_url".into(),
                    arguments: Some(bad_args.clone()),
                    ..Default::default()
                })
                .is_err(),
                "expected error for {bad_args}"
            );
        }
        assert_eq!(opener.opened.lock().unwrap().len(), 3);

        // manage_contacts 'create' alias executes create_contact cleanly
        let created_out = exec
            .execute(&OsToolRequest {
                request_id: "c-create".into(),
                tool_name: "manage_contacts".into(),
                operation: Some("create".into()),
                arguments: Some(json!({"operation": "create", "given_name": "Alice"})),
                ..Default::default()
            })
            .unwrap();
        assert!(created_out.contains("Alice"));
    }

    #[test]
    fn domains_2_3_4_8_new_operations_execute_with_localized_replies() {
        #[derive(Default)]
        struct DomainWinMock(Mutex<Vec<String>>);
        impl WindowManagerAdapter for DomainWinMock {
            fn list_windows(&self, _: Option<&str>) -> Result<Vec<WindowInfo>, OsToolError> { Ok(vec![]) }
            fn focus_window(&self, _: &WindowTarget) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn snap_window(&self, t: &WindowTarget, p: SnapPreset) -> Result<String, OsToolError> {
                let app = t.app_name.clone().unwrap_or_default();
                self.0.lock().unwrap().push(format!("snap:{app}:{}", p.label()));
                Ok(app)
            }
            fn move_resize_window(&self, _: &WindowTarget, _: ScreenRect) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn tile_two_up(&self, a: &str, b: &str) -> Result<(String, String), OsToolError> { Ok((a.into(), b.into())) }
            fn set_minimized(&self, _: &WindowTarget, _: bool) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn close_window(&self, _: &WindowTarget) -> Result<String, OsToolError> { Ok("Safari".into()) }
            fn toggle_fullscreen(&self, _: &WindowTarget) -> Result<(String, bool), OsToolError> { Ok(("Safari".into(), true)) }
            fn trigger_spaces_view(&self, v: SpacesView) -> Result<SpacesView, OsToolError> { Ok(v) }
            fn set_stage_manager(&self, e: bool) -> Result<bool, OsToolError> { Ok(e) }
            fn click_menu_bar_item(&self, app: Option<&str>, path: &[String]) -> Result<String, OsToolError> {
                let label = app.unwrap_or("Preview").to_string();
                self.0.lock().unwrap().push(format!("menu:{label}:{}", path.join(">")));
                Ok(label)
            }
        }

        #[derive(Default)]
        struct DomainFilesMock;
        impl FileManagerAdapter for DomainFilesMock {
            fn search_files(&self, _: &str, _: Option<&str>, _: Option<&str>, _: bool, _: usize) -> Result<Vec<String>, OsToolError> { Ok(vec![]) }
            fn file_metadata(&self, p: &str) -> Result<FileMetadataInfo, OsToolError> {
                Ok(FileMetadataInfo { path: p.into(), is_dir: false, size_bytes: 0, modified_epoch_secs: None, kind: None })
            }
            fn open_path(&self, p: &str, _: Option<&str>) -> Result<String, OsToolError> { Ok(p.into()) }
            fn reveal_in_finder(&self, p: &str) -> Result<String, OsToolError> { Ok(p.into()) }
            fn create_folder(&self, _: Option<&str>, n: &str) -> Result<String, OsToolError> { Ok(n.into()) }
            fn copy_path(&self, _: &str, d: &str, _: bool) -> Result<String, OsToolError> { Ok(d.into()) }
            fn move_or_rename(&self, _: &str, d: &str) -> Result<String, OsToolError> { Ok(d.into()) }
            fn trash_paths(&self, p: &[String]) -> Result<Vec<String>, OsToolError> { Ok(p.to_vec()) }
            fn empty_trash(&self) -> Result<String, OsToolError> { Ok("emptied".into()) }
            fn compress_paths(&self, _: &[String], o: &str, _: bool) -> Result<String, OsToolError> { Ok(o.into()) }
            fn convert_image(&self, o: &ImageConvertOptions) -> Result<String, OsToolError> { Ok(o.input_path.clone()) }
            fn convert_document(&self, i: &str, _: &str, _: Option<&str>, _: bool) -> Result<String, OsToolError> { Ok(i.into()) }
            fn finder_selection(&self) -> Result<Vec<String>, OsToolError> { Ok(vec!["/Users/owner/Desktop/a.txt".into()]) }
            fn list_disks(&self) -> Result<Vec<String>, OsToolError> { Ok(vec!["/dev/disk4 (external)".into()]) }
            fn mount_disk(&self, d: &str) -> Result<String, OsToolError> { Ok(d.into()) }
            fn eject_disk(&self, d: &str) -> Result<String, OsToolError> { Ok(d.into()) }
        }

        #[derive(Default)]
        struct DomainSysMock(Mutex<bool>);
        impl SystemSettingsAdapter for DomainSysMock {
            fn lock_screen(&self) -> Result<crate::os_tools::FallbackOutcome<()>, OsToolError> { Ok(crate::os_tools::FallbackOutcome::native(())) }
            fn display_sleep(&self) -> Result<(), OsToolError> { Ok(()) }
            fn power_action(&self, _: PowerAction) -> Result<(), OsToolError> { Ok(()) }
            fn caffeinate_start(&self, _: Option<u64>) -> Result<u64, OsToolError> { Ok(1) }
            fn caffeinate_stop(&self) -> Result<bool, OsToolError> { Ok(true) }
            fn battery_status(&self) -> Result<String, OsToolError> { Ok("100%".into()) }
            fn low_power_mode(&self, e: Option<bool>) -> Result<Option<bool>, OsToolError> { Ok(e) }
            fn set_dark_mode(&self, e: Option<bool>) -> Result<bool, OsToolError> { Ok(e.unwrap_or(false)) }
            fn set_brightness(&self, _: Option<f32>, _: Option<f32>) -> Result<crate::os_tools::FallbackOutcome<Option<f32>>, OsToolError> { Ok(crate::os_tools::FallbackOutcome::native(None)) }
            fn set_night_shift(&self, e: bool) -> Result<crate::os_tools::FallbackOutcome<crate::os_tools::system::ToggleOutcome>, OsToolError> { Ok(crate::os_tools::FallbackOutcome::native(crate::os_tools::system::ToggleOutcome { enabled: e, opened_settings_only: false })) }
            fn set_true_tone(&self, e: bool) -> Result<crate::os_tools::FallbackOutcome<crate::os_tools::system::ToggleOutcome>, OsToolError> { Ok(crate::os_tools::FallbackOutcome::native(crate::os_tools::system::ToggleOutcome { enabled: e, opened_settings_only: false })) }
            fn set_wallpaper(&self, p: &str) -> Result<String, OsToolError> { Ok(p.into()) }
            fn configure_dock(&self, _: Option<bool>, _: Option<&str>, _: Option<u32>) -> Result<String, OsToolError> { Ok("ok".into()) }
            fn start_screen_saver(&self) -> Result<(), OsToolError> { Ok(()) }
            fn stop_screen_saver(&self) -> Result<(), OsToolError> { *self.0.lock().unwrap() = true; Ok(()) }
            fn set_focus_mode(&self, m: Option<&str>, e: bool) -> Result<crate::os_tools::system::FocusOutcome, OsToolError> { Ok(crate::os_tools::system::FocusOutcome { label: m.unwrap_or("DND").into(), enabled: e, opened_settings_only: false }) }
            fn open_settings_pane(&self, p: &str) -> Result<String, OsToolError> { Ok(p.into()) }
            fn system_info(&self) -> Result<String, OsToolError> { Ok("mac".into()) }
            fn check_software_updates(&self) -> Result<String, OsToolError> { Ok("up to date".into()) }
            fn time_machine(&self, _: TimeMachineOp) -> Result<String, OsToolError> { Ok("ok".into()) }
        }

        struct DomainCommMock;
        impl CommunicationAdapter for DomainCommMock {
            fn search_contacts(&self, q: &str, _: usize) -> Result<Vec<ContactInfo>, OsToolError> {
                if q == "Alex" {
                    Ok(vec![
                        ContactInfo { identifier: "c-a".into(), full_name: "Alex Smith".into(), phones: vec!["+1".into()], emails: vec![], organization: None },
                        ContactInfo { identifier: "c-b".into(), full_name: "Alex Jones".into(), phones: vec!["+2".into()], emails: vec![], organization: None },
                    ])
                } else {
                    Ok(vec![])
                }
            }
            fn find_contact_by_id(&self, id: &str) -> Result<Option<ContactInfo>, OsToolError> {
                if id == "c-1" {
                    Ok(Some(ContactInfo { identifier: "c-1".into(), full_name: "Alice".into(), phones: vec![], emails: vec![], organization: None }))
                } else {
                    Ok(None)
                }
            }
            fn create_contact(&self, i: &CreateContactInput) -> Result<ContactInfo, OsToolError> {
                Ok(ContactInfo { identifier: "c-1".into(), full_name: i.given_name.clone(), phones: vec![], emails: vec![], organization: None })
            }
            fn update_contact(&self, i: &UpdateContactInput) -> Result<ContactInfo, OsToolError> {
                let id = i.contact_id.clone().unwrap_or_else(|| "c-query".into());
                Ok(ContactInfo {
                    identifier: id,
                    full_name: i.given_name.clone().unwrap_or_else(|| "Alice Updated".into()),
                    phones: i.phone.clone().into_iter().collect(),
                    emails: i.email.clone().into_iter().collect(),
                    organization: i.organization.clone(),
                })
            }
            fn delete_contact(&self, q: &str) -> Result<String, OsToolError> { Ok(q.into()) }
            fn send_message(&self, r: &str, _: &str, _: MessageService) -> Result<String, OsToolError> { Ok(r.into()) }
            fn open_chat(&self, r: &str, _: Option<&str>) -> Result<String, OsToolError> { Ok(r.into()) }
            fn list_unread_emails(&self, _: usize) -> Result<Vec<EmailSummary>, OsToolError> { Ok(vec![]) }
            fn search_emails(&self, _: &str, _: usize) -> Result<Vec<EmailSummary>, OsToolError> { Ok(vec![]) }
            fn draft_email(&self, i: &EmailDraftInput) -> Result<String, OsToolError> { Ok(i.subject.clone()) }
            fn send_email(&self, i: &EmailDraftInput) -> Result<String, OsToolError> { Ok(i.subject.clone()) }
            fn flag_or_mark_email(&self, s: &str, _: Option<bool>, _: Option<bool>) -> Result<String, OsToolError> { Ok(s.into()) }
            fn delete_email(&self, s: &str) -> Result<String, OsToolError> { Ok(s.into()) }
            fn archive_email_by_id(&self, id: &str) -> Result<String, OsToolError> { Ok(format!("Email {id}")) }
            fn move_email_by_id(&self, id: &str, dest: &str) -> Result<String, OsToolError> { Ok(format!("Email {id}->{dest}")) }
            fn place_call(&self, r: &str, _: CallKind) -> Result<String, OsToolError> { Ok(r.into()) }
        }

        let win = Arc::new(DomainWinMock::default());
        let sys = Arc::new(DomainSysMock::default());
        let exec = NativeOsToolExecutor::new(
            Arc::new(MockApps::default()),
            win.clone(),
            Arc::new(DomainFilesMock),
            Arc::new(MockUtilities::default()),
            None,
            Arc::new(StaticSecureInput(SecureInputState::Clear)),
        )
        .with_system(sys.clone())
        .with_communication(Arc::new(DomainCommMock));

        let three = exec.execute(&OsToolRequest {
            request_id: "w3".into(),
            tool_name: "manage_window".into(),
            operation: Some("three_up".into()),
            arguments: Some(json!({"operation": "three_up", "apps": ["Safari", "Terminal", "Notes"]})),
            ..Default::default()
        }).unwrap();
        assert!(three.contains("three_up") && three.contains("Safari"));
        assert_eq!(win.0.lock().unwrap().len(), 3);

        let menu = exec.execute(&OsToolRequest {
            request_id: "wm".into(),
            tool_name: "manage_window".into(),
            operation: Some("click_menu_bar_item".into()),
            arguments: Some(json!({"operation": "click_menu_bar_item", "app_name": "Preview", "menu_path": ["File", "Export"]})),
            ..Default::default()
        }).unwrap();
        assert!(menu.contains("File > Export"));

        assert!(exec.execute(&OsToolRequest {
            request_id: "fs1".into(),
            tool_name: "manage_files".into(),
            operation: Some("get_finder_selection".into()),
            ..Default::default()
        }).unwrap().contains("a.txt"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "fd1".into(),
            tool_name: "manage_files".into(),
            operation: Some("list_disks".into()),
            ..Default::default()
        }).unwrap().contains("/dev/disk4"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "fm1".into(),
            tool_name: "manage_files".into(),
            operation: Some("mount_disk".into()),
            arguments: Some(json!({"operation": "mount_disk", "disk": "disk4s1"})),
            ..Default::default()
        }).unwrap().contains("disk4s1"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "fe1".into(),
            tool_name: "manage_files".into(),
            operation: Some("eject_disk".into()),
            arguments: Some(json!({"operation": "eject_disk", "disk": "disk4s1"})),
            ..Default::default()
        }).unwrap().contains("disk4s1"));

        let ss_ar = exec.execute(&OsToolRequest {
            request_id: "ss1".into(),
            tool_name: "set_system_setting".into(),
            language: Some("ar".into()),
            operation: Some("stop_screen_saver".into()),
            ..Default::default()
        }).unwrap();
        assert!(ss_ar.contains("شاشة التوقف"));
        assert!(*sys.0.lock().unwrap());

        assert!(exec.execute(&OsToolRequest {
            request_id: "em1".into(),
            tool_name: "send_message".into(),
            operation: Some("archive_email".into()),
            arguments: Some(json!({"operation": "archive_email", "message_id": "42"})),
            ..Default::default()
        }).unwrap().contains("Email 42"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "em2".into(),
            tool_name: "send_message".into(),
            operation: Some("move_email".into()),
            arguments: Some(json!({"operation": "move_email", "message_id": "42", "destination_mailbox": "Projects"})),
            ..Default::default()
        }).unwrap().contains("Projects"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "uc1".into(),
            tool_name: "manage_contacts".into(),
            operation: Some("update_contact".into()),
            arguments: Some(json!({"operation": "update_contact", "contact_id": "c-1", "phone": "+15550199"})),
            ..Default::default()
        }).unwrap().contains("Alice Updated"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "uc-err".into(),
            tool_name: "manage_contacts".into(),
            operation: Some("update_contact".into()),
            arguments: Some(json!({"operation": "update_contact", "phone": "+15550199"})),
            ..Default::default()
        }).is_err());
        assert!(exec.execute(&OsToolRequest {
            request_id: "uc-empty-fields".into(),
            tool_name: "manage_contacts".into(),
            operation: Some("update".into()),
            arguments: Some(json!({"operation": "update", "contact_id": "c-1"})),
            ..Default::default()
        }).is_err());
        let ambig = exec.execute_outcome(&OsToolRequest {
            request_id: "uc-ambig".into(),
            tool_name: "manage_contacts".into(),
            operation: Some("update".into()),
            arguments: Some(json!({"operation": "update", "query": "Alex", "phone": "+15550199"})),
            ..Default::default()
        }).unwrap();
        assert!(matches!(ambig, ToolExecutionOutcome::Ambiguous(p) if p.is_safe && p.candidates.len() == 2 && p.candidates[0].arguments.as_ref().unwrap()["contact_id"] == "c-a"));
        let resolved = exec.execute_outcome(&OsToolRequest {
            request_id: "uc-res".into(),
            tool_name: "manage_contacts".into(),
            operation: Some("update".into()),
            arguments: Some(json!({"operation": "update", "contact_id": "c-1", "phone": "+15550199"})),
            ..Default::default()
        }).unwrap();
        assert!(matches!(resolved, ToolExecutionOutcome::Executed(msg) if msg.contains("Alice Updated")));
    }

    #[test]
    fn issue24_domains_9_10b_11_and_shortcuts_pack_execute_in_en_and_ar() {
        use crate::os_tools::browser::ActiveTabInfo;
        use crate::os_tools::calendar::ClockOutcome;
        use crate::os_tools::domain11::{DefinitionResult, PhotoItem};
        use crate::os_tools::shortcuts::RunShortcutOptions;
        use crate::os_tools::ExecutionPath;
        use crate::os_tools::FallbackOutcome;

        #[derive(Default)]
        struct MockBrowser(Mutex<Vec<String>>);
        impl BrowserAdapter for MockBrowser {
            fn open_url(&self, url: &str, browser: Option<BrowserKind>) -> Result<(), OsToolError> {
                self.0.lock().unwrap().push(format!("open:{url}:{browser:?}"));
                Ok(())
            }
            fn web_search(&self, q: &str, e: SearchEngine, b: Option<BrowserKind>) -> Result<String, OsToolError> {
                let u = e.search_url(q)?;
                self.0.lock().unwrap().push(format!("search:{u}:{b:?}"));
                Ok(u)
            }
            fn get_active_tab(&self, b: BrowserKind) -> Result<ActiveTabInfo, OsToolError> {
                Ok(ActiveTabInfo {
                    browser: b.app_name().to_string(),
                    title: "ULTRON Repo".to_string(),
                    url: "https://github.com/USE-IT-BY-AI/ULTRON".to_string(),
                })
            }
            fn extract_page_text(&self, b: BrowserKind) -> Result<String, OsToolError> {
                Ok(format!("Readable content from {}", b.app_name()))
            }
            fn add_to_reading_list(&self, url: &str, title: Option<&str>) -> Result<(), OsToolError> {
                self.0.lock().unwrap().push(format!("rl:{url}:{}", title.unwrap_or("")));
                Ok(())
            }
            fn run_javascript(&self, b: BrowserKind, js: &str) -> Result<String, OsToolError> {
                self.0.lock().unwrap().push(format!("js:{}:{js}", b.app_name()));
                Ok("scrolled".to_string())
            }
        }

        struct MockShortcuts {
            installed: Vec<String>,
            calls: Mutex<Vec<String>>,
        }
        impl ShortcutsAdapter for MockShortcuts {
            fn list_shortcuts(&self, _folder: Option<&str>) -> Result<Vec<String>, OsToolError> {
                Ok(self.installed.clone())
            }
            fn run_shortcut(&self, name: &str, opts: &RunShortcutOptions<'_>) -> Result<String, OsToolError> {
                self.calls
                    .lock()
                    .unwrap()
                    .push(format!("{name}:{}", opts.input_text.unwrap_or("")));
                Ok(format!("ok:{name}"))
            }
        }

        #[derive(Default)]
        struct MockUtil10b(Mutex<Vec<String>>);
        impl UtilityAdapter for MockUtil10b {
            fn read_clipboard(&self) -> Result<Option<String>, OsToolError> { Ok(None) }
            fn write_clipboard(&self, _: &str) -> Result<(), OsToolError> { Ok(()) }
            fn send_notification(&self, _: &NotificationRequest) -> Result<NotificationDelivery, OsToolError> {
                Ok(NotificationDelivery { backend: NotificationBackend::OsascriptUnbundledFallback })
            }
            fn run_terminal_command(&self, cmd: &str, app: Option<&str>) -> Result<String, OsToolError> {
                self.0.lock().unwrap().push(format!("term:{cmd}"));
                Ok(app.unwrap_or("Terminal").to_string())
            }
            fn connect_screen_sharing(&self, host: &str) -> Result<String, OsToolError> {
                self.0.lock().unwrap().push(format!("vnc:{host}"));
                Ok(host.to_string())
            }
            fn show_native_prompt(&self, p: &NativePromptRequest) -> Result<String, OsToolError> {
                self.0.lock().unwrap().push(format!("prompt:{:?}:{}", p.kind, p.title));
                Ok("OK".to_string())
            }
        }

        #[derive(Default)]
        struct MockDomain11(Mutex<Vec<String>>);
        impl Domain11Adapter for MockDomain11 {
            fn lookup_definition(&self, word: &str) -> Result<FallbackOutcome<DefinitionResult>, OsToolError> {
                Ok(FallbackOutcome {
                    value: DefinitionResult {
                        word: word.to_string(),
                        definition: Some("happy chance".to_string()),
                        opened_dictionary_app: false,
                    },
                    path: ExecutionPath::Native,
                    used_fallback: false,
                })
            }
            fn open_maps_search(&self, q: &str) -> Result<String, OsToolError> {
                self.0.lock().unwrap().push(format!("maps_search:{q}"));
                Ok(q.to_string())
            }
            fn open_maps_directions(&self, d: &str, s: Option<&str>, m: MapsMode) -> Result<String, OsToolError> {
                self.0.lock().unwrap().push(format!("maps_dir:{d}:{}:{:?}", s.unwrap_or(""), m));
                Ok(d.to_string())
            }
            fn open_weather(&self, op: WeatherOp, loc: Option<&str>, _: bool) -> Result<String, OsToolError> {
                Ok(format!("weather:{}:{}", op.as_str(), loc.unwrap_or("")))
            }
            fn open_find_my(&self, t: FindMyTarget) -> Result<FindMyTarget, OsToolError> { Ok(t) }
            fn open_podcasts(&self) -> Result<(), OsToolError> { Ok(()) }
            fn search_photos(&self, q: &str, _: usize) -> Result<Vec<PhotoItem>, OsToolError> {
                Ok(vec![PhotoItem { id: "p-1".into(), name: format!("Beach {q}"), filename: "IMG_1.JPG".into() }])
            }
            fn start_slideshow(&self, album: Option<&str>, q: Option<&str>) -> Result<String, OsToolError> {
                Ok(album.or(q).unwrap_or("all").to_string())
            }
            fn export_photos(&self, q: &str, dest: &str, _: bool) -> Result<String, OsToolError> {
                Ok(format!("2 items for {q} -> {dest}"))
            }
            fn list_photo_containers(&self, q: &str, _: Option<&str>) -> Result<Vec<PhotoContainer>, OsToolError> {
                if q == "Trip" {
                    Ok(vec![
                        PhotoContainer { id: "a-1".into(), name: "Trip 2024".into(), kind: "album".into() },
                        PhotoContainer { id: "a-2".into(), name: "Trip 2025".into(), kind: "album".into() },
                    ])
                } else {
                    Ok(vec![PhotoContainer { id: "a-9".into(), name: q.into(), kind: "album".into() }])
                }
            }
            fn delete_photo_container(&self, id: &str, _: &str) -> Result<String, OsToolError> {
                self.0.lock().unwrap().push(format!("del_photo:{id}"));
                Ok(format!("Album {id}"))
            }
            fn open_book(&self, t: Option<&str>, _: bool) -> Result<String, OsToolError> {
                Ok(t.unwrap_or("recent").to_string())
            }
            fn play_audiobook(&self, t: Option<&str>, _: bool) -> Result<String, OsToolError> {
                Ok(t.unwrap_or("recent").to_string())
            }
            fn play_podcast(&self, name: &str, _: bool) -> Result<String, OsToolError> {
                Ok(name.to_string())
            }
            fn control_home(&self, url: Option<&str>, target: Option<&str>, _: bool) -> Result<String, OsToolError> {
                Ok(url.or(target).unwrap_or("").to_string())
            }
        }

        type ClockCallRecord = (ClockOp, Option<String>, Option<String>, bool);
        struct MockClockCalendar(Mutex<Vec<ClockCallRecord>>);
        impl CalendarNotesAdapter for MockClockCalendar {
            fn list_calendars(&self) -> Result<Vec<String>, OsToolError> { Ok(vec![]) }
            fn list_events(&self, _: &EventQuery) -> Result<Vec<crate::os_tools::calendar::CalendarEventInfo>, OsToolError> { Ok(vec![]) }
            fn create_event(&self, _: &CreateEventInput) -> Result<crate::os_tools::calendar::CalendarEventInfo, OsToolError> { unreachable!() }
            fn delete_event(&self, _: &str, _: Option<&str>) -> Result<String, OsToolError> { unreachable!() }
            fn list_reminders(&self, _: Option<&str>, _: bool) -> Result<Vec<crate::os_tools::calendar::ReminderInfo>, OsToolError> { Ok(vec![]) }
            fn create_reminder(&self, _: &CreateReminderInput) -> Result<crate::os_tools::calendar::ReminderInfo, OsToolError> { unreachable!() }
            fn complete_reminder(&self, _: &str, _: Option<&str>) -> Result<String, OsToolError> { unreachable!() }
            fn delete_reminder(&self, _: &str, _: Option<&str>) -> Result<String, OsToolError> { unreachable!() }
            fn open_calendar_view(&self, _: &str, _: Option<&str>) -> Result<String, OsToolError> { unreachable!() }
            fn list_notes(&self, _: Option<&str>, _: usize) -> Result<Vec<crate::os_tools::calendar::NoteSummary>, OsToolError> { Ok(vec![]) }
            fn search_notes(&self, _: &str, _: usize) -> Result<Vec<crate::os_tools::calendar::NoteSummary>, OsToolError> { Ok(vec![]) }
            fn get_note(&self, _: &str, _: Option<&str>) -> Result<crate::os_tools::calendar::NoteContent, OsToolError> { unreachable!() }
            fn create_note(&self, _: &str, _: &str, _: Option<&str>) -> Result<String, OsToolError> { unreachable!() }
            fn append_note(&self, _: &str, _: &str, _: Option<&str>) -> Result<String, OsToolError> { unreachable!() }
            fn delete_note(&self, _: &str, _: Option<&str>) -> Result<String, OsToolError> { unreachable!() }
            fn set_timer_or_alarm(&self, _: ClockOp, _: Option<&str>, _: &str) -> Result<ClockOutcome, OsToolError> { unreachable!() }
            fn execute_clock_op(
                &self,
                op: ClockOp,
                label: Option<&str>,
                when_or_seconds: Option<&str>,
                ar: bool,
            ) -> Result<ClockOutcome, OsToolError> {
                self.0.lock().unwrap().push((
                    op,
                    label.map(str::to_string),
                    when_or_seconds.map(str::to_string),
                    ar,
                ));
                Ok(ClockOutcome {
                    target: when_or_seconds.or(label).unwrap_or("ok").to_string(),
                    opened_clock_only: false,
                })
            }
        }

        let browser = Arc::new(MockBrowser::default());
        let shortcuts = Arc::new(MockShortcuts {
            installed: vec!["Work space".into()],
            calls: Mutex::new(vec![]),
        });
        let util = Arc::new(MockUtil10b::default());
        let d11 = Arc::new(MockDomain11::default());
        let clock = Arc::new(MockClockCalendar(Mutex::new(vec![])));

        let exec = NativeOsToolExecutor::new(
            Arc::new(MockApps::default()),
            Arc::new(MockWindows::default()),
            Arc::new(MockFiles::default()),
            util.clone(),
            None,
            Arc::new(StaticSecureInput(SecureInputState::Clear)),
        )
        .with_browser(browser.clone())
        .with_shortcuts(shortcuts.clone())
        .with_domain11(d11.clone())
        .with_calendar(clock.clone());

        // Domain 9
        assert!(exec.execute(&OsToolRequest {
            request_id: "b1".into(),
            tool_name: "open_url".into(),
            operation: Some("get_active_tab".into()),
            arguments: Some(json!({"operation": "get_active_tab", "browser": "Arc"})),
            ..Default::default()
        }).unwrap().contains("ULTRON Repo"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "b2".into(),
            tool_name: "open_url".into(),
            operation: Some("extract_page_text".into()),
            language: Some("ar".into()),
            arguments: Some(json!({"operation": "extract_page_text", "browser": "Google Chrome"})),
            ..Default::default()
        }).unwrap().contains("نص الصفحة"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "b3".into(),
            tool_name: "open_url".into(),
            operation: Some("add_to_reading_list".into()),
            arguments: Some(json!({"operation": "add_to_reading_list", "url": "https://example.com", "title": "Ex"})),
            ..Default::default()
        }).unwrap().contains("Reading List"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "b4".into(),
            tool_name: "open_url".into(),
            operation: Some("run_javascript".into()),
            arguments: Some(json!({"operation": "run_javascript", "browser": "Safari", "js_code": "window.scrollBy(0, 400)"})),
            ..Default::default()
        }).unwrap().contains("scrolled"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "b5".into(),
            tool_name: "open_url".into(),
            operation: Some("web_search".into()),
            arguments: Some(json!({"operation": "web_search", "query": "CoreAudio", "engine": "duckduckgo"})),
            ..Default::default()
        }).unwrap().contains("CoreAudio"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "b-bad".into(),
            tool_name: "open_url".into(),
            operation: Some("get_active_tab".into()),
            arguments: Some(json!({"operation": "get_active_tab", "browser": "Unknown"})),
            ..Default::default()
        }).is_err());

        // Domain 10b
        assert!(exec.execute(&OsToolRequest {
            request_id: "u1".into(),
            tool_name: "list_shortcuts".into(),
            ..Default::default()
        }).unwrap().contains("Work space"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "u2".into(),
            tool_name: "run_shortcut".into(),
            arguments: Some(json!({"shortcut_name": "Work space"})),
            ..Default::default()
        }).unwrap().contains("ok:Work space"));
        let missing_pack = exec.execute(&OsToolRequest {
            request_id: "u2-miss".into(),
            tool_name: "run_shortcut".into(),
            language: Some("ar".into()),
            arguments: Some(json!({"shortcut_name": "ULTRON Focus"})),
            ..Default::default()
        }).unwrap_err();
        assert!(missing_pack.contains("ULTRON Shortcuts Pack") && missing_pack.contains("ULTRON Focus"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "u3".into(),
            tool_name: "run_terminal_command".into(),
            arguments: Some(json!({"command": "cargo test"})),
            ..Default::default()
        }).unwrap().contains("cargo test"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "u4".into(),
            tool_name: "connect_screen_sharing".into(),
            arguments: Some(json!({"host": "mac-mini.local"})),
            ..Default::default()
        }).unwrap().contains("mac-mini.local"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "u5".into(),
            tool_name: "show_native_prompt".into(),
            operation: Some("alert".into()),
            arguments: Some(json!({"operation": "alert", "title": "Confirm", "message": "Proceed?"})),
            ..Default::default()
        }).unwrap().contains("OK"));

        // Domain 11
        assert!(exec.execute(&OsToolRequest {
            request_id: "d1".into(),
            tool_name: "lookup_definition".into(),
            arguments: Some(json!({"word": "serendipity"})),
            ..Default::default()
        }).unwrap().contains("happy chance"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "d2".into(),
            tool_name: "open_maps".into(),
            operation: Some("directions".into()),
            arguments: Some(json!({"operation": "directions", "destination": "Cairo Airport", "mode": "driving"})),
            ..Default::default()
        }).unwrap().contains("Cairo Airport"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "d3".into(),
            tool_name: "open_weather".into(),
            operation: Some("current".into()),
            arguments: Some(json!({"operation": "current", "location": "Cairo"})),
            ..Default::default()
        }).unwrap().contains("weather:current:Cairo"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "d4".into(),
            tool_name: "open_find_my".into(),
            arguments: Some(json!({"target": "devices"})),
            ..Default::default()
        }).unwrap().contains("devices"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "d5".into(),
            tool_name: "open_podcasts".into(),
            ..Default::default()
        }).unwrap().contains("Podcasts"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "d6".into(),
            tool_name: "manage_photos".into(),
            operation: Some("search_photos".into()),
            arguments: Some(json!({"operation": "search_photos", "query": "sunset"})),
            ..Default::default()
        }).unwrap().contains("Beach sunset"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "d7".into(),
            tool_name: "manage_photos".into(),
            operation: Some("start_slideshow".into()),
            arguments: Some(json!({"operation": "start_slideshow", "album_name": "Favorites"})),
            ..Default::default()
        }).unwrap().contains("Favorites"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "d8".into(),
            tool_name: "manage_photos".into(),
            operation: Some("export_photos".into()),
            arguments: Some(json!({"operation": "export_photos", "query": "sunset", "dest_dir": "~/Desktop"})),
            ..Default::default()
        }).unwrap().contains("Exported photos"));
        // Photos delete: ambiguous returns PreparedSensitiveTarget::Ambiguous (is_safe=false)
        let ambig_prep = exec.prepare_sensitive_target(&OsToolRequest {
            request_id: "d9-ambig".into(),
            tool_name: "manage_photos".into(),
            operation: Some("delete_photos".into()),
            arguments: Some(json!({"operation": "delete_photos", "album_name": "Trip"})),
            ..Default::default()
        }).unwrap();
        assert!(matches!(ambig_prep, Some(PreparedSensitiveTarget::Ambiguous(p)) if !p.is_safe && p.candidates.len() == 2));
        let single_del = exec.execute_outcome(&OsToolRequest {
            request_id: "d9-single".into(),
            tool_name: "manage_photos".into(),
            operation: Some("delete_photos".into()),
            arguments: Some(json!({"operation": "delete_photos", "target_id": "a-9", "target_type": "album", "album_name": "Old"})),
            ..Default::default()
        }).unwrap();
        assert!(matches!(single_del, ToolExecutionOutcome::Executed(msg) if msg.contains("Deleted Photos album")));
        assert!(exec.execute(&OsToolRequest {
            request_id: "d10".into(),
            tool_name: "open_book".into(),
            arguments: Some(json!({"book_title": "Dune"})),
            ..Default::default()
        }).unwrap().contains("Dune"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "d11".into(),
            tool_name: "play_audiobook".into(),
            arguments: Some(json!({"book_title": "Dune"})),
            ..Default::default()
        }).unwrap().contains("Dune"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "d12".into(),
            tool_name: "play_podcast".into(),
            arguments: Some(json!({"podcast_name": "Acquired"})),
            ..Default::default()
        }).unwrap().contains("Acquired"));
        assert!(exec.execute(&OsToolRequest {
            request_id: "d13".into(),
            tool_name: "control_home".into(),
            language: Some("ar".into()),
            arguments: Some(json!({"home_url": "home://scene/night"})),
            ..Default::default()
        }).unwrap().contains("المنزل"));

        // Domain 7 Clock completion (all remaining Timer/Alarm/Stopwatch operations)
        for op in [
            "pause_timer",
            "resume_timer",
            "cancel_timer",
            "update_alarm",
            "delete_alarm",
            "snooze_alarm",
            "dismiss_alarm",
            "start_stopwatch",
            "stop_stopwatch",
            "lap_stopwatch",
            "reset_stopwatch",
        ] {
            exec.execute(&OsToolRequest {
                request_id: format!("clk-{op}"),
                tool_name: "calendar_and_reminders".into(),
                operation: Some(op.into()),
                arguments: Some(json!({"operation": op, "title": "7am"})),
                ..Default::default()
            })
            .unwrap_or_else(|e| panic!("clock op {op} failed: {e}"));
        }
        assert_eq!(clock.0.lock().unwrap().len(), 11);

        // Missing-shortcut EN/AR recovery across Tier 3 live adapters using fake shortcuts
        let missing_cal = MacOsCalendarNotesAdapter::new(shortcuts.clone());
        let cal_err_ar = missing_cal
            .execute_clock_op(ClockOp::PauseTimer, None, None, true)
            .unwrap_err()
            .to_string();
        assert!(cal_err_ar.contains("ULTRON Timer") && cal_err_ar.contains("ULTRON Shortcuts Pack"));

        let missing_media = MacOsMediaAdapter::default().with_shortcuts(shortcuts.clone());
        let vm_err_en = missing_media
            .start_recording_localized(RecordingKind::VoiceMemo, Some("Note"), false)
            .unwrap_err()
            .to_string();
        assert!(vm_err_en.contains("ULTRON Voice Memo") && vm_err_en.contains("ULTRON Shortcuts Pack"));

        let missing_sys = MacOsSystemSettingsAdapter::default().with_shortcuts(shortcuts);
        let focus_err_ar = missing_sys
            .set_focus_mode_localized(Some("Work"), true, true)
            .unwrap_err()
            .to_string();
        assert!(focus_err_ar.contains("ULTRON Focus") && focus_err_ar.contains("ULTRON Shortcuts Pack"));
    }

    #[test]
    fn issue25_computer_use_ax_grounding_privacy_gating_and_override_execution() {
        use crate::os_tools::ax_tree::{
            AxElementNode, AxTreeAdapter, AxTreeSnapshot, ScreenCaptureFrame, ScreenCaptureMetadata,
        };
        use crate::safety::classify_action_risk;
        use crate::safety::ActionRisk;
        use crate::safety::CategoryLock;

        struct FakeAxTree {
            snapshot: AxTreeSnapshot,
            frame: Result<ScreenCaptureFrame, OsToolError>,
            hit: Option<AxElementNode>,
            focused: Option<AxElementNode>,
        }
        impl AxTreeAdapter for FakeAxTree {
            fn extract_frontmost_ax_tree(&self, _: usize, _: usize) -> Result<AxTreeSnapshot, OsToolError> {
                Ok(self.snapshot.clone())
            }
            fn hit_test_element(&self, _: f64, _: f64) -> Result<Option<AxElementNode>, OsToolError> {
                Ok(self.hit.clone())
            }
            fn focused_element(&self) -> Result<Option<AxElementNode>, OsToolError> {
                Ok(self.focused.clone())
            }
            fn capture_screen_for_computer_use(&self, _: bool) -> Result<ScreenCaptureFrame, OsToolError> {
                self.frame.clone()
            }
        }

        let log = Arc::new(Mutex::new(Vec::<(i64, OsAction)>::new()));
        struct RecSim(i64, Arc<Mutex<Vec<(i64, OsAction)>>>);
        impl InputSimulatorAdapter for RecSim {
            fn session_nonce(&self) -> i64 {
                self.0
            }
            fn perform(&mut self, action: &OsAction) -> Result<(), OsToolError> {
                self.1.lock().unwrap().push((self.0, action.clone()));
                Ok(())
            }
        }
        struct RecFactory(Arc<Mutex<Vec<(i64, OsAction)>>>);
        impl InputSimulatorFactory for RecFactory {
            fn create(&self, nonce: i64) -> Result<Box<dyn InputSimulatorAdapter>, OsToolError> {
                Ok(Box::new(RecSim(nonce, self.0.clone())))
            }
        }

        let nonce = generate_session_nonce().unwrap();
        let monitor = Arc::new(PhysicalInputOverrideMonitor::new(
            nonce,
            1234,
            InputOverrideConfig::default(),
        ));
        let os_exec = Arc::new(OsExecutor::new(monitor, Arc::new(RecFactory(log.clone()))));

        let send_btn = AxElementNode {
            element_id: "e1".into(),
            role: "AXButton".into(),
            subrole: None,
            title: Some("إرسال".into()),
            description: None,
            label: "إرسال".into(),
            value: None,
            enabled: true,
            focused: false,
            is_text_input: false,
            is_secure: false,
            bounds: ScreenRect {
                x: 300.0,
                y: 400.0,
                width: 100.0,
                height: 40.0,
            },
            depth: 2,
        };
        let text_input = AxElementNode {
            element_id: "e2".into(),
            role: "AXTextField".into(),
            subrole: None,
            title: Some("Message".into()),
            description: None,
            label: "Message".into(),
            value: None,
            enabled: true,
            focused: true,
            is_text_input: true,
            is_secure: false,
            bounds: ScreenRect {
                x: 50.0,
                y: 400.0,
                width: 220.0,
                height: 30.0,
            },
            depth: 2,
        };
        let fake_ax = Arc::new(FakeAxTree {
            snapshot: AxTreeSnapshot {
                snapshot_id: 1,
                app_name: Some("Mail".into()),
                bundle_id: Some("com.apple.mail".into()),
                pid: Some(77),
                focused_element_id: Some("e2".into()),
                focused_text_input: true,
                truncated: false,
                elements: vec![send_btn.clone(), text_input.clone()],
            },
            frame: Ok(ScreenCaptureFrame {
                png_base64: "iVBORw0KGgo=".into(),
                mime_type: "image/png".into(),
                metadata: ScreenCaptureMetadata {
                    display_id: 2,
                    display_origin_x: -1440.0,
                    display_origin_y: 0.0,
                    logical_width: 1440.0,
                    logical_height: 900.0,
                    pixel_width: 2880,
                    pixel_height: 1800,
                    backing_scale_factor: 2.0,
                    frontmost_bundle_id: Some("com.apple.mail".into()),
                },
            }),
            hit: Some(AxElementNode {
                label: "Pay Now".into(),
                ..send_btn
            }),
            focused: Some(text_input),
        });

        let exec = NativeOsToolExecutor::new(
            Arc::new(MockApps::default()),
            Arc::new(MockWindows::default()),
            Arc::new(MockFiles::default()),
            Arc::new(MockUtilities::default()),
            Some(os_exec),
            Arc::new(StaticSecureInput(SecureInputState::Clear)),
        )
        .with_ax_tree(fake_ax);

        // 1) Capture AX tree + screen metadata via ExecutedWithData
        let ax_out = exec
            .execute_outcome(&OsToolRequest {
                request_id: "cu-ax".into(),
                tool_name: "computer_use".into(),
                operation: Some("get_ax_tree".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(ax_out, ToolExecutionOutcome::ExecutedWithData { ref summary, .. } if summary.contains("2 elements")));

        let cap_out = exec
            .execute_outcome(&OsToolRequest {
                request_id: "cu-cap".into(),
                tool_name: "computer_use".into(),
                operation: Some("capture_screen".into()),
                ..Default::default()
            })
            .unwrap();
        match cap_out {
            ToolExecutionOutcome::ExecutedWithData { summary, data } => {
                assert!(!summary.contains("iVBORw0KGgo="));
                assert_eq!(data["png_base64"], "iVBORw0KGgo=");
            }
            other => panic!("expected ExecutedWithData, got {other:?}"),
        }

        // 2) Spoofed empty element_label on element_id click resolves REAL Arabic label from AX tree
        let target_click = exec
            .resolve_action_target(&OsToolRequest {
                request_id: "cu-click-spoof".into(),
                tool_name: "computer_use".into(),
                operation: Some("click".into()),
                element_label: None,
                arguments: Some(json!({"operation": "click", "element_id": "e1", "x": 10, "y": 10})),
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        assert!(matches!(
            classify_action_risk(&target_click),
            ActionRisk::Sensitive {
                category: CategoryLock::MessagingAndEmail,
                ..
            }
        ));

        // 3) Spoofed text_input_focused: false on Return still detects focused text input via AX
        let target_return = exec
            .resolve_action_target(&OsToolRequest {
                request_id: "cu-ret".into(),
                tool_name: "computer_use".into(),
                operation: Some("hotkey".into()),
                key: Some("return".into()),
                text_input_focused: false,
                arguments: Some(json!({"operation": "hotkey", "key": "return"})),
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        assert!(matches!(
            classify_action_risk(&target_return),
            ActionRisk::Sensitive {
                category: CategoryLock::MessagingAndEmail,
                ..
            }
        ));

        // 4) element_id wins over raw (x, y) and lands at 1:1 Quartz center (350, 420)
        exec.execute_outcome(&OsToolRequest {
            request_id: "cu-click-id".into(),
            tool_name: "computer_use".into(),
            operation: Some("click".into()),
            arguments: Some(json!({"operation": "click", "element_id": "e1", "x": 999, "y": 999})),
            ..Default::default()
        })
        .unwrap();

        // 5) Fallback screenshot_px uses Retina 2x + negative display origin (-1440, 0)
        let fallback_target = exec
            .resolve_action_target(&OsToolRequest {
                request_id: "cu-fb-target".into(),
                tool_name: "computer_use".into(),
                operation: Some("click".into()),
                arguments: Some(json!({"operation": "click", "x": 600, "y": 400, "coordinate_space": "screenshot_px"})),
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        assert!(matches!(
            classify_action_risk(&fallback_target),
            ActionRisk::Sensitive {
                category: CategoryLock::ComputerUseSensitive,
                ..
            }
        ));
        exec.execute_outcome(&OsToolRequest {
            request_id: "cu-click-fb".into(),
            tool_name: "computer_use".into(),
            operation: Some("click".into()),
            arguments: Some(json!({"operation": "click", "x": 600, "y": 400, "coordinate_space": "screenshot_px"})),
            ..Default::default()
        })
        .unwrap();

        // 6) Embedded newline in `type` escalates to Return-key gate when a text input is focused
        let newline_target = exec
            .resolve_action_target(&OsToolRequest {
                request_id: "cu-type-nl".into(),
                tool_name: "computer_use".into(),
                operation: Some("type".into()),
                text: Some("hello\n".into()),
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        assert!(matches!(
            classify_action_risk(&newline_target),
            ActionRisk::Sensitive {
                category: CategoryLock::MessagingAndEmail,
                ..
            }
        ));

        // 7) -3801 Screen Recording re-authorization surfaces cleanly through executor seam
        struct ReauthAx;
        impl AxTreeAdapter for ReauthAx {
            fn extract_frontmost_ax_tree(&self, _: usize, _: usize) -> Result<AxTreeSnapshot, OsToolError> {
                unreachable!()
            }
            fn hit_test_element(&self, _: f64, _: f64) -> Result<Option<AxElementNode>, OsToolError> {
                Ok(None)
            }
            fn focused_element(&self) -> Result<Option<AxElementNode>, OsToolError> {
                Ok(None)
            }
            fn capture_screen_for_computer_use(&self, ar: bool) -> Result<ScreenCaptureFrame, OsToolError> {
                Err(OsToolError::PermissionDenied(
                    crate::os_tools::ax_tree::screen_recording_reauth_message(ar),
                ))
            }
        }
        let reauth_exec = NativeOsToolExecutor::new(
            Arc::new(MockApps::default()),
            Arc::new(MockWindows::default()),
            Arc::new(MockFiles::default()),
            Arc::new(MockUtilities::default()),
            None,
            Arc::new(StaticSecureInput(SecureInputState::Clear)),
        )
        .with_ax_tree(Arc::new(ReauthAx));
        let reauth_err = reauth_exec
            .execute_outcome(&OsToolRequest {
                request_id: "cu-3801".into(),
                tool_name: "computer_use".into(),
                operation: Some("capture_screen".into()),
                language: Some("ar".into()),
                ..Default::default()
            })
            .unwrap_err();
        assert!(reauth_err.contains("-3801") && reauth_err.contains("تسجيل الشاشة"));

        let events = log.lock().unwrap();
        assert_eq!(events[0], (nonce, OsAction::MoveMouseAbs { x: 350, y: 420 }));
        assert_eq!(events[1], (nonce, OsAction::Click(MouseButton::Left)));
        assert_eq!(events[2], (nonce, OsAction::MoveMouseAbs { x: -1140, y: 200 }));
        assert_eq!(events[3], (nonce, OsAction::Click(MouseButton::Left)));
    }
}
