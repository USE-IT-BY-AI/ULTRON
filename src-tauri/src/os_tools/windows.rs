use super::{
    run_checked_command, run_on_main_thread_sync, run_osascript, MainThreadRunner, OsToolError,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowTarget {
    pub app_name: Option<String>,
    pub window_title: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ScreenRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapPreset {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Maximize,
    Center,
}

impl SnapPreset {
    pub fn parse(raw: &str) -> Option<Self> {
        let norm = raw.trim().to_lowercase().replace(['-', ' '], "_");
        match norm.as_str() {
            "left" | "left_half" | "snap_left" | "tile_left" => Some(Self::LeftHalf),
            "right" | "right_half" | "snap_right" | "tile_right" => Some(Self::RightHalf),
            "top" | "top_half" | "snap_top" => Some(Self::TopHalf),
            "bottom" | "bottom_half" | "snap_bottom" => Some(Self::BottomHalf),
            "top_left" | "snap_top_left" => Some(Self::TopLeft),
            "top_right" | "snap_top_right" => Some(Self::TopRight),
            "bottom_left" | "snap_bottom_left" => Some(Self::BottomLeft),
            "bottom_right" | "snap_bottom_right" => Some(Self::BottomRight),
            "maximize" | "full" | "fill" | "zoom" => Some(Self::Maximize),
            "center" | "centre" => Some(Self::Center),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LeftHalf => "left half",
            Self::RightHalf => "right half",
            Self::TopHalf => "top half",
            Self::BottomHalf => "bottom half",
            Self::TopLeft => "top left",
            Self::TopRight => "top right",
            Self::BottomLeft => "bottom left",
            Self::BottomRight => "bottom right",
            Self::Maximize => "maximized",
            Self::Center => "centered",
        }
    }

    pub fn label_ar(self) -> &'static str {
        match self {
            Self::LeftHalf => "النصف الأيسر",
            Self::RightHalf => "النصف الأيمن",
            Self::TopHalf => "النصف العلوي",
            Self::BottomHalf => "النصف السفلي",
            Self::TopLeft => "الزاوية العلوية اليسرى",
            Self::TopRight => "الزاوية العلوية اليمنى",
            Self::BottomLeft => "الزاوية السفلية اليسرى",
            Self::BottomRight => "الزاوية السفلية اليمنى",
            Self::Maximize => "ملء الشاشة المتاحة",
            Self::Center => "المنتصف",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpacesView {
    Desktop,
    MissionControl,
    AppExpose,
}

pub fn match_window_title_index(titles: &[&str], needle: &str) -> Option<usize> {
    let needle_lower = needle.trim().to_lowercase();
    if needle_lower.is_empty() {
        return None;
    }
    titles
        .iter()
        .position(|t| t.to_lowercase().contains(&needle_lower))
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowInfo {
    pub window_id: u32,
    pub owner_name: String,
    pub owner_pid: i32,
    pub title: String,
    pub bounds: ScreenRect,
    pub is_onscreen: bool,
}

/// Converts an AppKit bottom-left origin rectangle (`NSScreen.visibleFrame`) into
/// Quartz top-left global coordinates (`AXPosition` / `AXSize`) anchored at
/// `primary_screen_height = NSScreen.screens[0].frame.size.height`.
pub fn appkit_visible_frame_to_quartz(
    appkit_rect: ScreenRect,
    primary_screen_height: f64,
) -> ScreenRect {
    ScreenRect {
        x: appkit_rect.x,
        y: primary_screen_height - (appkit_rect.y + appkit_rect.height),
        width: appkit_rect.width,
        height: appkit_rect.height,
    }
}

pub fn compute_snap_rect(visible_frame: ScreenRect, preset: SnapPreset) -> ScreenRect {
    let half_w = (visible_frame.width / 2.0).floor();
    let right_w = visible_frame.width - half_w;
    let half_h = (visible_frame.height / 2.0).floor();
    let bottom_h = visible_frame.height - half_h;

    match preset {
        SnapPreset::LeftHalf => ScreenRect {
            x: visible_frame.x,
            y: visible_frame.y,
            width: half_w,
            height: visible_frame.height,
        },
        SnapPreset::RightHalf => ScreenRect {
            x: visible_frame.x + half_w,
            y: visible_frame.y,
            width: right_w,
            height: visible_frame.height,
        },
        SnapPreset::TopHalf => ScreenRect {
            x: visible_frame.x,
            y: visible_frame.y,
            width: visible_frame.width,
            height: half_h,
        },
        SnapPreset::BottomHalf => ScreenRect {
            x: visible_frame.x,
            y: visible_frame.y + half_h,
            width: visible_frame.width,
            height: bottom_h,
        },
        SnapPreset::TopLeft => ScreenRect {
            x: visible_frame.x,
            y: visible_frame.y,
            width: half_w,
            height: half_h,
        },
        SnapPreset::TopRight => ScreenRect {
            x: visible_frame.x + half_w,
            y: visible_frame.y,
            width: right_w,
            height: half_h,
        },
        SnapPreset::BottomLeft => ScreenRect {
            x: visible_frame.x,
            y: visible_frame.y + half_h,
            width: half_w,
            height: bottom_h,
        },
        SnapPreset::BottomRight => ScreenRect {
            x: visible_frame.x + half_w,
            y: visible_frame.y + half_h,
            width: right_w,
            height: bottom_h,
        },
        SnapPreset::Maximize => visible_frame,
        SnapPreset::Center => {
            let w = (visible_frame.width * 0.72).round();
            let h = (visible_frame.height * 0.78).round();
            ScreenRect {
                x: visible_frame.x + ((visible_frame.width - w) / 2.0).round(),
                y: visible_frame.y + ((visible_frame.height - h) / 2.0).round(),
                width: w,
                height: h,
            }
        }
    }
}

pub fn select_display_for_window(
    displays: &[ScreenRect],
    window: Option<ScreenRect>,
) -> Option<ScreenRect> {
    let first = displays.first().copied()?;
    let Some(win) = window else {
        return Some(first);
    };
    let cx = win.x + win.width / 2.0;
    let cy = win.y + win.height / 2.0;
    displays
        .iter()
        .copied()
        .find(|d| cx >= d.x && cx < d.x + d.width && cy >= d.y && cy < d.y + d.height)
        .or(Some(first))
}

pub fn tile_layout_presets(layout: &str, app_count: usize) -> Result<Vec<SnapPreset>, OsToolError> {
    let norm = layout.trim().to_lowercase().replace(['-', ' '], "_");
    let available: &[SnapPreset] = match norm.as_str() {
        "three_up" | "tile_three_up" => &[
            SnapPreset::LeftHalf,
            SnapPreset::TopRight,
            SnapPreset::BottomRight,
        ],
        "corners" | "tile_corners" => &[
            SnapPreset::TopLeft,
            SnapPreset::TopRight,
            SnapPreset::BottomLeft,
            SnapPreset::BottomRight,
        ],
        other => {
            return Err(OsToolError::InvalidInput(format!(
                "unsupported tiling layout '{other}' (expected three_up or corners)"
            )));
        }
    };
    if app_count < 2 || app_count > available.len() {
        return Err(OsToolError::InvalidInput(format!(
            "layout '{norm}' requires between 2 and {} apps, got {app_count}",
            available.len()
        )));
    }
    Ok(available[..app_count].to_vec())
}

pub fn parse_menu_path(raw: Option<&str>, list: &[String]) -> Result<Vec<String>, OsToolError> {
    let segments: Vec<String> = if !list.is_empty() {
        list.iter().map(|s| s.trim().to_string()).collect()
    } else if let Some(s) = raw {
        s.split(['>', '→']).map(|p| p.trim().to_string()).collect()
    } else {
        Vec::new()
    };
    let filtered: Vec<String> = segments.into_iter().filter(|s| !s.is_empty()).collect();
    if filtered.len() < 2 {
        return Err(OsToolError::InvalidInput(
            "menu_path requires at least 2 segments (e.g. ['File', 'Export'])".to_string(),
        ));
    }
    if filtered
        .iter()
        .any(|s| s.chars().any(char::is_control))
    {
        return Err(OsToolError::InvalidInput(
            "menu_path segments cannot contain control characters".to_string(),
        ));
    }
    Ok(filtered)
}

pub trait WindowManagerAdapter: Send + Sync {
    fn list_windows(&self, app_name: Option<&str>) -> Result<Vec<WindowInfo>, OsToolError>;
    fn focus_window(&self, target: &WindowTarget) -> Result<String, OsToolError>;
    fn snap_window(
        &self,
        target: &WindowTarget,
        preset: SnapPreset,
    ) -> Result<String, OsToolError>;
    fn move_resize_window(
        &self,
        target: &WindowTarget,
        bounds: ScreenRect,
    ) -> Result<String, OsToolError>;
    fn tile_two_up(
        &self,
        primary_app: &str,
        secondary_app: &str,
    ) -> Result<(String, String), OsToolError>;
    fn tile_layout(&self, layout: &str, apps: &[String]) -> Result<Vec<String>, OsToolError> {
        let presets = tile_layout_presets(layout, apps.len())?;
        let mut tiled = Vec::with_capacity(presets.len());
        for (app, preset) in apps.iter().zip(presets) {
            tiled.push(self.snap_window(
                &WindowTarget {
                    app_name: Some(app.clone()),
                    window_title: None,
                },
                preset,
            )?);
        }
        Ok(tiled)
    }
    fn click_menu_bar_item(
        &self,
        app_name: Option<&str>,
        menu_path: &[String],
    ) -> Result<String, OsToolError> {
        let _ = (app_name, menu_path);
        Err(OsToolError::Execution(
            "click_menu_bar_item is not implemented for this adapter".to_string(),
        ))
    }
    fn set_minimized(
        &self,
        target: &WindowTarget,
        minimized: bool,
    ) -> Result<String, OsToolError>;
    fn close_window(&self, target: &WindowTarget) -> Result<String, OsToolError>;
    fn toggle_fullscreen(&self, target: &WindowTarget) -> Result<(String, bool), OsToolError>;
    fn trigger_spaces_view(&self, view: SpacesView) -> Result<SpacesView, OsToolError>;
    fn set_stage_manager(&self, enabled: bool) -> Result<bool, OsToolError>;
}

#[derive(Default)]
pub struct MacOsWindowManager {
    main_thread: Option<Arc<dyn MainThreadRunner>>,
}

impl MacOsWindowManager {
    pub fn new(main_thread: Option<Arc<dyn MainThreadRunner>>) -> Self {
        Self { main_thread }
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn list_windows_for_pid(pid: i32) -> Result<Vec<WindowInfo>, OsToolError> {
    let all = imp::list_windows_cg(None)?;
    Ok(all.into_iter().filter(|w| w.owner_pid == pid).collect())
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use crate::os_tools::apps::{activate_running_app, resolve_target_running_app};
    use core::ffi::c_void;
    use core::ptr::NonNull;
    use objc2::rc::Retained;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSRunningApplication, NSScreen};
    use objc2_application_services::{
        AXError, AXIsProcessTrusted, AXUIElement, AXValue, AXValueType,
    };
    use objc2_core_foundation::{
        CFArray, CFBoolean, CFDictionary, CFIndex, CFNumber, CFRetained, CFString, CFType,
        CGPoint, CGRect, CGSize,
    };
    use objc2_core_graphics::{
        kCGWindowBounds, kCGWindowIsOnscreen, kCGWindowLayer, kCGWindowName, kCGWindowNumber,
        kCGWindowOwnerName, kCGWindowOwnerPID, CGDirectDisplayID, CGDisplayBounds,
        CGGetActiveDisplayList, CGMainDisplayID, CGRectMakeWithDictionaryRepresentation,
        CGWindowListCopyWindowInfo, CGWindowListOption,
    };

    const AX_TIMEOUT_SECS: f32 = 1.0;
    const FALLBACK_MENU_BAR_HEIGHT: f64 = 25.0;

    fn cf_dict_get_type<'a>(dict: &'a CFDictionary, key: &CFString) -> Option<&'a CFType> {
        let raw = unsafe { dict.as_opaque().value((key as *const CFString).cast()) };
        if raw.is_null() {
            None
        } else {
            Some(unsafe { &*(raw as *const CFType) })
        }
    }

    fn cf_dict_get_string(dict: &CFDictionary, key: &CFString) -> Option<String> {
        cf_dict_get_type(dict, key)?
            .downcast_ref::<CFString>()
            .map(|s| s.to_string())
    }

    fn cf_dict_get_i64(dict: &CFDictionary, key: &CFString) -> Option<i64> {
        cf_dict_get_type(dict, key)?
            .downcast_ref::<CFNumber>()
            .and_then(|n| n.as_i64())
    }

    fn cf_dict_get_bool(dict: &CFDictionary, key: &CFString) -> Option<bool> {
        cf_dict_get_type(dict, key)?
            .downcast_ref::<CFBoolean>()
            .map(|b| b.as_bool())
    }

    pub fn list_windows_cg(app_filter: Option<&str>) -> Result<Vec<WindowInfo>, OsToolError> {
        let opts = CGWindowListOption::OptionOnScreenOnly
            | CGWindowListOption::ExcludeDesktopElements;
        let Some(array) = CGWindowListCopyWindowInfo(opts, 0) else {
            return Ok(Vec::new());
        };
        let filter_lower = app_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);

        let mut windows = Vec::new();
        for idx in 0..array.len() {
            let raw = unsafe { array.as_opaque().value_at_index(idx as CFIndex) };
            if raw.is_null() {
                continue;
            }
            let Some(dict) = (unsafe { &*(raw as *const CFType) }).downcast_ref::<CFDictionary>()
            else {
                continue;
            };

            let layer = unsafe { cf_dict_get_i64(dict, kCGWindowLayer) }.unwrap_or(0);
            if layer != 0 {
                continue;
            }
            let owner_name = unsafe { cf_dict_get_string(dict, kCGWindowOwnerName) }.unwrap_or_default();
            if let Some(ref needle) = filter_lower {
                if !owner_name.to_lowercase().contains(needle) {
                    continue;
                }
            }
            let owner_pid = unsafe { cf_dict_get_i64(dict, kCGWindowOwnerPID) }.unwrap_or(0) as i32;
            let window_id = unsafe { cf_dict_get_i64(dict, kCGWindowNumber) }.unwrap_or(0) as u32;
            let title = unsafe { cf_dict_get_string(dict, kCGWindowName) }.unwrap_or_default();
            let is_onscreen = unsafe { cf_dict_get_bool(dict, kCGWindowIsOnscreen) }.unwrap_or(true);

            let mut cg_rect = CGRect::ZERO;
            if let Some(bounds_dict) =
                unsafe { cf_dict_get_type(dict, kCGWindowBounds) }.and_then(|t| t.downcast_ref::<CFDictionary>())
            {
                let _ = unsafe {
                    CGRectMakeWithDictionaryRepresentation(Some(bounds_dict), &mut cg_rect)
                };
            }

            windows.push(WindowInfo {
                window_id,
                owner_name,
                owner_pid,
                title,
                bounds: ScreenRect {
                    x: cg_rect.origin.x,
                    y: cg_rect.origin.y,
                    width: cg_rect.size.width,
                    height: cg_rect.size.height,
                },
                is_onscreen,
            });
        }
        Ok(windows)
    }

    pub fn require_accessibility_trusted() -> Result<(), OsToolError> {
        if unsafe { AXIsProcessTrusted() } {
            Ok(())
        } else {
            Err(OsToolError::PermissionDenied(
                "Accessibility permission is required to manage windows. Enable ULTRON in System Settings > Privacy & Security > Accessibility.".to_string(),
            ))
        }
    }

    fn ax_copy_attribute(el: &AXUIElement, attr: &str) -> Result<CFRetained<CFType>, AXError> {
        let key = CFString::from_str(attr);
        let mut raw_ptr: *const CFType = core::ptr::null();
        let err = unsafe { el.copy_attribute_value(&key, NonNull::from(&mut raw_ptr)) };
        if err != AXError::Success || raw_ptr.is_null() {
            return Err(if err == AXError::Success {
                AXError::NoValue
            } else {
                err
            });
        }
        let non_null = unsafe { NonNull::new_unchecked(raw_ptr as *mut CFType) };
        Ok(unsafe { CFRetained::from_raw(non_null) })
    }

    fn ax_set_attribute(el: &AXUIElement, attr: &str, value: &CFType) -> Result<(), OsToolError> {
        let key = CFString::from_str(attr);
        let err = unsafe { el.set_attribute_value(&key, value) };
        if err == AXError::Success {
            Ok(())
        } else {
            Err(OsToolError::Execution(format!(
                "Accessibility set '{attr}' failed (AXError {})",
                err.0
            )))
        }
    }

    fn ax_perform(el: &AXUIElement, action: &str) -> Result<(), OsToolError> {
        let act = CFString::from_str(action);
        let err = unsafe { el.perform_action(&act) };
        if err == AXError::Success {
            Ok(())
        } else {
            Err(OsToolError::Execution(format!(
                "Accessibility action '{action}' failed (AXError {})",
                err.0
            )))
        }
    }

    fn ax_window_title(win: &AXUIElement) -> String {
        ax_copy_attribute(win, "AXTitle")
            .ok()
            .and_then(|v| v.downcast_ref::<CFString>().map(|s| s.to_string()))
            .unwrap_or_default()
    }

    fn ax_window_bounds(win: &AXUIElement) -> Option<ScreenRect> {
        let pos_val = ax_copy_attribute(win, "AXPosition").ok()?;
        let size_val = ax_copy_attribute(win, "AXSize").ok()?;
        let pos_ax = pos_val.downcast_ref::<AXValue>()?;
        let size_ax = size_val.downcast_ref::<AXValue>()?;

        let mut pt = CGPoint::ZERO;
        let mut sz = CGSize::ZERO;
        let ok_pos = unsafe {
            pos_ax.value(
                AXValueType::CGPoint,
                NonNull::from(&mut pt).cast::<c_void>(),
            )
        };
        let ok_sz = unsafe {
            size_ax.value(
                AXValueType::CGSize,
                NonNull::from(&mut sz).cast::<c_void>(),
            )
        };
        if ok_pos && ok_sz {
            Some(ScreenRect {
                x: pt.x,
                y: pt.y,
                width: sz.width,
                height: sz.height,
            })
        } else {
            None
        }
    }

    fn ax_set_window_bounds(win: &AXUIElement, bounds: ScreenRect) -> Result<(), OsToolError> {
        let mut pt = CGPoint::new(bounds.x, bounds.y);
        let pos_val = unsafe {
            AXValue::new(
                AXValueType::CGPoint,
                NonNull::from(&mut pt).cast::<c_void>(),
            )
        }
        .ok_or_else(|| OsToolError::Execution("failed to allocate AXValue CGPoint".to_string()))?;

        let mut sz = CGSize::new(bounds.width, bounds.height);
        let size_val = unsafe {
            AXValue::new(
                AXValueType::CGSize,
                NonNull::from(&mut sz).cast::<c_void>(),
            )
        }
        .ok_or_else(|| OsToolError::Execution("failed to allocate AXValue CGSize".to_string()))?;

        let pos_cf: &CFType = pos_val.as_ref();
        let size_cf: &CFType = size_val.as_ref();
        ax_set_attribute(win, "AXPosition", pos_cf)?;
        ax_set_attribute(win, "AXSize", size_cf)?;
        Ok(())
    }

    fn resolve_target_window(
        target: &WindowTarget,
    ) -> Result<(Retained<NSRunningApplication>, CFRetained<AXUIElement>, String), OsToolError> {
        require_accessibility_trusted()?;
        let app = resolve_target_running_app(target.app_name.as_deref())?;
        let pid = app.processIdentifier();
        let app_label = app
            .localizedName()
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("pid {pid}"));

        let ax_app = unsafe { AXUIElement::new_application(pid) };
        let _ = unsafe { ax_app.set_messaging_timeout(AX_TIMEOUT_SECS) };

        let title_needle = target
            .window_title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);

        if let Some(ref needle) = title_needle {
            let mut candidate_titles = Vec::new();
            let mut candidate_elements = Vec::new();
            if let Ok(wins_cf) = ax_copy_attribute(&ax_app, "AXWindows") {
                if let Some(arr) = wins_cf.downcast_ref::<CFArray>() {
                    for idx in 0..arr.len() {
                        let raw = unsafe { arr.as_opaque().value_at_index(idx as CFIndex) };
                        if raw.is_null() {
                            continue;
                        }
                        if let Some(win_el) =
                            (unsafe { &*(raw as *const CFType) }).downcast_ref::<AXUIElement>()
                        {
                            candidate_titles.push(ax_window_title(win_el));
                            candidate_elements.push(unsafe {
                                CFRetained::retain(NonNull::from(win_el))
                            });
                        }
                    }
                }
            }
            let title_refs: Vec<&str> = candidate_titles.iter().map(String::as_str).collect();
            if let Some(matched_idx) = match_window_title_index(&title_refs, needle) {
                let retained = candidate_elements.swap_remove(matched_idx);
                let _ = unsafe { retained.set_messaging_timeout(AX_TIMEOUT_SECS) };
                return Ok((app, retained, app_label));
            }
            return Err(OsToolError::Execution(format!(
                "no window matching title '{needle}' found for '{app_label}'"
            )));
        }

        for attr in ["AXFocusedWindow", "AXMainWindow"] {
            if let Ok(win_cf) = ax_copy_attribute(&ax_app, attr) {
                if let Some(win_el) = win_cf.downcast_ref::<AXUIElement>() {
                    let retained = unsafe { CFRetained::retain(NonNull::from(win_el)) };
                    let _ = unsafe { retained.set_messaging_timeout(AX_TIMEOUT_SECS) };
                    return Ok((app, retained, app_label));
                }
            }
        }

        if let Ok(wins_cf) = ax_copy_attribute(&ax_app, "AXWindows") {
            if let Some(arr) = wins_cf.downcast_ref::<CFArray>() {
                if !arr.is_empty() {
                    let raw = unsafe { arr.as_opaque().value_at_index(0) };
                    if !raw.is_null() {
                        if let Some(win_el) =
                            (unsafe { &*(raw as *const CFType) }).downcast_ref::<AXUIElement>()
                        {
                            let retained = unsafe { CFRetained::retain(NonNull::from(win_el)) };
                            let _ = unsafe { retained.set_messaging_timeout(AX_TIMEOUT_SECS) };
                            return Ok((app, retained, app_label));
                        }
                    }
                }
            }
        }

        Err(OsToolError::Execution(format!(
            "no accessible window found for '{app_label}'"
        )))
    }

    pub fn active_display_visible_frames_quartz(
        main_thread: Option<&Arc<dyn MainThreadRunner>>,
    ) -> Vec<ScreenRect> {
        // Dispatch to the AppKit main thread in production so NSScreen.visibleFrame
        // accurately accounts for Dock, notch, and secondary menu bars (anchored at screens[0]).
        if let Some(frames) = run_on_main_thread_sync(main_thread, || {
            let Some(mtm) = MainThreadMarker::new() else {
                return Vec::new();
            };
            let screens = NSScreen::screens(mtm);
            if screens.is_empty() {
                return Vec::new();
            }
            let primary_height = screens.objectAtIndex(0).frame().size.height;
            let mut out = Vec::with_capacity(screens.len());
            for screen in screens.iter() {
                let vf = screen.visibleFrame();
                out.push(appkit_visible_frame_to_quartz(
                    ScreenRect {
                        x: vf.origin.x,
                        y: vf.origin.y,
                        width: vf.size.width,
                        height: vf.size.height,
                    },
                    primary_height,
                ));
            }
            out
        }) {
            if !frames.is_empty() {
                return frames;
            }
        }

        // Headless/non-Tauri fallback when no AppKit main runloop is available.
        let main_id = CGMainDisplayID();
        let mut ids: [CGDirectDisplayID; 16] = [0; 16];
        let mut count: u32 = 0;
        let err = unsafe { CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut count) };
        if err.0 != 0 || count == 0 {
            let b = CGDisplayBounds(main_id);
            return vec![ScreenRect {
                x: b.origin.x,
                y: b.origin.y + FALLBACK_MENU_BAR_HEIGHT,
                width: b.size.width,
                height: (b.size.height - FALLBACK_MENU_BAR_HEIGHT).max(100.0),
            }];
        }

        ids[..(count as usize).min(16)]
            .iter()
            .map(|&id| {
                let b = CGDisplayBounds(id);
                let top_inset = if id == main_id {
                    FALLBACK_MENU_BAR_HEIGHT
                } else {
                    0.0
                };
                ScreenRect {
                    x: b.origin.x,
                    y: b.origin.y + top_inset,
                    width: b.size.width,
                    height: (b.size.height - top_inset).max(100.0),
                }
            })
            .collect()
    }

    pub fn focus(target: &WindowTarget) -> Result<String, OsToolError> {
        let (app, win, app_label) = resolve_target_window(target)?;
        let _ = ax_perform(&win, "AXRaise");
        let _ = activate_running_app(&app);
        let title = ax_window_title(&win);
        Ok(if title.is_empty() {
            app_label
        } else {
            format!("{app_label} ({title})")
        })
    }

    pub fn snap(
        target: &WindowTarget,
        preset: SnapPreset,
        main_thread: Option<&Arc<dyn MainThreadRunner>>,
    ) -> Result<String, OsToolError> {
        let (app, win, app_label) = resolve_target_window(target)?;
        let current_bounds = ax_window_bounds(&win);
        let displays = active_display_visible_frames_quartz(main_thread);
        let display = select_display_for_window(&displays, current_bounds).ok_or_else(|| {
            OsToolError::Execution("no active display available for window snapping".to_string())
        })?;
        let target_bounds = compute_snap_rect(display, preset);
        ax_set_window_bounds(&win, target_bounds)?;
        let _ = activate_running_app(&app);
        Ok(app_label)
    }

    pub fn move_resize(target: &WindowTarget, bounds: ScreenRect) -> Result<String, OsToolError> {
        if bounds.width <= 0.0 || bounds.height <= 0.0 {
            return Err(OsToolError::InvalidInput(
                "window width and height must be positive".to_string(),
            ));
        }
        let (app, win, app_label) = resolve_target_window(target)?;
        ax_set_window_bounds(&win, bounds)?;
        let _ = activate_running_app(&app);
        Ok(app_label)
    }

    pub fn set_minimized(target: &WindowTarget, minimized: bool) -> Result<String, OsToolError> {
        let (_app, win, app_label) = resolve_target_window(target)?;
        let bool_cf: &CFType = CFBoolean::new(minimized).as_ref();
        ax_set_attribute(&win, "AXMinimized", bool_cf)?;
        Ok(app_label)
    }

    pub fn close(target: &WindowTarget) -> Result<String, OsToolError> {
        let (_app, win, app_label) = resolve_target_window(target)?;
        let close_btn_cf = ax_copy_attribute(&win, "AXCloseButton").map_err(|_| {
            OsToolError::Execution(format!("window for '{app_label}' has no close button"))
        })?;
        let close_btn = close_btn_cf.downcast_ref::<AXUIElement>().ok_or_else(|| {
            OsToolError::Execution("AXCloseButton is not an AXUIElement".to_string())
        })?;
        ax_perform(close_btn, "AXPress")?;
        Ok(app_label)
    }

    pub fn toggle_fullscreen(target: &WindowTarget) -> Result<(String, bool), OsToolError> {
        let (_app, win, app_label) = resolve_target_window(target)?;
        let currently_fs = ax_copy_attribute(&win, "AXFullScreen")
            .ok()
            .and_then(|v| v.downcast_ref::<CFBoolean>().map(|b| b.as_bool()))
            .unwrap_or(false);
        let next_fs = !currently_fs;
        let next_cf: &CFType = CFBoolean::new(next_fs).as_ref();
        ax_set_attribute(&win, "AXFullScreen", next_cf)?;
        Ok((app_label, next_fs))
    }

    pub fn spaces_view(view: SpacesView) -> Result<SpacesView, OsToolError> {
        // ADR-0004: try direct launcher first, then fall back automatically to public AppleScript/open.
        let primary = match view {
            SpacesView::MissionControl => run_checked_command(
                "/usr/bin/open",
                &["-a", "Mission Control"],
                "Mission Control failed",
            ),
            SpacesView::Desktop => run_checked_command(
                "/usr/bin/open",
                &["-b", "com.apple.exposelauncher", "--args", "1"],
                "Show Desktop launcher failed",
            )
            .or_else(|_| {
                run_checked_command(
                    "/usr/bin/osascript",
                    &["-e", r#"tell application "System Events" to key code 103"#],
                    "Show Desktop fallback failed",
                )
            }),
            SpacesView::AppExpose => run_checked_command(
                "/usr/bin/open",
                &["-b", "com.apple.exposelauncher", "--args", "2"],
                "App Expose launcher failed",
            )
            .or_else(|_| {
                run_checked_command(
                    "/usr/bin/osascript",
                    &[
                        "-e",
                        r#"tell application "System Events" to key code 125 using control down"#,
                    ],
                    "App Expose fallback failed",
                )
            }),
        };
        primary?;
        Ok(view)
    }

    pub fn stage_manager(enabled: bool) -> Result<bool, OsToolError> {
        // ADR-0004: defaults write on WindowManager with public Shortcuts fallback.
        let val = if enabled { "true" } else { "false" };
        run_checked_command(
            "/usr/bin/defaults",
            &[
                "write",
                "com.apple.WindowManager",
                "GloballyEnabled",
                "-bool",
                val,
            ],
            "defaults write Stage Manager failed",
        )
        .or_else(|_| {
            run_checked_command(
                "/usr/bin/shortcuts",
                &["run", "Toggle Stage Manager"],
                "Shortcuts Stage Manager fallback failed",
            )
        })?;
        Ok(enabled)
    }

    pub fn tile_two_up(
        primary_app: &str,
        secondary_app: &str,
        main_thread: Option<&Arc<dyn MainThreadRunner>>,
    ) -> Result<(String, String), OsToolError> {
        if primary_app.trim().is_empty() || secondary_app.trim().is_empty() {
            return Err(OsToolError::InvalidInput(
                "primary and secondary app names are required for two-up tiling".to_string(),
            ));
        }
        let left = snap(
            &WindowTarget {
                app_name: Some(primary_app.to_string()),
                window_title: None,
            },
            SnapPreset::LeftHalf,
            main_thread,
        )?;
        let right = snap(
            &WindowTarget {
                app_name: Some(secondary_app.to_string()),
                window_title: None,
            },
            SnapPreset::RightHalf,
            main_thread,
        )?;
        Ok((left, right))
    }

    fn ax_children(el: &AXUIElement) -> Vec<CFRetained<AXUIElement>> {
        let mut out = Vec::new();
        let Ok(cf) = ax_copy_attribute(el, "AXChildren") else {
            return out;
        };
        let Some(arr) = cf.downcast_ref::<CFArray>() else {
            return out;
        };
        for idx in 0..arr.len() {
            let raw = unsafe { arr.as_opaque().value_at_index(idx as CFIndex) };
            if raw.is_null() {
                continue;
            }
            if let Some(child) = (unsafe { &*(raw as *const CFType) }).downcast_ref::<AXUIElement>()
            {
                out.push(unsafe { CFRetained::retain(NonNull::from(child)) });
            }
        }
        out
    }

    fn ax_role(el: &AXUIElement) -> String {
        ax_copy_attribute(el, "AXRole")
            .ok()
            .and_then(|v| v.downcast_ref::<CFString>().map(|s| s.to_string()))
            .unwrap_or_default()
    }

    fn find_menu_child(parent: &AXUIElement, title: &str) -> Option<CFRetained<AXUIElement>> {
        let target = title.trim().to_lowercase();
        ax_children(parent).into_iter().find(|child| {
            ax_window_title(child).trim().to_lowercase() == target
        })
    }

    fn click_menu_bar_item_ax(app_name: Option<&str>, menu_path: &[String]) -> Result<String, OsToolError> {
        require_accessibility_trusted()?;
        let app = resolve_target_running_app(app_name)?;
        let pid = app.processIdentifier();
        let app_label = app
            .localizedName()
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("pid {pid}"));
        let ax_app = unsafe { AXUIElement::new_application(pid) };
        let _ = unsafe { ax_app.set_messaging_timeout(AX_TIMEOUT_SECS) };

        let menu_bar_cf = ax_copy_attribute(&ax_app, "AXMenuBar")
            .map_err(|err| OsToolError::Execution(format!("AXMenuBar unavailable for {app_label}: {err:?}")))?;
        let menu_bar = menu_bar_cf
            .downcast_ref::<AXUIElement>()
            .ok_or_else(|| OsToolError::Execution("AXMenuBar is not an AXUIElement".to_string()))?;

        let mut current = find_menu_child(menu_bar, &menu_path[0]).ok_or_else(|| {
            OsToolError::Execution(format!(
                "menu bar item '{}' not found in {app_label}",
                menu_path[0]
            ))
        })?;

        for segment in &menu_path[1..] {
            let children = ax_children(&current);
            let container = children
                .into_iter()
                .find(|child| ax_role(child) == "AXMenu")
                .ok_or_else(|| {
                    OsToolError::Execution(format!(
                        "AXMenu submenu missing while navigating to '{segment}'"
                    ))
                })?;
            current = find_menu_child(&container, segment).ok_or_else(|| {
                OsToolError::Execution(format!("menu item '{segment}' not found in {app_label}"))
            })?;
        }

        ax_perform(&current, "AXPress")?;
        Ok(app_label)
    }

    pub fn click_menu_bar_item(
        app_name: Option<&str>,
        menu_path: &[String],
    ) -> Result<String, OsToolError> {
        let primary_err = match click_menu_bar_item_ax(app_name, menu_path) {
            Ok(app_label) => return Ok(app_label),
            Err(err @ OsToolError::PermissionDenied(_)) => return Err(err),
            Err(err) => err,
        };
        let target_app = app_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                OsToolError::Execution(format!(
                    "{primary_err}; no app_name was provided for AppleScript fallback"
                ))
            })?;
        let mut argv: Vec<&str> = Vec::with_capacity(menu_path.len() + 1);
        argv.push(target_app);
        for seg in menu_path {
            argv.push(seg.as_str());
        }
        let script = r#"on run argv
