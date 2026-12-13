use super::apps::{AppManagerAdapter, LaunchAppOptions, MacOsAppManager};
use super::files::{FileManagerAdapter, ImageConvertOptions, MacOsFileManager};
use super::utilities::{MacOsUtilityAdapter, NotificationRequest, UtilityAdapter};
use super::windows::{
    MacOsWindowManager, ScreenRect, SnapPreset, SpacesView, WindowManagerAdapter,
};
use super::{OsAction, OsExecutor, OsToolError, SimulatedKey};
use crate::host::ToolExecutor;
use crate::ipc::OsToolRequest;
use serde_json::Value;
use std::sync::Arc;

pub struct Tier1ToolExecutor {
    apps: Arc<dyn AppManagerAdapter>,
    windows: Arc<dyn WindowManagerAdapter>,
    files: Arc<dyn FileManagerAdapter>,
    utilities: Arc<dyn UtilityAdapter>,
    os_executor: Option<Arc<OsExecutor>>,
}

impl Tier1ToolExecutor {
    pub fn new(
        apps: Arc<dyn AppManagerAdapter>,
        windows: Arc<dyn WindowManagerAdapter>,
        files: Arc<dyn FileManagerAdapter>,
        utilities: Arc<dyn UtilityAdapter>,
        os_executor: Option<Arc<OsExecutor>>,
    ) -> Self {
        Self {
            apps,
            windows,
            files,
            utilities,
            os_executor,
        }
    }

    pub fn macos(os_executor: Option<Arc<OsExecutor>>) -> Self {
        Self::new(
            Arc::new(MacOsAppManager),
            Arc::new(MacOsWindowManager),
            Arc::new(MacOsFileManager),
            Arc::new(MacOsUtilityAdapter),
            os_executor,
        )
    }

    fn is_arabic(req: &OsToolRequest) -> bool {
        req.language
            .as_deref()
            .map(str::trim)
            .is_some_and(|l| l.eq_ignore_ascii_case("ar"))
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

    fn effective_op(req: &OsToolRequest) -> String {
        req.operation
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| Self::arg_str(req.arguments.as_ref(), "operation"))
            .or_else(|| Self::arg_str(req.arguments.as_ref(), "action"))
            .unwrap_or("")
            .to_lowercase()
    }

