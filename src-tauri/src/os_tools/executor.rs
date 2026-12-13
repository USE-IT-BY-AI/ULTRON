use super::apps::{AppManagerAdapter, LaunchAppOptions, MacOsAppManager};
use super::files::{FileManagerAdapter, ImageConvertOptions, MacOsFileManager};
use super::replies;
use super::secure_input::{MacOsSecureInputGuard, SecureInputGuard, SecureInputState};
use super::utilities::{MacOsUtilityAdapter, NotificationRequest, UtilityAdapter};
use super::windows::{MacOsWindowManager, ScreenRect, SnapPreset, SpacesView, WindowManagerAdapter, WindowTarget};
use super::{MainThreadRunner, ModifierKey, OsAction, OsExecutor, OsToolError, SimulatedKey};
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
    secure_input: Arc<dyn SecureInputGuard>,
}

impl Tier1ToolExecutor {
    pub fn new(
        apps: Arc<dyn AppManagerAdapter>,
        windows: Arc<dyn WindowManagerAdapter>,
        files: Arc<dyn FileManagerAdapter>,
        utilities: Arc<dyn UtilityAdapter>,
        os_executor: Option<Arc<OsExecutor>>,
        secure_input: Arc<dyn SecureInputGuard>,
    ) -> Self {
        Self {
            apps,
            windows,
            files,
            utilities,
            os_executor,
            secure_input,
        }
    }

    pub fn macos(os_executor: Option<Arc<OsExecutor>>) -> Self {
        Self::macos_with_main_thread(os_executor, None)
    }

    pub fn macos_with_main_thread(
        os_executor: Option<Arc<OsExecutor>>,
        main_thread: Option<Arc<dyn MainThreadRunner>>,
    ) -> Self {
        Self::new(
            Arc::new(MacOsAppManager),
            Arc::new(MacOsWindowManager::new(main_thread.clone())),
            Arc::new(MacOsFileManager),
            Arc::new(MacOsUtilityAdapter),
            os_executor,
            Arc::new(MacOsSecureInputGuard::new(main_thread)),
        )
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

    fn execute_keystroke_via_os_executor(
        &self,
        req: &OsToolRequest,
        ar: bool,
    ) -> Result<String, OsToolError> {
        match self.secure_input.check() {
            SecureInputState::Clear => {}
            SecureInputState::SecureEventInputActive => {
                return Err(OsToolError::PermissionDenied(replies::msg(
                    ar,
                    "Secure Event Input is currently active (for example in a password field or Terminal Secure Keyboard Entry); synthetic keystrokes are paused.".to_string(),
                    "إدخال الأحداث الآمن نشط حاليًا؛ تم إيقاف إرسال ضغطات المفاتيح مؤقتًا.".to_string(),
                )));
            }
            SecureInputState::SecureTextFieldFocused => {
                return Err(OsToolError::PermissionDenied(replies::msg(
                    ar,
                    "A secure password field is focused; synthetic keystrokes are paused.".to_string(),
                    "يوجد حقل كلمة مرور آمن قيد التركيز؛ تم إيقاف إرسال ضغطات المفاتيح مؤقتًا.".to_string(),
                )));
            }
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
            return Ok(replies::search_no_match(ar, query));
        }
        if Self::arg_bool(args, "reveal").unwrap_or(false) {
            let revealed = self.files.reveal_in_finder(&matches[0])?;
            return Ok(replies::revealed_path(ar, &revealed));
        }
        if Self::arg_bool(args, "open_after_find").unwrap_or(false) {
            let opened = self.files.open_path(&matches[0], None)?;
            return Ok(replies::opened_path(ar, &opened));
        }
        Ok(replies::search_matches(ar, &matches))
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
}

impl ToolExecutor for Tier1ToolExecutor {
    fn execute(&self, request: &OsToolRequest) -> Result<String, String> {
        let ar = request.is_arabic();
        let result = match request.tool_name.trim().to_lowercase().as_str() {
            "open_application" => self.handle_open_application(request, ar),
            "quit_application" => self.handle_quit_application(request, ar),
            "manage_applications" => self.handle_manage_applications(request, ar),
            "manage_window" => self.handle_manage_window(request, ar),
            "search_files" => self.handle_search_files(request, ar),
            "manage_files" => self.handle_manage_files(request, ar),
            "trash_file" => {
                if request
                    .effective_operation()
                    .as_deref()
                    .is_some_and(|op| op.eq_ignore_ascii_case("empty_trash"))
                {
                    self.files.empty_trash().map(|_| replies::emptied_trash(ar))
                } else {
                    self.handle_trash_paths(request.arguments.as_ref(), ar)
                }
            }
            "clipboard_action" => self.handle_clipboard_action(request, ar),
            other => Err(OsToolError::InvalidInput(format!(
                "tool '{other}' is not handled by Tier 1 native OS executor"
            ))),
        };
        result.map_err(|e| replies::format_error(ar, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os_tools::apps::RunningAppInfo;
    use crate::os_tools::files::FileMetadataInfo;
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
        let exec = Tier1ToolExecutor::new(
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
            let blocked_exec = Tier1ToolExecutor::new(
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
        let denied_exec = Tier1ToolExecutor::new(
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
}