set procName to item 1 of argv
tell application "System Events"
    tell process procName
        set curItem to menu bar item (item 2 of argv) of menu bar 1
        repeat with idx from 3 to (count of argv)
            set segName to item idx of argv
            set curItem to menu item segName of menu 1 of curItem
        end repeat
        click curItem
    end tell
end tell
return procName
end run"#;
        run_osascript(script, &argv, "click menu bar item via System Events").map_err(
            |fallback_err| {
                OsToolError::Execution(format!(
                    "{primary_err}; AppleScript fallback failed: {fallback_err}"
                ))
            },
        )
    }
}

impl WindowManagerAdapter for MacOsWindowManager {
    #[cfg(target_os = "macos")]
    fn list_windows(&self, app_name: Option<&str>) -> Result<Vec<WindowInfo>, OsToolError> {
        imp::list_windows_cg(app_name)
    }

    #[cfg(not(target_os = "macos"))]
    fn list_windows(&self, _app_name: Option<&str>) -> Result<Vec<WindowInfo>, OsToolError> {
        Err(OsToolError::Execution(
            "Window management is only supported on macOS".to_string(),
        ))
    }

    #[cfg(target_os = "macos")]
    fn focus_window(&self, target: &WindowTarget) -> Result<String, OsToolError> {
        imp::focus(target)
    }