    fn msg(ar: bool, en: String, ar_text: String) -> String {
        if ar {
            ar_text
        } else {
            en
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
        Ok(Self::msg(
            ar,
            format!("Opened {launched}."),
            format!("تم فتح {launched}."),
        ))
    }

    fn handle_quit_application(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = Self::effective_op(req);
        let force = Self::arg_bool(args, "force").unwrap_or(false) || op.contains("force");
        let app_name = Self::arg_str(args, "app_name");
        let bundle_id = Self::arg_str(args, "bundle_id");
        let pid = Self::arg_i32(args, "pid");
        let quit_target = self.apps.quit_app(app_name, bundle_id, pid, force)?;
        Ok(if force {
            Self::msg(
                ar,
                format!("Force quit {quit_target}."),
                format!("تم الإنهاء الإجباري لتطبيق {quit_target}."),
            )
        } else {
            Self::msg(
                ar,
                format!("Quit {quit_target}."),
                format!("تم إغلاق {quit_target}."),
            )
        })
    }

    fn handle_manage_applications(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = Self::effective_op(req);
        match op.as_str() {
            "list_running" => {
                let running = self.apps.list_running_apps()?;
                if running.is_empty() {
                    return Ok(Self::msg(
                        ar,
                        "No regular applications are running.".to_string(),
                        "لا توجد تطبيقات مفتوحة حاليًا.".to_string(),
                    ));
                }
                let names: Vec<String> = running.into_iter().map(|a| a.name).collect();
                let joined = names.join(", ");
                Ok(Self::msg(
                    ar,
                    format!("Running apps: {joined}."),
                    format!("التطبيقات المفتوحة: {joined}."),
                ))
            }
            "frontmost" => match self.apps.frontmost_app()? {
                Some(app) => Ok(Self::msg(
                    ar,
                    format!("Frontmost app is {}.", app.name),
                    format!("التطبيق النشط حاليًا هو {}.", app.name),
                )),
                None => Ok(Self::msg(
                    ar,
                    "No frontmost application found.".to_string(),
                    "لم يتم العثور على تطبيق نشط.".to_string(),
                )),
            },
            "list_installed" => {
                let query = Self::arg_str(args, "query").or_else(|| Self::arg_str(args, "app_name"));
                let apps = self.apps.list_installed_apps(query)?;
                if apps.is_empty() {
                    return Ok(Self::msg(
                        ar,
                        "No matching installed applications found.".to_string(),
                        "لم يتم العثور على تطبيقات مثبتة مطابقة.".to_string(),
                    ));
                }
                let preview: Vec<String> = apps.iter().take(15).cloned().collect();
                let joined = preview.join(", ");
                Ok(Self::msg(
                    ar,
                    format!("Found {} installed apps: {joined}.", apps.len()),
                    format!("تم العثور على {} تطبيقات مثبتة: {joined}.", apps.len()),
                ))
            }
            "hide" | "unhide" => {
                let app_name = Self::arg_str(args, "app_name").ok_or_else(|| {
                    OsToolError::InvalidInput("app_name is required to hide/unhide".to_string())
                })?;
                let visible = op == "unhide";
                let resolved = self.apps.set_app_visible(app_name, visible)?;
                Ok(if visible {
                    Self::msg(ar, format!("Showed {resolved}."), format!("تم إظهار {resolved}."))
                } else {
                    Self::msg(ar, format!("Hid {resolved}."), format!("تم إخفاء {resolved}."))
                })
            }
            "hide_others" => {
                let keep = Self::arg_str(args, "keep_app_name")
                    .or_else(|| Self::arg_str(args, "app_name"));
                let count = self.apps.hide_other_apps(keep)?;
                Ok(Self::msg(
                    ar,
                    format!("Hid {count} other applications."),
                    format!("تم إخفاء {count} تطبيقات أخرى."),
                ))
            }
            "list_login_items" => {
                let items = self.apps.list_login_items()?;
                if items.is_empty() {
                    return Ok(Self::msg(
                        ar,
                        "No login items configured.".to_string(),
                        "لا توجد عناصر بدء تشغيل.".to_string(),
                    ));
                }
                let joined = items.join(", ");
                Ok(Self::msg(
                    ar,
                    format!("Login items: {joined}."),
                    format!("عناصر بدء التشغيل: {joined}."),
                ))
            }
            "add_login_item" => {
                let path = Self::arg_str(args, "item_path")
                    .or_else(|| Self::arg_str(args, "path"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("item_path is required to add login item".to_string())
                    })?;
                let hidden = Self::arg_bool(args, "hidden").unwrap_or(false);
                let added = self.apps.add_login_item(path, hidden)?;
                Ok(Self::msg(
                    ar,
                    format!("Added login item {added}."),
                    format!("تمت إضافة {added} إلى عناصر بدء التشغيل."),
                ))
            }
            "remove_login_item" => {
                let name = Self::arg_str(args, "app_name")
                    .or_else(|| Self::arg_str(args, "item_path"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("app_name is required to remove login item".to_string())
                    })?;
                let removed = self.apps.remove_login_item(name)?;
                Ok(Self::msg(
                    ar,
                    format!("Removed login item {removed}."),
                    format!("تمت إزالة {removed} من عناصر بدء التشغيل."),
                ))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported manage_applications operation '{other}'"
            ))),
        }
    }

    #[cfg(target_os = "macos")]
    fn is_secure_event_input_enabled() -> bool {
        extern "C" {
            fn IsSecureEventInputEnabled() -> u8;
        }
        unsafe { IsSecureEventInputEnabled() != 0 }
    }

    #[cfg(not(target_os = "macos"))]
    fn is_secure_event_input_enabled() -> bool {
        false
    }

    fn execute_keystroke_via_os_executor(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<String, OsToolError> {
        if Self::is_secure_event_input_enabled() {
            return Err(OsToolError::PermissionDenied(Self::msg(
                ar,
                "Secure Event Input is currently active (such as a password field or Terminal Secure Keyboard Entry); synthetic keystrokes are blocked.".to_string(),
                "إدخال الأحداث الآمن نشط حاليًا؛ تم حظر إرسال ضغطات المفاتيح مؤقتًا.".to_string(),
            )));
        }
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
            return Ok(Self::msg(
                ar,
                "Typed requested text.".to_string(),
                "تمت كتابة النص المطلوب.".to_string(),
            ));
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
            "return" | "enter" => SimulatedKey::Return,
            "escape" | "esc" => SimulatedKey::Escape,
            "tab" => SimulatedKey::Tab,
            "space" => SimulatedKey::Space,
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
        let modifiers = if !req.modifiers.is_empty() {
            req.modifiers.clone()
        } else {
            Self::arg_str_list(args, "modifiers")
        };
        let action = if modifiers.is_empty() {
            OsAction::KeyPress(mapped)
        } else {
            OsAction::KeyCombo {
                key: mapped,
                modifiers,
            }
        };
        executor.execute_sequence(vec![action])?;
        Ok(Self::msg(
            ar,
            format!("Sent keystroke {key_str}."),
            format!("تم إرسال ضغطة المفتاح {key_str}."),
        ))
    }

    fn handle_manage_window(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = Self::effective_op(req);
        let app_name = Self::arg_str(args, "app_name");
        let window_title = Self::arg_str(args, "window_title");

        if matches!(
            op.as_str(),
            "send_keystroke" | "type_text" | "keystroke" | "shortcut"
        ) || req.key.is_some()
            || req.text.is_some()
            || Self::arg_str(args, "key").is_some()
            || Self::arg_str(args, "text").is_some()
        {
            return self.execute_keystroke_via_os_executor(req, ar);
        }

        if let Some(preset) = SnapPreset::parse(&op) {
            let res = self.windows.snap_window(app_name, window_title, preset)?;
            return Ok(Self::msg(
                ar,
                format!("Snapped window: {res}."),
                format!("تم تعديل موضع النافذة: {res}."),
            ));
        }

        match op.as_str() {
            "list" => {
                let wins = self.windows.list_windows(app_name)?;
                if wins.is_empty() {
                    return Ok(Self::msg(
                        ar,
                        "No open windows matched.".to_string(),
                        "لا توجد نوافذ مفتوحة مطابقة.".to_string(),
                    ));
                }
                let summary: Vec<String> = wins
                    .iter()
                    .take(12)
                    .map(|w| {
                        if w.title.is_empty() {
                            w.owner_name.clone()
                        } else {
                            format!("{}: {}", w.owner_name, w.title)
                        }
                    })
                    .collect();
                let joined = summary.join("; ");
                Ok(Self::msg(
                    ar,
                    format!("Open windows ({}): {joined}.", wins.len()),
                    format!("النوافذ المفتوحة ({}): {joined}.", wins.len()),
                ))
            }
            "focus" | "raise" => {
                let focused = self.windows.focus_window(app_name, window_title)?;
                Ok(Self::msg(
                    ar,
                    format!("Focused window {focused}."),
                    format!("تم التركيز على نافذة {focused}."),
                ))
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
                let target = self
                    .windows
                    .move_resize_window(app_name, window_title, bounds)?;
                Ok(Self::msg(
                    ar,
                    format!("Resized window for {target}."),
                    format!("تم تغيير حجم نافذة {target}."),
                ))
            }
            "tile_two_up" => {
                let primary = app_name.ok_or_else(|| {
                    OsToolError::InvalidInput("app_name is required for tile_two_up".to_string())
                })?;
                let secondary = Self::arg_str(args, "secondary_app_name").ok_or_else(|| {
                    OsToolError::InvalidInput(
                        "secondary_app_name is required for tile_two_up".to_string(),
                    )
                })?;
                let tiled = self.windows.tile_two_up(primary, secondary)?;
                Ok(Self::msg(
                    ar,
                    format!("Tiled windows: {tiled}."),
                    format!("تم ترتيب النافذتين: {tiled}."),
                ))
            }
            "minimize" | "unminimize" => {
                let minimized = op == "minimize";
                let target = self
                    .windows
                    .set_minimized(app_name, window_title, minimized)?;
                Ok(if minimized {
                    Self::msg(
                        ar,
                        format!("Minimized {target} window."),
                        format!("تم تصغير نافذة {target}."),
                    )
                } else {
                    Self::msg(
                        ar,
                        format!("Restored {target} window."),
                        format!("تمت استعادة نافذة {target}."),
                    )
                })
            }
            "close" => {
                let target = self.windows.close_window(app_name, window_title)?;
                Ok(Self::msg(
                    ar,
                    format!("Closed {target} window."),
                    format!("تم إغلاق نافذة {target}."),
                ))
            }
            "toggle_fullscreen" => {
                let target = self.windows.toggle_fullscreen(app_name, window_title)?;
                Ok(Self::msg(
                    ar,
                    format!("Toggled full screen for {target}."),
                    format!("تم تبديل وضع ملء الشاشة لنافذة {target}."),
                ))
            }
            "show_desktop" => {
                let view = self.windows.trigger_spaces_view(SpacesView::Desktop)?;
                Ok(Self::msg(ar, format!("Triggered {view}."), format!("تم تفعيل {view}.")))
            }
            "mission_control" => {
                let view = self
                    .windows
                    .trigger_spaces_view(SpacesView::MissionControl)?;
                Ok(Self::msg(ar, format!("Opened {view}."), format!("تم فتح {view}.")))
            }
            "app_expose" => {
                let view = self.windows.trigger_spaces_view(SpacesView::AppExpose)?;
                Ok(Self::msg(ar, format!("Opened {view}."), format!("تم فتح {view}.")))
            }
            "stage_manager" => {
                let enabled = Self::arg_bool(args, "enabled").unwrap_or(true);
                let state = self.windows.set_stage_manager(enabled)?;
                Ok(Self::msg(
                    ar,
                    format!("Stage Manager {state}."),
                    format!("منظم الواجهة: {state}."),
                ))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported manage_window operation '{other}'"
            ))),
        }
    }

    fn handle_search_files(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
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
            return Ok(Self::msg(
                ar,
                format!("No files found matching '{query}'."),
                format!("لم يتم العثور على ملفات مطابقة لـ '{query}'."),
            ));
        }

        if Self::arg_bool(args, "reveal").unwrap_or(false) {
            let revealed = self.files.reveal_in_finder(&matches[0])?;
            return Ok(Self::msg(
                ar,
                format!("Revealed {revealed} in Finder."),
                format!("تم إظهار {revealed} في Finder."),
            ));
        }
        if Self::arg_bool(args, "open_after_find").unwrap_or(false) {
            let opened = self.files.open_path(&matches[0], None)?;
            return Ok(Self::msg(
                ar,
                format!("Opened {opened}."),
                format!("تم فتح {opened}."),
            ));
        }

        let preview: Vec<String> = matches.iter().take(5).cloned().collect();
        let joined = preview.join(", ");
        Ok(Self::msg(
            ar,
            format!("Found {} matching files: {joined}.", matches.len()),
            format!("تم العثور على {} ملفات: {joined}.", matches.len()),
        ))
    }

    fn handle_manage_files(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = Self::effective_op(req);
        match op.as_str() {
            "metadata" => {
                let path = Self::arg_str(args, "path").ok_or_else(|| {
                    OsToolError::InvalidInput("path is required for metadata".to_string())
                })?;
                let meta = self.files.file_metadata(path)?;
                let kind = meta.kind.as_deref().unwrap_or(if meta.is_dir {
                    "folder"
                } else {
                    "file"
                });
                Ok(Self::msg(
                    ar,
                    format!("{} ({kind}, {} bytes).", meta.path, meta.size_bytes),
                    format!("{} ({kind}، {} بايت).", meta.path, meta.size_bytes),
                ))
            }
            "open" => {
                let path = Self::arg_str(args, "path").ok_or_else(|| {
                    OsToolError::InvalidInput("path is required for open".to_string())
                })?;
                let app_name = Self::arg_str(args, "app_name");
                let opened = self.files.open_path(path, app_name)?;
                Ok(Self::msg(
                    ar,
                    format!("Opened {opened}."),
                    format!("تم فتح {opened}."),
                ))
            }
            "reveal" => {
                let path = Self::arg_str(args, "path").ok_or_else(|| {
                    OsToolError::InvalidInput("path is required for reveal".to_string())
                })?;
                let revealed = self.files.reveal_in_finder(path)?;
                Ok(Self::msg(
                    ar,
                    format!("Revealed {revealed} in Finder."),
                    format!("تم إظهار {revealed} في Finder."),
                ))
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
                Ok(Self::msg(
                    ar,
                    format!("Created folder {created}."),
                    format!("تم إنشاء المجلد {created}."),
                ))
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
                Ok(Self::msg(
                    ar,
                    format!("Copied to {out}."),
                    format!("تم النسخ إلى {out}."),
                ))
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
                Ok(Self::msg(
                    ar,
                    format!("Moved to {out}."),
                    format!("تم النقل إلى {out}."),
                ))
            }
            "trash" | "delete" => self.handle_trash_paths(args, ar),
            "empty_trash" => {
                let res = self.files.empty_trash()?;
                Ok(Self::msg(ar, format!("{res}."), "تم إفراغ سلة المهملات.".to_string()))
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
                let zip_out = self.files.compress_paths(&sources, out)?;
                Ok(Self::msg(
                    ar,
                    format!("Created archive {zip_out}."),
                    format!("تم إنشاء الأرشيف {zip_out}."),
                ))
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
                Ok(Self::msg(
                    ar,
                    format!("Converted image to {out}."),
                    format!("تم تحويل الصورة إلى {out}."),
                ))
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
                Ok(Self::msg(
                    ar,
                    format!("Converted document to {out}."),
                    format!("تم تحويل المستند إلى {out}."),
                ))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported manage_files operation '{other}'"
            ))),
        }
    }

    fn handle_trash_paths(&self, args: Option<&Value>, ar: bool) -> Result<String, OsToolError> {
        if Self::arg_bool(args, "empty_trash").unwrap_or(false) {
            let res = self.files.empty_trash()?;
            return Ok(Self::msg(
                ar,
                format!("{res}."),
                "تم إفراغ سلة المهملات.".to_string(),
            ));
        }
        let mut paths = Self::arg_str_list(args, "paths");
        if paths.is_empty() {
            if let Some(single) = Self::arg_str(args, "path") {
                paths.push(single.to_string());
            }
        }
        let trashed = self.files.trash_paths(&paths)?;
        let joined = trashed.join(", ");
        Ok(Self::msg(
            ar,
            format!("Moved to Trash: {joined}."),
            format!("تم النقل إلى سلة المهملات: {joined}."),
        ))
    }

    fn handle_clipboard_action(&self, req: &OsToolRequest, ar: bool) -> Result<String, OsToolError> {
        let args = req.arguments.as_ref();
        let op = Self::effective_op(req);
        match op.as_str() {
            "read" | "get" => match self.utilities.read_clipboard()? {
                Some(text) if !text.is_empty() => {
                    let concise = if text.chars().count() > 200 {
                        let truncated: String = text.chars().take(200).collect();
                        format!("{truncated}...")
                    } else {
                        text
                    };
                    Ok(Self::msg(
                        ar,
                        format!("Clipboard contents: {concise}"),
                        format!("محتوى الحافظة: {concise}"),
                    ))
                }
                _ => Ok(Self::msg(
                    ar,
                    "Clipboard is empty.".to_string(),
                    "الحافظة فارغة.".to_string(),
                )),
            },
            "write" | "set" | "copy" => {
                let value = Self::arg_str(args, "value")
                    .or_else(|| Self::arg_str(args, "text"))
                    .ok_or_else(|| {
                        OsToolError::InvalidInput("value is required to write to clipboard".to_string())
                    })?;
                self.utilities.write_clipboard(value)?;
                Ok(Self::msg(
                    ar,
                    "Copied text to clipboard.".to_string(),
                    "تم نسخ النص إلى الحافظة.".to_string(),
                ))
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
                let delivery = self.utilities.send_notification(&NotificationRequest {
                    title: title.clone(),
                    body,
                    subtitle,
                })?;
                Ok(Self::msg(
                    ar,
                    format!("Sent notification '{title}' via {}.", delivery.backend),
                    format!("تم إرسال الإشعار '{title}'."),
                ))
            }
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported clipboard_action operation '{other}'"
            ))),
        }
    }
}

