use super::apps::{AppManagerAdapter, MacOsAppManager};
use super::media::is_password_manager_bundle;
use super::secure_input::{MacOsSecureInputGuard, SecureInputGuard, SecureInputState};
use super::windows::ScreenRect;
use super::{MainThreadRunner, OsToolError};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const MAX_AX_DEPTH: usize = 12;
pub const MAX_AX_ELEMENTS: usize = 250;
pub const AX_MESSAGING_TIMEOUT_SECS: f32 = 0.75;
pub const SCREEN_RECORDING_REAUTH_CODE: i64 = -3801;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AxElementNode {
    pub element_id: String,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subrole: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    pub enabled: bool,
    pub focused: bool,
    pub is_text_input: bool,
    pub is_secure: bool,
    pub bounds: ScreenRect,
    pub depth: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AxTreeSnapshot {
    pub snapshot_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused_element_id: Option<String>,
    pub focused_text_input: bool,
    pub truncated: bool,
    pub elements: Vec<AxElementNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenCaptureMetadata {
    pub display_id: u32,
    pub display_origin_x: f64,
    pub display_origin_y: f64,
    pub logical_width: f64,
    pub logical_height: f64,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub backing_scale_factor: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frontmost_bundle_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenCaptureFrame {
    pub png_base64: String,
    pub mime_type: String,
    pub metadata: ScreenCaptureMetadata,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RawAxNode {
    pub role: String,
    pub subrole: Option<String>,
    pub role_description: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub value: Option<String>,
    pub enabled: bool,
    pub focused: bool,
    pub visible: bool,
    pub bounds: Option<ScreenRect>,
    pub depth: usize,
    pub has_actions: bool,
}

pub fn is_secure_ax_field(
    role: &str,
    subrole: Option<&str>,
    role_description: Option<&str>,
) -> bool {
    let role_lower = role.trim().to_ascii_lowercase();
    if role_lower == "axsecuretextfield" {
        return true;
    }
    if subrole
        .map(str::trim)
        .is_some_and(|s| s.eq_ignore_ascii_case("AXSecureTextField"))
    {
        return true;
    }
    if role_description
        .map(|s| s.trim().to_ascii_lowercase())
        .is_some_and(|d| d.contains("secure text") || d.contains("password"))
    {
        return true;
    }
    false
}

pub fn is_text_input_role(role: &str, subrole: Option<&str>) -> bool {
    if is_secure_ax_field(role, subrole, None) {
        return true;
    }
    matches!(
        role.trim(),
        "AXTextField" | "AXTextArea" | "AXSearchField" | "AXComboBox" | "AXSecureTextField"
    ) || matches!(
        subrole.map(str::trim),
        Some("AXSecureTextField" | "AXSearchField")
    )
}

pub fn is_interactive_ax_role(role: &str) -> bool {
    matches!(
        role.trim(),
        "AXButton"
            | "AXLink"
            | "AXTextField"
            | "AXTextArea"
            | "AXSearchField"
            | "AXComboBox"
            | "AXSecureTextField"
            | "AXCheckBox"
            | "AXRadioButton"
            | "AXPopUpButton"
            | "AXMenuButton"
            | "AXMenuItem"
            | "AXMenuBarItem"
            | "AXTab"
            | "AXSlider"
            | "AXIncrementor"
            | "AXSwitch"
            | "AXDisclosureTriangle"
            | "AXOutlineRow"
            | "AXRow"
            | "AXCell"
            | "AXColorWell"
            | "AXSegmentedControl"
            | "AXToolbarButton"
    )
}

fn non_empty_trimmed(opt: Option<String>) -> Option<String> {
    opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn sanitize_raw_node(raw: RawAxNode, element_id: String) -> Option<AxElementNode> {
    let bounds = raw.bounds?;
    if !raw.visible
        || !bounds.x.is_finite()
        || !bounds.y.is_finite()
        || !bounds.width.is_finite()
        || !bounds.height.is_finite()
        || bounds.width <= 0.0
        || bounds.height <= 0.0
    {
        return None;
    }
    let role = raw.role.trim().to_string();
    let subrole = non_empty_trimmed(raw.subrole);
    let role_desc = non_empty_trimmed(raw.role_description);
    let is_secure = is_secure_ax_field(&role, subrole.as_deref(), role_desc.as_deref());
    let is_text_input = is_text_input_role(&role, subrole.as_deref());
    let title = non_empty_trimmed(raw.title);
    let description = non_empty_trimmed(raw.description);
    // Deterministic Screen Privacy: NEVER leak AXSecureTextField values out of Rust.
    let value = if is_secure {
        None
    } else {
        non_empty_trimmed(raw.value)
    };
    let label = title
        .clone()
        .or_else(|| description.clone())
        .or_else(|| (!is_secure).then(|| value.clone()).flatten())
        .or(role_desc)
        .unwrap_or_else(|| role.clone());

    Some(AxElementNode {
        element_id,
        role,
        subrole,
        title,
        description,
        label,
        value,
        enabled: raw.enabled,
        focused: raw.focused,
        is_text_input,
        is_secure,
        bounds,
        depth: raw.depth,
    })
}

pub fn prune_and_assign_ax_tree(
    raw_nodes: Vec<RawAxNode>,
    max_depth: usize,
    max_elements: usize,
    snapshot_id: u64,
    app_name: Option<String>,
    bundle_id: Option<String>,
    pid: Option<i32>,
) -> AxTreeSnapshot {
    let depth_cap = max_depth.clamp(1, MAX_AX_DEPTH);
    let element_cap = max_elements.clamp(1, MAX_AX_ELEMENTS);
    let mut elements = Vec::with_capacity(raw_nodes.len().min(element_cap));
    let mut focused_element_id = None;
    let mut focused_text_input = false;
    let mut truncated = false;

    for raw in raw_nodes {
        if raw.depth > depth_cap {
            truncated = true;
            continue;
        }
        let is_secure = is_secure_ax_field(
            &raw.role,
            raw.subrole.as_deref(),
            raw.role_description.as_deref(),
        );
        let is_text = is_text_input_role(&raw.role, raw.subrole.as_deref());
        let is_named_action = raw.has_actions
            && (raw.title.as_deref().is_some_and(|s| !s.trim().is_empty())
                || raw
                    .description
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty()));
        if !raw.focused
            && !is_secure
            && !is_text
            && !is_interactive_ax_role(&raw.role)
            && !is_named_action
        {
            continue;
        }
        if raw.focused && is_text {
            focused_text_input = true;
        }
        if elements.len() >= element_cap {
            truncated = true;
            continue;
        }
        let next_id = format!("e{}", elements.len() + 1);
        if let Some(node) = sanitize_raw_node(raw, next_id) {
            if node.focused {
                focused_element_id = Some(node.element_id.clone());
                if node.is_text_input {
                    focused_text_input = true;
                }
            }
            elements.push(node);
        }
    }

    AxTreeSnapshot {
        snapshot_id,
        app_name,
        bundle_id,
        pid,
        focused_element_id,
        focused_text_input,
        truncated,
        elements,
    }
}

/// Resolves an AX Element ID from the captured snapshot directly to its Quartz
/// top-left logical center `(AXPosition + AXSize / 2)`, matching `enigo` 1:1.
pub fn resolve_ax_element_center(
    snapshot: &AxTreeSnapshot,
    element_id: &str,
) -> Result<(i32, i32, AxElementNode), OsToolError> {
    let needle = element_id.trim();
    if needle.is_empty() {
        return Err(OsToolError::InvalidInput(
            "element_id cannot be empty".to_string(),
        ));
    }
    let node = snapshot
        .elements
        .iter()
        .find(|el| el.element_id == needle)
        .cloned()
        .ok_or_else(|| {
            OsToolError::InvalidInput(format!(
                "unknown AX element_id '{needle}' in current snapshot; recapture AX tree first"
            ))
        })?;
    let cx = (node.bounds.x + node.bounds.width / 2.0).round() as i32;
    let cy = (node.bounds.y + node.bounds.height / 2.0).round() as i32;
    Ok((cx, cy, node))
}

/// Converts raw screenshot pixel coordinates `(px_x, px_y)` to global Quartz logical
/// points for `enigo`, using the captured display's backing scale factor and Quartz origin
/// (supporting mixed-DPI and negative secondary display coordinates).
pub fn resolve_screenshot_coords_to_quartz(
    px_x: f64,
    px_y: f64,
    meta: &ScreenCaptureMetadata,
) -> Result<(i32, i32), OsToolError> {
    if !px_x.is_finite() || !px_y.is_finite() || px_x < 0.0 || px_y < 0.0 {
        return Err(OsToolError::InvalidInput(
            "screenshot coordinates must be finite non-negative numbers".to_string(),
        ));
    }
    let scale_x = if meta.logical_width > 0.0 && meta.pixel_width > 0 {
        f64::from(meta.pixel_width) / meta.logical_width
    } else if meta.backing_scale_factor.is_finite() && meta.backing_scale_factor > 0.0 {
        meta.backing_scale_factor
    } else {
        1.0
    };
    let scale_y = if meta.logical_height > 0.0 && meta.pixel_height > 0 {
        f64::from(meta.pixel_height) / meta.logical_height
    } else if meta.backing_scale_factor.is_finite() && meta.backing_scale_factor > 0.0 {
        meta.backing_scale_factor
    } else {
        1.0
    };
    let gx = (meta.display_origin_x + (px_x / scale_x)).round() as i32;
    let gy = (meta.display_origin_y + (px_y / scale_y)).round() as i32;
    Ok((gx, gy))
}

pub fn is_electron_bundle_or_name(bundle_id: Option<&str>, app_name: Option<&str>) -> bool {
    let bid = bundle_id.unwrap_or_default().trim().to_ascii_lowercase();
    let name = app_name.unwrap_or_default().trim().to_ascii_lowercase();
    const ELECTRON_BUNDLES: &[&str] = &[
        "com.microsoft.vscode",
        "com.todesktop.230313mzl4w4u92", // Cursor
        "com.tinyspeck.slackmacgap",
        "com.hnc.discord",
        "notion.id",
        "md.obsidian",
        "com.figma.desktop",
        "com.postmanlabs.mac",
        "com.spotify.client",
        "com.github.electron",
    ];
    if ELECTRON_BUNDLES
        .iter()
        .any(|known| bid == *known || bid.starts_with(&format!("{known}.")))
    {
        return true;
    }
    matches!(
        name.as_str(),
        "visual studio code" | "code" | "cursor" | "slack" | "discord" | "notion" | "obsidian"
    )
}

pub fn is_chromium_bundle_or_name(bundle_id: Option<&str>, app_name: Option<&str>) -> bool {
    let bid = bundle_id.unwrap_or_default().trim().to_ascii_lowercase();
    let name = app_name.unwrap_or_default().trim().to_ascii_lowercase();
    const CHROMIUM_BUNDLES: &[&str] = &[
        "com.google.chrome",
        "company.thebrowser.browser",
        "com.microsoft.edgemac",
        "com.brave.browser",
        "com.vivaldi.vivaldi",
        "org.chromium.chromium",
    ];
    if CHROMIUM_BUNDLES
        .iter()
        .any(|known| bid == *known || bid.starts_with(&format!("{known}.")))
    {
        return true;
    }
    matches!(
        name.as_str(),
        "google chrome" | "chrome" | "arc" | "microsoft edge" | "brave browser" | "chromium"
    )
}

pub fn is_screen_recording_reauth_error(code: Option<i64>, message: &str) -> bool {
    if code == Some(SCREEN_RECORDING_REAUTH_CODE) {
        return true;
    }
    let lower = message.to_ascii_lowercase();
    lower.contains("-3801") || lower.contains("declined tcc") || lower.contains("declined tccs")
}

pub fn screen_recording_reauth_message(ar: bool) -> String {
    if ar {
        "انتهى أو تم رفض إذن تسجيل الشاشة في macOS 15 (الرمز -3801). يطلب macOS إعادة الموافقة شهريًا — يرجى فتح إعدادات النظام > الخصوصية والأمان > تسجيل الشاشة وإعادة تفعيل ULTRON ثم المحاولة مرة أخرى.".to_string()
    } else {
        "Screen Recording permission was declined or expired on macOS 15 (SCStreamErrorDomain -3801). macOS 15 requires monthly re-authorization — open System Settings > Privacy & Security > Screen Recording, re-enable ULTRON, and try again.".to_string()
    }
}

pub fn secure_input_blocked_message(
    state: &SecureInputState,
    holder_pid: Option<i32>,
    ar: bool,
) -> String {
    match state {
        SecureInputState::SecureEventInputActive => {
            if let Some(pid) = holder_pid {
                if ar {
                    format!(
                        "تم إيقاف التقاط الشاشة والإدخال لحماية الخصوصية لأن الإدخال الآمن (Secure Event Input) نشط حاليًا بواسطة العملية PID {pid} (مثل نافذة Terminal مع Secure Keyboard Entry أو حقل كلمة مرور في المتصفح). أغلق ذلك الحقل أو أوقف الميزة ثم حاول مرة أخرى."
                    )
                } else {
                    format!(
                        "Screen capture and synthetic typing are paused for privacy because Secure Event Input (IsSecureEventInputEnabled) is active, held by process PID {pid} (for example Terminal Secure Keyboard Entry or a browser password tab). Close or blur that field, then try again."
                    )
                }
            } else if ar {
                "تم إيقاف التقاط الشاشة والإدخال لحماية الخصوصية لأن الإدخال الآمن (Secure Event Input) نشط حاليًا بواسطة تطبيق آخر (مثل Terminal أو علامة تبويب لكلمة المرور في المتصفح). أغلق ذلك الحقل ثم حاول مرة أخرى.".to_string()
            } else {
                "Screen capture and synthetic typing are paused for privacy because Secure Event Input (IsSecureEventInputEnabled) is active in another process (such as Terminal Secure Keyboard Entry or a browser password tab). Close or blur that field, then try again.".to_string()
            }
        }
        SecureInputState::SecureTextFieldFocused => {
            if ar {
                "تم إيقاف الإدخال والتصوير لحماية الخصوصية لأن التركيز حاليًا على حقل كلمة مرور (AXSecureTextField).".to_string()
            } else {
                "Screen capture and synthetic typing are paused for privacy because a secure password field (AXSecureTextField) is currently focused.".to_string()
            }
        }
        SecureInputState::Clear => String::new(),
    }
}

pub fn password_manager_blocked_message(bundle_id: &str, ar: bool) -> String {
    if ar {
        format!(
            "تم رفض التقاط الشاشة لحماية الخصوصية لأن مدير كلمات المرور ({bundle_id}) هو التطبيق النشط حاليًا."
        )
    } else {
        format!(
            "Screen capture was refused for privacy because a password manager ({bundle_id}) is currently frontmost."
        )
    }
}

pub trait AxTreeAdapter: Send + Sync {
    fn extract_frontmost_ax_tree(
        &self,
        max_depth: usize,
        max_elements: usize,
    ) -> Result<AxTreeSnapshot, OsToolError>;
    fn hit_test_element(&self, x: f64, y: f64) -> Result<Option<AxElementNode>, OsToolError>;
    fn focused_element(&self) -> Result<Option<AxElementNode>, OsToolError>;
    fn capture_screen_for_computer_use(&self, ar: bool) -> Result<ScreenCaptureFrame, OsToolError>;
}

pub struct MacOsAxTreeAdapter {
    snapshot_counter: AtomicU64,
    #[cfg(target_os = "macos")]
    electron_enabled_pids: Mutex<HashSet<i32>>,
    #[cfg(target_os = "macos")]
    chromium_enabled_pids: Mutex<HashSet<i32>>,
    #[cfg(not(target_os = "macos"))]
    _unused_session_state: Mutex<HashSet<i32>>,
    secure_input: Arc<dyn SecureInputGuard>,
    apps: Arc<dyn AppManagerAdapter>,
}

impl Default for MacOsAxTreeAdapter {
    fn default() -> Self {
        Self::new(None)
    }
}

impl MacOsAxTreeAdapter {
    pub fn new(main_thread: Option<Arc<dyn MainThreadRunner>>) -> Self {
        Self {
            snapshot_counter: AtomicU64::new(1),
            #[cfg(target_os = "macos")]
            electron_enabled_pids: Mutex::new(HashSet::new()),
            #[cfg(target_os = "macos")]
            chromium_enabled_pids: Mutex::new(HashSet::new()),
            #[cfg(not(target_os = "macos"))]
            _unused_session_state: Mutex::new(HashSet::new()),
            secure_input: Arc::new(MacOsSecureInputGuard::new(main_thread)),
            apps: Arc::new(MacOsAppManager),
        }
    }

    pub fn with_dependencies(
        secure_input: Arc<dyn SecureInputGuard>,
        apps: Arc<dyn AppManagerAdapter>,
    ) -> Self {
        Self {
            snapshot_counter: AtomicU64::new(1),
            #[cfg(target_os = "macos")]
            electron_enabled_pids: Mutex::new(HashSet::new()),
            #[cfg(target_os = "macos")]
            chromium_enabled_pids: Mutex::new(HashSet::new()),
            #[cfg(not(target_os = "macos"))]
            _unused_session_state: Mutex::new(HashSet::new()),
            secure_input,
            apps,
        }
    }

    fn enforce_capture_privacy(&self, ar: bool) -> Result<Option<String>, OsToolError> {
        let frontmost = self.apps.frontmost_app().ok().flatten();
        let frontmost_bundle = frontmost.as_ref().and_then(|app| app.bundle_id.clone());
        if let Some(ref bid) = frontmost_bundle {
            if is_password_manager_bundle(bid) {
                return Err(OsToolError::PermissionDenied(
                    password_manager_blocked_message(bid, ar),
                ));
            }
        }
        #[cfg(target_os = "macos")]
        if let Some(ref app) = frontmost {
            // Wake lazy Electron/Chromium AX tree once per session before checking AXSecureTextField.
            imp::wake_lazy_ax_for_app(
                app.pid,
                app.bundle_id.as_deref(),
                Some(app.name.as_str()),
                &self.electron_enabled_pids,
                &self.chromium_enabled_pids,
            );
        }
        let state = self.secure_input.check();
        if state != SecureInputState::Clear {
            let holder_pid = diagnostic_secure_input_pid();
            return Err(OsToolError::PermissionDenied(secure_input_blocked_message(
                &state, holder_pid, ar,
            )));
        }
        Ok(frontmost_bundle)
    }
}

fn diagnostic_secure_input_pid() -> Option<i32> {
    #[cfg(target_os = "macos")]
    {
        use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
        extern "C" {
            fn CGSessionCopyCurrentDictionary() -> *const CFDictionary;
        }
        let dict_ptr = unsafe { CGSessionCopyCurrentDictionary() };
        if dict_ptr.is_null() {
            return None;
        }
        let dict = unsafe {
            CFRetained::from_raw(core::ptr::NonNull::new_unchecked(
                dict_ptr as *mut CFDictionary,
            ))
        };
        let key = CFString::from_str("kCGSSessionSecureInputPID");
        let raw = unsafe { dict.as_opaque().value((&*key as *const CFString).cast()) };
        if raw.is_null() {
            return None;
        }
        let num = (unsafe { &*(raw as *const CFType) }).downcast_ref::<CFNumber>()?;
        let pid = num.as_i32()?;
        (pid > 0).then_some(pid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use core::ffi::c_void;
    use core::ptr::NonNull;
    use objc2_app_kit::NSWorkspace;
    use objc2_application_services::{
        AXCopyMultipleAttributeOptions, AXError, AXIsProcessTrusted, AXUIElement, AXValue,
        AXValueType,
    };
    use objc2_core_foundation::{
        CFArray, CFBoolean, CFIndex, CFRetained, CFString, CFType, CGPoint, CGSize,
    };

    struct BatchedAttributes {
        role: Option<String>,
        subrole: Option<String>,
        role_description: Option<String>,
        title: Option<String>,
        description: Option<String>,
        value: Option<String>,
        position: Option<CGPoint>,
        size: Option<CGSize>,
        enabled: Option<bool>,
        focused: Option<bool>,
        children: Vec<CFRetained<AXUIElement>>,
    }

    fn copy_children_from_cf(val: &CFType) -> Vec<CFRetained<AXUIElement>> {
        let mut out = Vec::new();
        let Some(arr) = val.downcast_ref::<CFArray>() else {
            return out;
        };
        for idx in 0..arr.len() {
            let raw = unsafe { arr.as_opaque().value_at_index(idx as CFIndex) };
            if raw.is_null() {
                continue;
            }
            if let Some(el) = (unsafe { &*(raw as *const CFType) }).downcast_ref::<AXUIElement>() {
                out.push(unsafe { CFRetained::retain(NonNull::from(el)) });
            }
        }
        out
    }

    fn read_ax_string(val: &CFType) -> Option<String> {
        val.downcast_ref::<CFString>().map(|s| s.to_string())
    }

    fn read_ax_bool(val: &CFType) -> Option<bool> {
        val.downcast_ref::<CFBoolean>().map(|b| b.as_bool())
    }

    fn read_ax_point(val: &CFType) -> Option<CGPoint> {
        let ax_val = val.downcast_ref::<AXValue>()?;
        let mut pt = CGPoint::ZERO;
        let ok = unsafe {
            ax_val.value(
                AXValueType::CGPoint,
                NonNull::from(&mut pt).cast::<c_void>(),
            )
        };
        ok.then_some(pt)
    }

    fn read_ax_size(val: &CFType) -> Option<CGSize> {
        let ax_val = val.downcast_ref::<AXValue>()?;
        let mut sz = CGSize::ZERO;
        let ok = unsafe {
            ax_val.value(
                AXValueType::CGSize,
                NonNull::from(&mut sz).cast::<c_void>(),
            )
        };
        ok.then_some(sz)
    }

    fn copy_multiple_attributes(
        el: &AXUIElement,
        include_children: bool,
    ) -> Result<BatchedAttributes, AXError> {
        let _ = unsafe { el.set_messaging_timeout(AX_MESSAGING_TIMEOUT_SECS) };
        let mut keys: Vec<CFRetained<CFString>> = vec![
            CFString::from_str("AXRole"),
            CFString::from_str("AXSubrole"),
            CFString::from_str("AXRoleDescription"),
            CFString::from_str("AXTitle"),
            CFString::from_str("AXDescription"),
            CFString::from_str("AXValue"),
            CFString::from_str("AXPosition"),
            CFString::from_str("AXSize"),
            CFString::from_str("AXEnabled"),
            CFString::from_str("AXFocused"),
        ];
        if include_children {
            keys.push(CFString::from_str("AXVisibleChildren"));
            keys.push(CFString::from_str("AXChildren"));
        }
        let attr_arr = CFArray::from_retained_objects(&keys);
        let mut values_ptr: *const CFArray = core::ptr::null();
        let err = unsafe {
            el.copy_multiple_attribute_values(
                attr_arr.as_ref(),
                AXCopyMultipleAttributeOptions::empty(),
                NonNull::from(&mut values_ptr),
            )
        };
        if err != AXError::Success || values_ptr.is_null() {
            return Err(if err == AXError::Success {
                AXError::NoValue
            } else {
                err
            });
        }
        let mut out = BatchedAttributes {
            role: None,
            subrole: None,
            role_description: None,
            title: None,
            description: None,
            value: None,
            position: None,
            size: None,
            enabled: None,
            focused: None,
            children: Vec::new(),
        };
        let values_cf =
            unsafe { CFRetained::from_raw(NonNull::new_unchecked(values_ptr as *mut CFArray)) };
        let get_at = |idx: usize| -> Option<&CFType> {
            if idx >= values_cf.len() {
                return None;
            }
            let raw = unsafe { values_cf.as_opaque().value_at_index(idx as CFIndex) };
            if raw.is_null() {
                None
            } else {
                Some(unsafe { &*(raw as *const CFType) })
            }
        };

        out.role = get_at(0).and_then(read_ax_string);
        out.subrole = get_at(1).and_then(read_ax_string);
        out.role_description = get_at(2).and_then(read_ax_string);
        out.title = get_at(3).and_then(read_ax_string);
        out.description = get_at(4).and_then(read_ax_string);
        // Strip password values immediately before storing anywhere.
        let is_secure = is_secure_ax_field(
            out.role.as_deref().unwrap_or_default(),
            out.subrole.as_deref(),
            out.role_description.as_deref(),
        );
        if !is_secure {
            out.value = get_at(5).and_then(read_ax_string);
        }
        out.position = get_at(6).and_then(read_ax_point);
        out.size = get_at(7).and_then(read_ax_size);
        out.enabled = get_at(8).and_then(read_ax_bool);
        out.focused = get_at(9).and_then(read_ax_bool);
        if include_children {
            let visible = get_at(10).map(copy_children_from_cf).unwrap_or_default();
            out.children = if !visible.is_empty() {
                visible
            } else {
                get_at(11).map(copy_children_from_cf).unwrap_or_default()
            };
        }
        Ok(out)
    }

    fn poll_children_briefly(ax_app: &AXUIElement) {
        let key = CFString::from_str("AXChildren");
        for _ in 0..10 {
            let mut raw_ptr: *const CFType = core::ptr::null();
            let err = unsafe { ax_app.copy_attribute_value(&key, NonNull::from(&mut raw_ptr)) };
            if err == AXError::Success && !raw_ptr.is_null() {
                let val =
                    unsafe { CFRetained::from_raw(NonNull::new_unchecked(raw_ptr as *mut CFType)) };
                if val.downcast_ref::<CFArray>().is_some_and(|a| !a.is_empty()) {
                    return;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    pub fn wake_lazy_ax_for_app(
        pid: i32,
        bundle_id: Option<&str>,
        app_name: Option<&str>,
        electron_enabled_pids: &Mutex<HashSet<i32>>,
        chromium_enabled_pids: &Mutex<HashSet<i32>>,
    ) {
        if !unsafe { AXIsProcessTrusted() } {
            return;
        }
        if !is_electron_bundle_or_name(bundle_id, app_name)
            && !is_chromium_bundle_or_name(bundle_id, app_name)
        {
            return;
        }
        let ax_app = unsafe { AXUIElement::new_application(pid) };
        let _ = unsafe { ax_app.set_messaging_timeout(AX_MESSAGING_TIMEOUT_SECS) };
        ensure_lazy_ax_tree_active(
            &ax_app,
            pid,
            bundle_id,
            app_name,
            electron_enabled_pids,
            chromium_enabled_pids,
        );
    }

    fn read_ax_bool_attr(el: &AXUIElement, attr: &str) -> Option<bool> {
        let key = CFString::from_str(attr);
        let mut raw_ptr: *const CFType = core::ptr::null();
        let err = unsafe { el.copy_attribute_value(&key, NonNull::from(&mut raw_ptr)) };
        if err != AXError::Success || raw_ptr.is_null() {
            return None;
        }
        let val = unsafe { CFRetained::from_raw(NonNull::new_unchecked(raw_ptr as *mut CFType)) };
        val.downcast_ref::<CFBoolean>().map(|b| b.as_bool())
    }

    fn set_ax_bool_attr(el: &AXUIElement, attr: &str, value: bool) {
        let key = CFString::from_str(attr);
        let cf_bool = CFBoolean::new(value);
        let _ = unsafe { el.set_attribute_value(&key, cf_bool.as_ref()) };
    }

    fn ensure_lazy_ax_tree_active(
        ax_app: &AXUIElement,
        pid: i32,
        bundle_id: Option<&str>,
        app_name: Option<&str>,
        electron_enabled_pids: &Mutex<HashSet<i32>>,
        chromium_enabled_pids: &Mutex<HashSet<i32>>,
    ) {
        if is_electron_bundle_or_name(bundle_id, app_name) {
            let should_enable = electron_enabled_pids
                .lock()
                .map(|mut set| set.insert(pid))
                .unwrap_or(false);
            if should_enable {
                set_ax_bool_attr(ax_app, "AXManualAccessibility", true);
                poll_children_briefly(ax_app);
            }
            return;
        }
        if is_chromium_bundle_or_name(bundle_id, app_name) {
            let should_check = chromium_enabled_pids
                .lock()
                .map(|mut set| set.insert(pid))
                .unwrap_or(false);
            if should_check && read_ax_bool_attr(ax_app, "AXEnhancedUserInterface") != Some(true) {
                // Enable once per session PID only; never rapidly toggle off/on (Chromium #40865608).
                set_ax_bool_attr(ax_app, "AXEnhancedUserInterface", true);
                poll_children_briefly(ax_app);
            }
        }
    }

    fn to_raw_node(attrs: &BatchedAttributes, depth: usize) -> RawAxNode {
        let bounds = match (attrs.position, attrs.size) {
            (Some(pos), Some(sz)) => Some(ScreenRect {
                x: pos.x,
                y: pos.y,
                width: sz.width,
                height: sz.height,
            }),
            _ => None,
        };
        RawAxNode {
            role: attrs.role.clone().unwrap_or_default(),
            subrole: attrs.subrole.clone(),
            role_description: attrs.role_description.clone(),
            title: attrs.title.clone(),
            description: attrs.description.clone(),
            value: attrs.value.clone(),
            enabled: attrs.enabled.unwrap_or(true),
            focused: attrs.focused.unwrap_or(false),
            visible: true,
            bounds,
            depth,
            has_actions: false,
        }
    }

    fn node_from_ax_element(el: &AXUIElement, id: &str) -> Option<AxElementNode> {
        let attrs = copy_multiple_attributes(el, false).ok()?;
        let raw = to_raw_node(&attrs, 0);
        sanitize_raw_node(raw, id.to_string())
    }

    pub fn extract_frontmost(
        snapshot_id: u64,
        max_depth: usize,
        max_elements: usize,
        electron_enabled_pids: &Mutex<HashSet<i32>>,
        chromium_enabled_pids: &Mutex<HashSet<i32>>,
    ) -> Result<AxTreeSnapshot, OsToolError> {
        if !unsafe { AXIsProcessTrusted() } {
            return Err(OsToolError::PermissionDenied(
                "Accessibility permission is required to inspect the AX tree. Enable ULTRON in System Settings > Privacy & Security > Accessibility.".to_string(),
            ));
        }
        let ws = NSWorkspace::sharedWorkspace();
        let Some(front_app) = ws.frontmostApplication() else {
            return Err(OsToolError::Execution(
                "no frontmost application available for AX tree extraction".to_string(),
            ));
        };
        let pid = front_app.processIdentifier();
        let app_name = front_app.localizedName().map(|s| s.to_string());
        let bundle_id = front_app.bundleIdentifier().map(|s| s.to_string());
        if let Some(ref bid) = bundle_id {
            if is_password_manager_bundle(bid) {
                let ar = crate::safety::confirmation::active_system_language_code() == Some("ar");
                return Err(OsToolError::PermissionDenied(
                    password_manager_blocked_message(bid, ar),
                ));
            }
        }

        let ax_app = unsafe { AXUIElement::new_application(pid) };
        let _ = unsafe { ax_app.set_messaging_timeout(AX_MESSAGING_TIMEOUT_SECS) };
        ensure_lazy_ax_tree_active(
            &ax_app,
            pid,
            bundle_id.as_deref(),
            app_name.as_deref(),
            electron_enabled_pids,
            chromium_enabled_pids,
        );

        let depth_cap = max_depth.clamp(1, MAX_AX_DEPTH);
        let elem_cap = max_elements.clamp(1, MAX_AX_ELEMENTS);
        let visit_cap = elem_cap.saturating_mul(6).max(500);
        let mut raw_nodes = Vec::new();
        let mut queue: Vec<(CFRetained<AXUIElement>, usize)> = vec![(ax_app, 0)];
        let mut visited_hashes: HashSet<u64> = HashSet::new();
        let mut visited = 0usize;
        let mut consecutive_timeouts = 0usize;

        while let Some((el, depth)) = queue.pop() {
            if visited >= visit_cap {
                break;
            }
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            std::hash::Hash::hash(&el, &mut hasher);
            if !visited_hashes.insert(std::hash::Hasher::finish(&hasher)) {
                continue;
            }
            visited += 1;
            let include_children = depth < depth_cap;
            let attrs = match copy_multiple_attributes(&el, include_children) {
                Ok(a) => {
                    consecutive_timeouts = 0;
                    a
                }
                Err(AXError::CannotComplete) => {
                    consecutive_timeouts += 1;
                    // Bail promptly if the app/renderer is unresponsive instead of stalling.
                    if depth == 0 || consecutive_timeouts >= 2 {
                        break;
                    }
                    continue;
                }
                Err(_) => continue,
            };
            if depth > 0 {
                raw_nodes.push(to_raw_node(&attrs, depth));
            }
            if include_children {
                for child in attrs.children.into_iter().rev() {
                    queue.push((child, depth + 1));
                }
            }
        }

        Ok(prune_and_assign_ax_tree(
            raw_nodes,
            depth_cap,
            elem_cap,
            snapshot_id,
            app_name,
            bundle_id,
            Some(pid),
        ))
    }

    pub fn hit_test(x: f64, y: f64) -> Result<Option<AxElementNode>, OsToolError> {
        if !unsafe { AXIsProcessTrusted() } {
            return Err(OsToolError::PermissionDenied(
                "Accessibility permission is required to hit-test screen elements.".to_string(),
            ));
        }
        let system_wide = unsafe { AXUIElement::new_system_wide() };
        let _ = unsafe { system_wide.set_messaging_timeout(AX_MESSAGING_TIMEOUT_SECS) };
        let mut hit_ptr: *const AXUIElement = core::ptr::null();
        let err = unsafe {
            system_wide.copy_element_at_position(x as f32, y as f32, NonNull::from(&mut hit_ptr))
        };
        if err != AXError::Success || hit_ptr.is_null() {
            return Ok(None);
        }
        let el = unsafe {
            CFRetained::from_raw(NonNull::new_unchecked(hit_ptr as *mut AXUIElement))
        };
        Ok(node_from_ax_element(&el, "hit"))
    }

    pub fn focused() -> Result<Option<AxElementNode>, OsToolError> {
        if !unsafe { AXIsProcessTrusted() } {
            return Ok(None);
        }
        let system_wide = unsafe { AXUIElement::new_system_wide() };
        let _ = unsafe { system_wide.set_messaging_timeout(AX_MESSAGING_TIMEOUT_SECS) };
        let key = CFString::from_str("AXFocusedUIElement");
        let mut raw_ptr: *const CFType = core::ptr::null();
        let err = unsafe { system_wide.copy_attribute_value(&key, NonNull::from(&mut raw_ptr)) };
        if err != AXError::Success || raw_ptr.is_null() {
            return Ok(None);
        }
        let cf = unsafe { CFRetained::from_raw(NonNull::new_unchecked(raw_ptr as *mut CFType)) };
        let Some(el) = cf.downcast_ref::<AXUIElement>() else {
            return Ok(None);
        };
        Ok(node_from_ax_element(el, "focused"))
    }
}

impl AxTreeAdapter for MacOsAxTreeAdapter {
    fn extract_frontmost_ax_tree(
        &self,
        max_depth: usize,
        max_elements: usize,
    ) -> Result<AxTreeSnapshot, OsToolError> {
        let snap_id = self.snapshot_counter.fetch_add(1, Ordering::SeqCst);
        #[cfg(target_os = "macos")]
        {
            imp::extract_frontmost(
                snap_id,
                max_depth,
                max_elements,
                &self.electron_enabled_pids,
                &self.chromium_enabled_pids,
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (max_depth, max_elements);
            Ok(AxTreeSnapshot {
                snapshot_id: snap_id,
                app_name: None,
                bundle_id: None,
                pid: None,
                focused_element_id: None,
                focused_text_input: false,
                truncated: false,
                elements: Vec::new(),
            })
        }
    }

    fn hit_test_element(&self, x: f64, y: f64) -> Result<Option<AxElementNode>, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            imp::hit_test(x, y)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (x, y);
            Ok(None)
        }
    }

    fn focused_element(&self) -> Result<Option<AxElementNode>, OsToolError> {
        #[cfg(target_os = "macos")]
        {
            imp::focused()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Ok(None)
        }
    }

    fn capture_screen_for_computer_use(&self, ar: bool) -> Result<ScreenCaptureFrame, OsToolError> {
        let frontmost_bundle = self.enforce_capture_privacy(ar)?;
        let mut frame =
            super::media::capture_screen_frame_via_sck().map_err(|err| {
                if is_screen_recording_reauth_error(err.code, &err.message) {
                    crate::settings::tcc::record_screen_recording_reauth_required();
                    OsToolError::PermissionDenied(screen_recording_reauth_message(ar))
                } else {
                    OsToolError::Execution(err.message)
                }
            })?;
        crate::settings::tcc::clear_screen_recording_reauth_required();
        frame.metadata.frontmost_bundle_id = frontmost_bundle;
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os_tools::apps::{LaunchAppOptions, RunningAppInfo};

    struct StaticSecureInput(SecureInputState);
    impl SecureInputGuard for StaticSecureInput {
        fn check(&self) -> SecureInputState {
            self.0.clone()
        }
    }

    struct StaticFrontmostApp(Option<String>);
    impl AppManagerAdapter for StaticFrontmostApp {
        fn launch_app(&self, _: &LaunchAppOptions) -> Result<String, OsToolError> {
            unimplemented!()
        }
        fn quit_app(&self, _: Option<&str>, _: Option<&str>, _: Option<i32>, _: bool) -> Result<String, OsToolError> {
            unimplemented!()
        }
        fn set_app_visible(&self, _: &str, _: bool) -> Result<String, OsToolError> {
            unimplemented!()
        }
        fn hide_other_apps(&self, _: Option<&str>) -> Result<usize, OsToolError> {
            unimplemented!()
        }
        fn list_running_apps(&self) -> Result<Vec<RunningAppInfo>, OsToolError> {
            Ok(Vec::new())
        }
        fn frontmost_app(&self) -> Result<Option<RunningAppInfo>, OsToolError> {
            Ok(self.0.as_ref().map(|bid| RunningAppInfo {
                name: "Test".to_string(),
                bundle_id: Some(bid.clone()),
                pid: 42,
                is_frontmost: true,
            }))
        }
        fn list_installed_apps(&self, _: Option<&str>) -> Result<Vec<String>, OsToolError> {
            Ok(Vec::new())
        }
        fn list_login_items(&self) -> Result<Vec<String>, OsToolError> {
            Ok(Vec::new())
        }
        fn add_login_item(&self, _: &str, _: bool) -> Result<String, OsToolError> {
            unimplemented!()
        }
        fn remove_login_item(&self, _: &str) -> Result<String, OsToolError> {
            unimplemented!()
        }
    }

    fn raw_node(
        role: &str,
        subrole: Option<&str>,
        title: Option<&str>,
        value: Option<&str>,
        depth: usize,
        focused: bool,
        bounds: Option<ScreenRect>,
    ) -> RawAxNode {
        RawAxNode {
            role: role.to_string(),
            subrole: subrole.map(str::to_string),
            role_description: None,
            title: title.map(str::to_string),
            description: None,
            value: value.map(str::to_string),
            enabled: true,
            focused,
            visible: true,
            bounds,
            depth,
            has_actions: false,
        }
    }

    #[test]
    fn prunes_ax_tree_strips_secure_values_and_resolves_element_id_1_to_1_quartz() {
        let mut nodes = vec![
            raw_node(
                "AXTextField",
                Some("AXSecureTextField"),
                Some("Password"),
                Some("super-secret-password-123"),
                2,
                true,
                Some(ScreenRect {
                    x: 100.0,
                    y: 200.0,
                    width: 240.0,
                    height: 30.0,
                }),
            ),
            raw_node(
                "AXButton",
                None,
                Some("Send"),
                None,
                3,
                false,
                Some(ScreenRect {
                    x: 400.0,
                    y: 500.0,
                    width: 80.0,
                    height: 32.0,
                }),
            ),
            // Invisible zero-size node must be pruned
            raw_node(
                "AXButton",
                None,
                Some("Hidden"),
                None,
                2,
                false,
                Some(ScreenRect {
                    x: 10.0,
                    y: 10.0,
                    width: 0.0,
                    height: 20.0,
                }),
            ),
            // Exceeds max depth 12 -> pruned + truncated
            raw_node(
                "AXButton",
                None,
                Some("TooDeep"),
                None,
                13,
                false,
                Some(ScreenRect {
                    x: 10.0,
                    y: 10.0,
                    width: 40.0,
                    height: 20.0,
                }),
            ),
        ];
        // Add 260 extra buttons to verify the 250 element cap
        for i in 0..260 {
            nodes.push(raw_node(
                "AXButton",
                None,
                Some(&format!("Btn {i}")),
                None,
                4,
                false,
                Some(ScreenRect {
                    x: i as f64,
                    y: 100.0,
                    width: 20.0,
                    height: 20.0,
                }),
            ));
        }

        let snap = prune_and_assign_ax_tree(
            nodes,
            MAX_AX_DEPTH,
            MAX_AX_ELEMENTS,
            7,
            Some("Mail".to_string()),
            Some("com.apple.mail".to_string()),
            Some(999),
        );
        assert_eq!(snap.elements.len(), MAX_AX_ELEMENTS);
        assert!(snap.truncated);
        assert_eq!(snap.focused_element_id.as_deref(), Some("e1"));
        assert!(snap.focused_text_input);

        let pw_node = &snap.elements[0];
        assert!(pw_node.is_secure);
        assert!(pw_node.is_text_input);
        assert_eq!(pw_node.value, None, "AXSecureTextField value must NEVER leave Rust");
        let serialized = serde_json::to_string(&snap).unwrap();
        assert!(!serialized.contains("super-secret-password-123"));

        let (cx, cy, resolved) = resolve_ax_element_center(&snap, "e2").unwrap();
        assert_eq!(resolved.label, "Send");
        assert_eq!((cx, cy), (440, 516));
        assert!(resolve_ax_element_center(&snap, "e999").is_err());
    }

    #[test]
    fn screenshot_pixel_fallback_handles_retina_mixed_dpi_and_negative_origin() {
        let retina_left = ScreenCaptureMetadata {
            display_id: 2,
            display_origin_x: -1440.0,
            display_origin_y: 100.0,
            logical_width: 1440.0,
            logical_height: 900.0,
            pixel_width: 2880,
            pixel_height: 1800,
            backing_scale_factor: 2.0,
            frontmost_bundle_id: None,
        };
        assert_eq!(
            resolve_screenshot_coords_to_quartz(600.0, 400.0, &retina_left).unwrap(),
            (-1140, 300)
        );

        let non_retina = ScreenCaptureMetadata {
            display_id: 3,
            display_origin_x: 1728.0,
            display_origin_y: 0.0,
            logical_width: 1920.0,
            logical_height: 1080.0,
            pixel_width: 1920,
            pixel_height: 1080,
            backing_scale_factor: 1.0,
            frontmost_bundle_id: None,
        };
        assert_eq!(
            resolve_screenshot_coords_to_quartz(100.0, 250.0, &non_retina).unwrap(),
            (1828, 250)
        );
        assert!(resolve_screenshot_coords_to_quartz(-1.0, 10.0, &non_retina).is_err());
    }

    #[test]
    fn privacy_guards_refuse_secure_input_password_managers_and_format_reauth_3801() {
        let secure_adapter = MacOsAxTreeAdapter::with_dependencies(
            Arc::new(StaticSecureInput(SecureInputState::SecureEventInputActive)),
            Arc::new(StaticFrontmostApp(Some("com.apple.Safari".to_string()))),
        );
        let en_err = secure_adapter
            .capture_screen_for_computer_use(false)
            .unwrap_err()
            .to_string();
        assert!(en_err.contains("IsSecureEventInputEnabled"));
        let ar_err = secure_adapter
            .capture_screen_for_computer_use(true)
            .unwrap_err()
            .to_string();
        assert!(ar_err.contains("الإدخال الآمن"));

        let pw_adapter = MacOsAxTreeAdapter::with_dependencies(
            Arc::new(StaticSecureInput(SecureInputState::Clear)),
            Arc::new(StaticFrontmostApp(Some("com.1password.1password".to_string()))),
        );
        let pw_err = pw_adapter
            .capture_screen_for_computer_use(false)
            .unwrap_err()
            .to_string();
        assert!(pw_err.contains("password manager"));
        assert!(pw_err.contains("com.1password.1password"));

        assert!(is_screen_recording_reauth_error(Some(-3801), "unknown"));
        assert!(is_screen_recording_reauth_error(None, "The user declined TCCs (-3801)"));
        assert!(screen_recording_reauth_message(false).contains("-3801"));
        assert!(screen_recording_reauth_message(true).contains("-3801"));

        assert!(is_electron_bundle_or_name(Some("com.microsoft.VSCode"), None));
        assert!(is_chromium_bundle_or_name(Some("com.google.Chrome"), None));
        assert!(!is_electron_bundle_or_name(Some("com.apple.Finder"), Some("Finder")));
    }
}