    #[cfg(not(target_os = "macos"))]
    fn focus_window(&self, _target: &WindowTarget) -> Result<String, OsToolError> {
        Err(OsToolError::Execution(
            "Window management is only supported on macOS".to_string(),
        ))
    }

    #[cfg(target_os = "macos")]
    fn snap_window(
        &self,
        target: &WindowTarget,
        preset: SnapPreset,
    ) -> Result<String, OsToolError> {
        imp::snap(target, preset, self.main_thread.as_ref())
    }

    #[cfg(not(target_os = "macos"))]
    fn snap_window(
        &self,
        _target: &WindowTarget,
        _preset: SnapPreset,
    ) -> Result<String, OsToolError> {
        Err(OsToolError::Execution(
            "Window management is only supported on macOS".to_string(),
        ))
    }

    #[cfg(target_os = "macos")]
    fn move_resize_window(
        &self,
        target: &WindowTarget,
        bounds: ScreenRect,
    ) -> Result<String, OsToolError> {
        imp::move_resize(target, bounds)
    }

    #[cfg(not(target_os = "macos"))]
    fn move_resize_window(
        &self,
        _target: &WindowTarget,
        _bounds: ScreenRect,
    ) -> Result<String, OsToolError> {
        Err(OsToolError::Execution(
            "Window management is only supported on macOS".to_string(),
        ))
    }