impl ToolExecutor for Tier1ToolExecutor {
    fn execute(&self, request: &OsToolRequest) -> Result<String, String> {
        let ar = Self::is_arabic(request);
        let result = match request.tool_name.trim().to_lowercase().as_str() {
            "open_application" => self.handle_open_application(request, ar),
            "quit_application" => self.handle_quit_application(request, ar),
            "manage_applications" => self.handle_manage_applications(request, ar),
            "manage_window" => self.handle_manage_window(request, ar),
            "search_files" => self.handle_search_files(request, ar),
            "manage_files" => self.handle_manage_files(request, ar),
            "trash_file" => {
                if Self::effective_op(request) == "empty_trash" {
                    self.files.empty_trash().map(|res| {
                        Self::msg(ar, format!("{res}."), "تم إفراغ سلة المهملات.".to_string())
                    })
                } else {
                    self.handle_trash_paths(request.arguments.as_ref(), ar)
                }
            }
            "clipboard_action" => self.handle_clipboard_action(request, ar),
            other => Err(OsToolError::InvalidInput(format!(
                "tool '{other}' is not handled by Tier 1 native OS executor"
            ))),
        };
        result.map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os_tools::apps::RunningAppInfo;
    use crate::os_tools::files::FileMetadataInfo;
    use crate::os_tools::utilities::NotificationDelivery;
    use crate::os_tools::windows::WindowInfo;
    use crate::os_tools::{InputSimulatorAdapter, InputSimulatorFactory};
    use crate::safety::override_monitor::{generate_session_nonce, InputOverrideConfig, PhysicalInputOverrideMonitor};
    use serde_json::json;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MockApps {
        calls: Mutex<Vec<String>>,
    }

    impl AppManagerAdapter for MockApps {
        fn launch_app(&self, opts: &LaunchAppOptions) -> Result<String, OsToolError> {
            let name = opts.app_name.clone().unwrap_or_else(|| "Safari".to_string());
            self.calls.lock().unwrap().push(format!("launch:{name}"));
            Ok(name)
        }
        fn quit_app(&self, app_name: Option<&str>, _: Option<&str>, _: Option<i32>, force: bool) -> Result<String, OsToolError> {
            let name = app_name.unwrap_or("App").to_string();
            self.calls.lock().unwrap().push(format!("quit:{name}:force={force}"));
            Ok(name)
        }
        fn set_app_visible(&self, app_name: &str, visible: bool) -> Result<String, OsToolError> {
            self.calls.lock().unwrap().push(format!("visible:{app_name}:{visible}"));
            Ok(app_name.to_string())
        }
        fn hide_other_apps(&self, keep: Option<&str>) -> Result<usize, OsToolError> {
            self.calls.lock().unwrap().push(format!("hide_others:{keep:?}"));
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
                bundle_id: None,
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
            self.calls.lock().unwrap().push(format!("add_login:{item_path}"));
            Ok("Spotify".to_string())
        }
        fn remove_login_item(&self, name: &str) -> Result<String, OsToolError> {
            self.calls.lock().unwrap().push(format!("remove_login:{name}"));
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
                bounds: ScreenRect { x: 0.0, y: 25.0, width: 720.0, height: 875.0 },
                is_onscreen: true,
            }])
        }
        fn focus_window(&self, app_name: Option<&str>, _: Option<&str>) -> Result<String, OsToolError> {
            Ok(app_name.unwrap_or("Safari").to_string())
        }
        fn snap_window(&self, app_name: Option<&str>, _: Option<&str>, preset: SnapPreset) -> Result<String, OsToolError> {
            if self.deny_ax {
                return Err(OsToolError::PermissionDenied("Accessibility denied".to_string()));
            }
            let msg = format!("{} -> {}", app_name.unwrap_or("Frontmost"), preset.label());
            self.calls.lock().unwrap().push(msg.clone());
            Ok(msg)
        }
        fn move_resize_window(&self, app_name: Option<&str>, _: Option<&str>, _: ScreenRect) -> Result<String, OsToolError> {
            Ok(app_name.unwrap_or("Frontmost").to_string())
        }
        fn tile_two_up(&self, primary: &str, secondary: &str) -> Result<String, OsToolError> {
            Ok(format!("{primary} left; {secondary} right"))
        }
        fn set_minimized(&self, app_name: Option<&str>, _: Option<&str>, min: bool) -> Result<String, OsToolError> {
            self.calls.lock().unwrap().push(format!("min:{min}"));
            Ok(app_name.unwrap_or("Frontmost").to_string())
        }
        fn close_window(&self, app_name: Option<&str>, _: Option<&str>) -> Result<String, OsToolError> {
            Ok(app_name.unwrap_or("Frontmost").to_string())
        }
        fn toggle_fullscreen(&self, app_name: Option<&str>, _: Option<&str>) -> Result<String, OsToolError> {
            Ok(app_name.unwrap_or("Frontmost").to_string())
        }
        fn trigger_spaces_view(&self, _: SpacesView) -> Result<String, OsToolError> {
            Ok("Mission Control".to_string())
        }
        fn set_stage_manager(&self, enabled: bool) -> Result<String, OsToolError> {
            Ok(if enabled { "enabled" } else { "disabled" }.to_string())
        }
    }

    #[derive(Default)]
    struct MockFiles {
        calls: Mutex<Vec<String>>,
    }

    impl FileManagerAdapter for MockFiles {
        fn search_files(&self, q: &str, _: Option<&str>, _: Option<&str>, _: bool, _: usize) -> Result<Vec<String>, OsToolError> {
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
        fn compress_paths(&self, _: &[String], out: &str) -> Result<String, OsToolError> {
            Ok(out.to_string())
        }
        fn convert_image(&self, opts: &ImageConvertOptions) -> Result<String, OsToolError> {
            Ok(opts.output_path.clone())
        }
        fn convert_document(&self, _: &str, fmt: &str, _: Option<&str>, _: bool) -> Result<String, OsToolError> {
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
        fn send_notification(&self, n: &NotificationRequest) -> Result<NotificationDelivery, OsToolError> {
            self.notifications.lock().unwrap().push(n.clone());
            Ok(NotificationDelivery {
                backend: "user_notifications",
                bundle_id: Some("com.ultron.assistant".to_string()),
            })
        }
    }

    struct MockSim(i64, Arc<Mutex<Vec<OsAction>>>);
    impl InputSimulatorAdapter for MockSim {
        fn session_nonce(&self) -> i64 { self.0 }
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
    fn dispatcher_executes_all_tier1_domains_in_english_and_arabic_and_surfaces_errors() {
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
        let os_exec = Arc::new(OsExecutor::new(monitor, Arc::new(MockFactory(sim_actions.clone()))));
        let exec = Tier1ToolExecutor::new(apps.clone(), windows.clone(), files.clone(), utilities.clone(), Some(os_exec));

        // Domain 1: launch + Arabic reply
        let out = exec.execute(&OsToolRequest {
            request_id: "1".into(),
            tool_name: "open_application".into(),
            language: Some("ar".into()),
            arguments: Some(json!({"app_name": "Safari"})),
            ..Default::default()
        }).unwrap();
        assert!(out.contains("تم فتح Safari"));

        // Domain 1: force quit
        let out_q = exec.execute(&OsToolRequest {
            request_id: "2".into(),
            tool_name: "quit_application".into(),
            arguments: Some(json!({"app_name": "Chrome", "force": true})),
            ..Default::default()
        }).unwrap();
        assert!(out_q.contains("Force quit Chrome"));

        // Domain 2: snap + keystroke combo
        let out_w = exec.execute(&OsToolRequest {
            request_id: "3".into(),
            tool_name: "manage_window".into(),
            operation: Some("snap_left".into()),
            arguments: Some(json!({"action": "snap_left", "app_name": "Safari"})),
            ..Default::default()
        }).unwrap();
        assert!(out_w.contains("Safari -> left half"));

        let out_k = exec.execute(&OsToolRequest {
            request_id: "4".into(),
            tool_name: "manage_window".into(),
            operation: Some("send_keystroke".into()),
            key: Some("s".into()),
            modifiers: vec!["Cmd".into()],
            ..Default::default()
        }).unwrap();
        assert!(out_k.contains("Sent keystroke s"));
        assert!(matches!(
            sim_actions.lock().unwrap().as_slice(),
            [OsAction::KeyCombo { key: SimulatedKey::Char('s'), .. }]
        ));

        // Domain 3: search, trash, convert
        let out_s = exec.execute(&OsToolRequest {
            request_id: "5".into(),
            tool_name: "search_files".into(),
            arguments: Some(json!({"query": "ULTRON.md"})),
            ..Default::default()
        }).unwrap();
        assert!(out_s.contains("Found 1 matching files"));

        let out_t = exec.execute(&OsToolRequest {
            request_id: "6".into(),
            tool_name: "trash_file".into(),
            arguments: Some(json!({"path": "~/Desktop/old.txt"})),
            ..Default::default()
        }).unwrap();
        assert!(out_t.contains("Moved to Trash"));

        // Domain 10a: clipboard write, read, notify
        exec.execute(&OsToolRequest {
            request_id: "7".into(),
            tool_name: "clipboard_action".into(),
            operation: Some("write".into()),
            arguments: Some(json!({"operation": "write", "value": "192.168.1.5"})),
            ..Default::default()
        }).unwrap();
        let read_out = exec.execute(&OsToolRequest {
            request_id: "8".into(),
            tool_name: "clipboard_action".into(),
            operation: Some("read".into()),
            ..Default::default()
        }).unwrap();
        assert!(read_out.contains("192.168.1.5"));

        let notify_out = exec.execute(&OsToolRequest {
            request_id: "9".into(),
            tool_name: "clipboard_action".into(),
            operation: Some("notify".into()),
            arguments: Some(json!({"operation": "notify", "title": "Build", "body": "Passed"})),
            ..Default::default()
        }).unwrap();
        assert!(notify_out.contains("user_notifications"));

        // Permission error propagation
        let denied_exec = Tier1ToolExecutor::new(
            apps,
            Arc::new(MockWindows { deny_ax: true, ..Default::default() }),
            files,
            utilities,
            None,
        );
        let err = denied_exec.execute(&OsToolRequest {
            request_id: "10".into(),
            tool_name: "manage_window".into(),
            operation: Some("left_half".into()),
            ..Default::default()
        }).unwrap_err();
        assert!(err.contains("Accessibility denied"));
    }
}