    #[cfg(target_os = "macos")]
    fn tile_two_up(
        &self,
        primary_app: &str,
        secondary_app: &str,
    ) -> Result<(String, String), OsToolError> {
        imp::tile_two_up(primary_app, secondary_app, self.main_thread.as_ref())
    }

    #[cfg(not(target_os = "macos"))]
    fn tile_two_up(
        &self,
        _primary_app: &str,
        _secondary_app: &str,
    ) -> Result<(String, String), OsToolError> {
        Err(OsToolError::Execution(
            "Window management is only supported on macOS".to_string(),
        ))
    }

    #[cfg(target_os = "macos")]
    fn set_minimized(
        &self,
        target: &WindowTarget,
        minimized: bool,
    ) -> Result<String, OsToolError> {
        imp::set_minimized(target, minimized)
    }

    #[cfg(not(target_os = "macos"))]
    fn set_minimized(
        &self,
        _target: &WindowTarget,
        _minimized: bool,
    ) -> Result<String, OsToolError> {
        Err(OsToolError::Execution(
            "Window management is only supported on macOS".to_string(),
        ))
    }

    #[cfg(target_os = "macos")]
    fn close_window(&self, target: &WindowTarget) -> Result<String, OsToolError> {
        imp::close(target)
    }

    #[cfg(not(target_os = "macos"))]
    fn close_window(&self, _target: &WindowTarget) -> Result<String, OsToolError> {
        Err(OsToolError::Execution(
            "Window management is only supported on macOS".to_string(),
        ))
    }

    #[cfg(target_os = "macos")]
    fn toggle_fullscreen(&self, target: &WindowTarget) -> Result<(String, bool), OsToolError> {
        imp::toggle_fullscreen(target)
    }

    #[cfg(not(target_os = "macos"))]
    fn toggle_fullscreen(&self, _target: &WindowTarget) -> Result<(String, bool), OsToolError> {
        Err(OsToolError::Execution(
            "Window management is only supported on macOS".to_string(),
        ))
    }

    #[cfg(target_os = "macos")]
    fn trigger_spaces_view(&self, view: SpacesView) -> Result<SpacesView, OsToolError> {
        imp::spaces_view(view)
    }

    #[cfg(not(target_os = "macos"))]
    fn trigger_spaces_view(&self, _view: SpacesView) -> Result<SpacesView, OsToolError> {
        Err(OsToolError::Execution(
            "Window management is only supported on macOS".to_string(),
        ))
    }

    #[cfg(target_os = "macos")]
    fn set_stage_manager(&self, enabled: bool) -> Result<bool, OsToolError> {
        imp::stage_manager(enabled)
    }

    #[cfg(not(target_os = "macos"))]
    fn set_stage_manager(&self, _enabled: bool) -> Result<bool, OsToolError> {
        Err(OsToolError::Execution(
            "Window management is only supported on macOS".to_string(),
        ))
    }

    #[cfg(target_os = "macos")]
    fn click_menu_bar_item(
        &self,
        app_name: Option<&str>,
        menu_path: &[String],
    ) -> Result<String, OsToolError> {
        if menu_path.len() < 2 {
            return Err(OsToolError::InvalidInput(
                "menu_path requires at least 2 segments".to_string(),
            ));
        }
        imp::click_menu_bar_item(app_name, menu_path)
    }

    #[cfg(not(target_os = "macos"))]
    fn click_menu_bar_item(
        &self,
        _app_name: Option<&str>,
        _menu_path: &[String],
    ) -> Result<String, OsToolError> {
        Err(OsToolError::Execution(
            "Window management is only supported on macOS".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct RecordingRunner(AtomicUsize);
    impl MainThreadRunner for RecordingRunner {
        fn dispatch(&self, task: Box<dyn FnOnce() + Send + 'static>) -> Result<(), String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            task();
            Ok(())
        }
    }

    #[test]
    fn appkit_to_quartz_flip_anchors_at_primary_screen_zero_and_handles_negative_origins() {
        let primary = appkit_visible_frame_to_quartz(
            ScreenRect {
                x: 0.0,
                y: 70.0,
                width: 1440.0,
                height: 805.0,
            },
            900.0,
        );
        assert_eq!(primary.x, 0.0);
        assert_eq!(primary.y, 25.0);
        assert_eq!(primary.width, 1440.0);
        assert_eq!(primary.height, 805.0);

        let external = appkit_visible_frame_to_quartz(
            ScreenRect {
                x: -1920.0,
                y: 900.0,
                width: 1920.0,
                height: 1080.0,
            },
            900.0,
        );
        assert_eq!(external.x, -1920.0);
        assert_eq!(external.y, -1080.0);
    }

    #[test]
    fn compute_snap_rect_and_display_selection_handle_all_presets_and_multi_display() {
        let primary = ScreenRect {
            x: 0.0,
            y: 25.0,
            width: 1440.0,
            height: 875.0,
        };
        let secondary = ScreenRect {
            x: -1920.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        };

        let left = compute_snap_rect(primary, SnapPreset::LeftHalf);
        assert_eq!(left.x, 0.0);
        assert_eq!(left.y, 25.0);
        assert_eq!(left.width, 720.0);
        assert_eq!(left.height, 875.0);

        let right = compute_snap_rect(primary, SnapPreset::RightHalf);
        assert_eq!(right.x, 720.0);
        assert_eq!(right.width, 720.0);

        let tl = compute_snap_rect(secondary, SnapPreset::TopLeft);
        assert_eq!(tl.x, -1920.0);
        assert_eq!(tl.y, 0.0);
        assert_eq!(tl.width, 960.0);
        assert_eq!(tl.height, 540.0);

        let br = compute_snap_rect(secondary, SnapPreset::BottomRight);
        assert_eq!(br.x, -960.0);
        assert_eq!(br.y, 540.0);
        assert_eq!(br.width, 960.0);
        assert_eq!(br.height, 540.0);

        assert_eq!(compute_snap_rect(primary, SnapPreset::Maximize), primary);
        let centered = compute_snap_rect(primary, SnapPreset::Center);
        assert!(centered.width < primary.width && centered.height < primary.height);
        assert!(centered.x > primary.x && centered.y > primary.y);

        let displays = [primary, secondary];
        let win_on_sec = ScreenRect {
            x: -1200.0,
            y: 200.0,
            width: 600.0,
            height: 400.0,
        };
        assert_eq!(
            select_display_for_window(&displays, Some(win_on_sec)),
            Some(secondary)
        );
        assert_eq!(select_display_for_window(&displays, None), Some(primary));
    }

    #[test]
    fn match_window_title_index_errors_instead_of_falling_back_when_no_title_matches() {
        let titles = ["Inbox - Mail", "Downloads"];
        assert_eq!(match_window_title_index(&titles, "downloads"), Some(1));
        assert_eq!(match_window_title_index(&titles, "Settings"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_window_manager_lists_windows_and_dispatches_display_lookup_via_main_thread_runner() {
        let mgr = MacOsWindowManager::default();
        let windows = mgr.list_windows(None).expect("CGWindowListCopyWindowInfo");
        let runner = Arc::new(RecordingRunner(AtomicUsize::new(0)));
        let runner_dyn: Arc<dyn MainThreadRunner> = runner.clone();
        let displays = imp::active_display_visible_frames_quartz(Some(&runner_dyn));
        assert!(!displays.is_empty());
        if objc2::MainThreadMarker::new().is_none() {
            assert_eq!(runner.0.load(Ordering::SeqCst), 1);
        }
        let _ = windows.len();
    }

    #[test]
    fn tile_layout_presets_and_menu_path_validation() {
        assert_eq!(
            tile_layout_presets("three_up", 3).unwrap(),
            vec![
                SnapPreset::LeftHalf,
                SnapPreset::TopRight,
                SnapPreset::BottomRight
            ]
        );
        assert_eq!(
            tile_layout_presets("corners", 4).unwrap(),
            vec![
                SnapPreset::TopLeft,
                SnapPreset::TopRight,
                SnapPreset::BottomLeft,
                SnapPreset::BottomRight
            ]
        );
        assert!(tile_layout_presets("three_up", 1).is_err());
        assert!(tile_layout_presets("three_up", 4).is_err());
        assert!(tile_layout_presets("hex", 2).is_err());

        assert_eq!(
            parse_menu_path(Some("File > Export"), &[]).unwrap(),
            vec!["File", "Export"]
        );
        assert_eq!(
            parse_menu_path(None, &[" File ".into(), "Export As PDF…".into()]).unwrap(),
            vec!["File", "Export As PDF…"]
        );
        assert!(parse_menu_path(Some("File"), &[]).is_err());
        assert!(parse_menu_path(None, &["File".into(), "Bad\0Item".into()]).is_err());
    }
}
