use crate::os_tools::ax_tree::{screen_recording_reauth_message, SCREEN_RECORDING_REAUTH_CODE};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

static SCREEN_RECORDING_REAUTH_REQUIRED: AtomicBool = AtomicBool::new(false);
static SCREEN_RECORDING_REAUTH_SINK: std::sync::OnceLock<Arc<dyn Fn(bool) + Send + Sync>> =
    std::sync::OnceLock::new();

pub fn init_screen_recording_reauth_persistence(
    initial_required: bool,
    on_change: Arc<dyn Fn(bool) + Send + Sync>,
) {
    SCREEN_RECORDING_REAUTH_REQUIRED.store(initial_required, Ordering::SeqCst);
    let _ = SCREEN_RECORDING_REAUTH_SINK.set(on_change);
}

fn set_screen_recording_reauth_required(required: bool) {
    let previous = SCREEN_RECORDING_REAUTH_REQUIRED.swap(required, Ordering::SeqCst);
    if previous != required {
        if let Some(sink) = SCREEN_RECORDING_REAUTH_SINK.get() {
            sink(required);
        }
    }
}

pub fn record_screen_recording_reauth_required() {
    set_screen_recording_reauth_required(true);
}

pub fn clear_screen_recording_reauth_required() {
    set_screen_recording_reauth_required(false);
}

pub fn is_screen_recording_reauth_required() -> bool {
    SCREEN_RECORDING_REAUTH_REQUIRED.load(Ordering::SeqCst)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TccPermissionId {
    Microphone,
    Accessibility,
    InputMonitoring,
    ScreenRecording,
    Automation,
    CalendarRemindersContacts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TccSettingsPane {
    PrivacyMicrophone,
    PrivacyAccessibility,
    PrivacyListenEvent,
    PrivacyScreenCapture,
    PrivacyAutomation,
    PrivacyCalendars,
    PrivacyReminders,
    PrivacyContacts,
}

impl TccSettingsPane {
    pub fn query_param(self) -> &'static str {
        match self {
            Self::PrivacyMicrophone => "Privacy_Microphone",
            Self::PrivacyAccessibility => "Privacy_Accessibility",
            Self::PrivacyListenEvent => "Privacy_ListenEvent",
            Self::PrivacyScreenCapture => "Privacy_ScreenCapture",
            Self::PrivacyAutomation => "Privacy_Automation",
            Self::PrivacyCalendars => "Privacy_Calendars",
            Self::PrivacyReminders => "Privacy_Reminders",
            Self::PrivacyContacts => "Privacy_Contacts",
        }
    }

    pub fn settings_url(self) -> String {
        format!(
            "x-apple.systempreferences:com.apple.preference.security?{}",
            self.query_param()
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TccStatus {
    Granted,
    Denied,
    NotDetermined,
    NeedsReauth,
    RestartRequired,
    Partial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKitPermissionRaw {
    FullAccess,
    WriteOnly,
    NotDetermined,
    Denied,
}

impl EventKitPermissionRaw {
    fn to_tcc_status(self) -> TccStatus {
        match self {
            Self::FullAccess => TccStatus::Granted,
            Self::WriteOnly => TccStatus::Partial,
            Self::NotDetermined => TccStatus::NotDetermined,
            Self::Denied => TccStatus::Denied,
        }
    }

    fn detail(self, kind: &str) -> String {
        match self {
            Self::FullAccess => format!("{kind} Full Access granted."),
            Self::WriteOnly => format!(
                "{kind} is set to Write-Only. Grant Full Access in System Settings so ULTRON can read and manage items."
            ),
            Self::NotDetermined => format!("{kind} permission has not been requested yet."),
            Self::Denied => {
                format!("{kind} access is denied. Enable Full Access for ULTRON in System Settings.")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TccSubCheck {
    pub id: String,
    pub label: String,
    pub status: TccStatus,
    pub pane: TccSettingsPane,
    pub settings_url: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TccPermissionReport {
    pub id: TccPermissionId,
    pub title: String,
    pub summary: String,
    pub status: TccStatus,
    pub pane: TccSettingsPane,
    pub settings_url: String,
    pub requires_restart: bool,
    pub can_request_natively: bool,
    pub guidance_en: String,
    pub guidance_ar: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<i64>,
    #[serde(default)]
    pub sub_checks: Vec<TccSubCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TccDiagnosticsSnapshot {
    pub permissions: Vec<TccPermissionReport>,
    pub all_granted: bool,
    pub input_monitoring_restart_required: bool,
    pub screen_recording_reauth_required: bool,
}

pub fn summarize_sub_checks(statuses: &[TccStatus]) -> TccStatus {
    if statuses.is_empty() {
        return TccStatus::NotDetermined;
    }
    if statuses.iter().all(|s| *s == TccStatus::Granted) {
        return TccStatus::Granted;
    }
    if statuses.contains(&TccStatus::NeedsReauth) {
        return TccStatus::NeedsReauth;
    }
    if statuses.contains(&TccStatus::RestartRequired) {
        return TccStatus::RestartRequired;
    }
    if statuses
        .iter()
        .any(|s| matches!(s, TccStatus::Granted | TccStatus::Partial))
    {
        return TccStatus::Partial;
    }
    if statuses.iter().all(|s| *s == TccStatus::Denied) {
        return TccStatus::Denied;
    }
    if statuses.contains(&TccStatus::Denied) {
        return TccStatus::Partial;
    }
    TccStatus::NotDetermined
}

pub fn resolve_input_monitoring_status(
    live_status: TccStatus,
    granted_at_launch: bool,
) -> TccStatus {
    if live_status == TccStatus::Granted && !granted_at_launch {
        TccStatus::RestartRequired
    } else {
        live_status
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutomationTargetStatus {
    pub id: String,
    pub label: String,
    pub status: TccStatus,
}

pub trait TccSystemProbe: Send + Sync {
    fn microphone_status(&self) -> TccStatus;
    fn accessibility_trusted(&self) -> bool;
    fn input_monitoring_status(&self) -> TccStatus;
    fn input_monitoring_granted_at_launch(&self) -> bool;
    fn screen_recording_preflight(&self) -> bool;
    fn screen_recording_reauth_recorded(&self) -> bool;
    fn automation_targets(&self) -> Vec<AutomationTargetStatus>;
    fn calendars_status(&self) -> EventKitPermissionRaw;
    fn reminders_status(&self) -> EventKitPermissionRaw;
    fn contacts_status(&self) -> TccStatus;
    fn request_permission(&self, pane: TccSettingsPane) -> Result<(), String>;
    fn open_settings_url(&self, url: &str) -> Result<(), String>;
}

pub trait TccDiagnosticsAdapter: Send + Sync {
    fn snapshot(&self) -> TccDiagnosticsSnapshot;
    fn request_permission(&self, pane: TccSettingsPane) -> Result<TccDiagnosticsSnapshot, String>;
    fn open_settings_pane(&self, pane: TccSettingsPane) -> Result<(), String>;
}

pub struct MacOsTccDiagnosticsAdapter {
    probe: Arc<dyn TccSystemProbe>,
}

impl MacOsTccDiagnosticsAdapter {
    pub fn with_probe(probe: Arc<dyn TccSystemProbe>) -> Self {
        Self { probe }
    }

    pub fn system() -> Self {
        Self {
            probe: Arc::new(RealMacOsTccProbe::new()),
        }
    }

    fn build_snapshot(&self) -> TccDiagnosticsSnapshot {
        let mic_status = self.probe.microphone_status();
        let ax_status = if self.probe.accessibility_trusted() {
            TccStatus::Granted
        } else {
            TccStatus::Denied
        };

        let raw_im_status = self.probe.input_monitoring_status();
        let im_granted_at_launch = self.probe.input_monitoring_granted_at_launch();
        let im_status = resolve_input_monitoring_status(raw_im_status, im_granted_at_launch);
        let im_restart_required = im_status == TccStatus::RestartRequired;

        let sr_reauth = self.probe.screen_recording_reauth_recorded();
        let sr_preflight = self.probe.screen_recording_preflight();
        let (sr_status, sr_error_code, sr_guidance_en, sr_guidance_ar) = if sr_reauth {
            (
                TccStatus::NeedsReauth,
                Some(SCREEN_RECORDING_REAUTH_CODE),
                screen_recording_reauth_message(false),
                screen_recording_reauth_message(true),
            )
        } else if sr_preflight {
            (
                TccStatus::Granted,
                None,
                "Screen Recording is granted. Note: macOS 15 Sequoia requires monthly re-authorization (error -3801) for ScreenCaptureKit captures.".to_string(),
                "تم منح إذن تسجيل الشاشة. ملاحظة: يطلب macOS 15 إعادة الموافقة شهريًا (الرمز -3801) لالتقاط الشاشة عبر ScreenCaptureKit.".to_string(),
            )
        } else {
            (
                TccStatus::Denied,
                None,
                "Enable Screen Recording for ULTRON so Tier 4 Computer Use can inspect screenshots via ScreenCaptureKit. macOS 15 prompts monthly for re-authorization (-3801).".to_string(),
                "فعّل إذن تسجيل الشاشة لـ ULTRON كي يتمكن وضع الاستخدام الحاسوبي من تحليل لقطات الشاشة عبر ScreenCaptureKit. يطلب macOS 15 إعادة الموافقة شهريًا (-3801).".to_string(),
            )
        };

        let automation_checks: Vec<TccSubCheck> = self
            .probe
            .automation_targets()
            .into_iter()
            .map(|target| {
                let detail = match target.status {
                    TccStatus::Granted => format!("Automation allowed for {}.", target.label),
                    TccStatus::Denied => format!("Automation denied for {}.", target.label),
                    TccStatus::NotDetermined => format!(
                        "Not yet prompted (or {} is not currently running). macOS prompts the first time a Tier 2 Tool controls {}.",
                        target.label, target.label
                    ),
                    _ => format!("Status for {} requires review.", target.label),
                };
                TccSubCheck {
                    id: target.id,
                    label: target.label,
                    status: target.status,
                    pane: TccSettingsPane::PrivacyAutomation,
                    settings_url: TccSettingsPane::PrivacyAutomation.settings_url(),
                    detail,
                }
            })
            .collect();
        let automation_statuses: Vec<TccStatus> =
            automation_checks.iter().map(|c| c.status).collect();
        let automation_status = summarize_sub_checks(&automation_statuses);

        let cal_raw = self.probe.calendars_status();
        let rem_raw = self.probe.reminders_status();
        let contacts_status = self.probe.contacts_status();
        let crc_checks = vec![
            TccSubCheck {
                id: "calendars".to_string(),
                label: "Calendars".to_string(),
                status: cal_raw.to_tcc_status(),
                pane: TccSettingsPane::PrivacyCalendars,
                settings_url: TccSettingsPane::PrivacyCalendars.settings_url(),
                detail: cal_raw.detail("Calendars"),
            },
            TccSubCheck {
                id: "reminders".to_string(),
                label: "Reminders".to_string(),
                status: rem_raw.to_tcc_status(),
                pane: TccSettingsPane::PrivacyReminders,
                settings_url: TccSettingsPane::PrivacyReminders.settings_url(),
                detail: rem_raw.detail("Reminders"),
            },
            TccSubCheck {
                id: "contacts".to_string(),
                label: "Contacts".to_string(),
                status: contacts_status,
                pane: TccSettingsPane::PrivacyContacts,
                settings_url: TccSettingsPane::PrivacyContacts.settings_url(),
                detail: match contacts_status {
                    TccStatus::Granted => "Contacts access granted.".to_string(),
                    TccStatus::Denied => {
                        "Contacts access is denied. Enable Contacts for ULTRON in System Settings."
                            .to_string()
                    }
                    _ => "Contacts permission has not been requested yet.".to_string(),
                },
            },
        ];
        let crc_statuses: Vec<TccStatus> = crc_checks.iter().map(|c| c.status).collect();
        let crc_status = summarize_sub_checks(&crc_statuses);

        let permissions = vec![
            TccPermissionReport {
                id: TccPermissionId::Microphone,
                title: "Microphone".to_string(),
                summary: "Local Wake Word detection, Voiceprint verification, and Push-to-Talk Commands.".to_string(),
                status: mic_status,
                pane: TccSettingsPane::PrivacyMicrophone,
                settings_url: TccSettingsPane::PrivacyMicrophone.settings_url(),
                requires_restart: false,
                can_request_natively: true,
                guidance_en: "Allow Microphone access so ULTRON can listen locally for the Wake Word and record voice Commands.".to_string(),
                guidance_ar: "اسمح بالوصول إلى الميكروفون كي يستمع ULTRON محليًا لكلمة التنبيه ويلتقط الأوامر الصوتية.".to_string(),
                error_code: None,
                sub_checks: Vec::new(),
            },
            TccPermissionReport {
                id: TccPermissionId::Accessibility,
                title: "Accessibility (AXUIElement)".to_string(),
                summary: "Window management, AX Tree inspection, and synthetic input simulation.".to_string(),
                status: ax_status,
                pane: TccSettingsPane::PrivacyAccessibility,
                settings_url: TccSettingsPane::PrivacyAccessibility.settings_url(),
                requires_restart: false,
                can_request_natively: true,
                guidance_en: "Enable ULTRON in Privacy & Security > Accessibility so window controls and Computer Use AX Element ID grounding work.".to_string(),
                guidance_ar: "فعّل ULTRON في الخصوصية والأمان > إمكانية الوصول لتمكين إدارة النوافذ وقراءة شجرة العناصر.".to_string(),
                error_code: None,
                sub_checks: Vec::new(),
            },
            TccPermissionReport {
                id: TccPermissionId::InputMonitoring,
                title: "Input Monitoring (IOHIDManager / CGEventTap)".to_string(),
                summary: "Hardware-only Confirm Hotkey and Push-to-Talk Hotkey (IOHIDManager), plus listen-only Physical Input Override (CGEventTap).".to_string(),
                status: im_status,
                pane: TccSettingsPane::PrivacyListenEvent,
                settings_url: TccSettingsPane::PrivacyListenEvent.settings_url(),
                requires_restart: true,
                can_request_natively: true,
                guidance_en: "macOS caches Input Monitoring per process — you MUST quit and restart ULTRON after enabling it in System Settings.".to_string(),
                guidance_ar: "يخزّن macOS إذن مراقبة الإدخال عند تشغيل التطبيق — يجب إغلاق ULTRON وإعادة تشغيله بعد تفعيله في إعدادات النظام.".to_string(),
                error_code: None,
                sub_checks: Vec::new(),
            },
            TccPermissionReport {
                id: TccPermissionId::ScreenRecording,
                title: "Screen Recording (ScreenCaptureKit)".to_string(),
                summary: "Screenshots and Vision grounding for Tier 4 Computer Use.".to_string(),
                status: sr_status,
                pane: TccSettingsPane::PrivacyScreenCapture,
                settings_url: TccSettingsPane::PrivacyScreenCapture.settings_url(),
                requires_restart: true,
                can_request_natively: true,
                guidance_en: sr_guidance_en,
                guidance_ar: sr_guidance_ar,
                error_code: sr_error_code,
                sub_checks: Vec::new(),
            },
            TccPermissionReport {
                id: TccPermissionId::Automation,
                title: "Automation (AppleEvents)".to_string(),
                summary: "Tier 2 AppleScript/JXA control for Finder, System Events, Mail, Messages, Notes, and browsers.".to_string(),
                status: automation_status,
                pane: TccSettingsPane::PrivacyAutomation,
                settings_url: TccSettingsPane::PrivacyAutomation.settings_url(),
                requires_restart: false,
                can_request_natively: false,
                guidance_en: "macOS asks per target app the first time a Tier 2 Tool controls it. Review or re-enable toggles in Privacy & Security > Automation.".to_string(),
                guidance_ar: "يطلب macOS الإذن لكل تطبيق عند التحكم به أول مرة. راجع الأذونات في الخصوصية والأمان > الأتمتة.".to_string(),
                error_code: None,
                sub_checks: automation_checks,
            },
            TccPermissionReport {
                id: TccPermissionId::CalendarRemindersContacts,
                title: "Calendars, Reminders & Contacts".to_string(),
                summary: "Direct native EventKit and Contacts access (requires Full Access on macOS 15, not Write-Only).".to_string(),
                status: crc_status,
                pane: TccSettingsPane::PrivacyCalendars,
                settings_url: TccSettingsPane::PrivacyCalendars.settings_url(),
                requires_restart: false,
                can_request_natively: true,
                guidance_en: "Grant Full Access to Calendars, Reminders, and Contacts so read and write Tools succeed. Write-Only access reports as Partial.".to_string(),
                guidance_ar: "امنح الوصول الكامل للتقويم والتذكيرات وجهات الاتصال. صلاحية الكتابة فقط تظهر كجزئية ولا تكفي للقراءة.".to_string(),
                error_code: None,
                sub_checks: crc_checks,
            },
        ];

        let all_granted = permissions.iter().all(|p| p.status == TccStatus::Granted);
        TccDiagnosticsSnapshot {
            permissions,
            all_granted,
            input_monitoring_restart_required: im_restart_required,
            screen_recording_reauth_required: sr_reauth,
        }
    }
}

impl TccDiagnosticsAdapter for MacOsTccDiagnosticsAdapter {
    fn snapshot(&self) -> TccDiagnosticsSnapshot {
        self.build_snapshot()
    }

    fn request_permission(&self, pane: TccSettingsPane) -> Result<TccDiagnosticsSnapshot, String> {
        self.probe.request_permission(pane)?;
        Ok(self.build_snapshot())
    }

    fn open_settings_pane(&self, pane: TccSettingsPane) -> Result<(), String> {
        let url = pane.settings_url();
        self.probe.open_settings_url(&url)
    }
}

struct RealMacOsTccProbe {
    input_monitoring_granted_at_launch: bool,
}

impl RealMacOsTccProbe {
    fn new() -> Self {
        let granted = Self::query_input_monitoring_status() == TccStatus::Granted;
        Self {
            input_monitoring_granted_at_launch: granted,
        }
    }

    fn query_input_monitoring_status() -> TccStatus {
        #[cfg(target_os = "macos")]
        {
            let hid_code = crate::safety::iohid::check_input_monitoring_access_code();
            let cg_ok = objc2_core_graphics::CGPreflightListenEventAccess();
            if cg_ok && hid_code == 0 {
                TccStatus::Granted
            } else if hid_code == 0 || cg_ok {
                TccStatus::Partial
            } else if hid_code == 2 {
                TccStatus::NotDetermined
            } else {
                TccStatus::Denied
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            TccStatus::NotDetermined
        }
    }
}

#[cfg(target_os = "macos")]
mod macos_probe {
    use super::*;
    use crate::os_tools::{run_checked_command, wait_slot_timeout, AsyncResultSlot};
    use block2::RcBlock;
    use objc2::runtime::{AnyClass, Bool};
    use objc2::AllocAnyThread;
    use objc2_application_services::{
        kAXTrustedCheckOptionPrompt, AXIsProcessTrusted, AXIsProcessTrustedWithOptions,
    };
    use objc2_contacts::{CNAuthorizationStatus, CNContactStore, CNEntityType};
    use objc2_core_foundation::{CFBoolean, CFDictionary, CFType};
    use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
    use objc2_event_kit::{EKAuthorizationStatus, EKEntityType, EKEventStore};
    use objc2_foundation::{NSError, NSString};
    use std::ffi::c_void;
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    const TYPE_APPL_BUNDLE_ID: u32 = u32::from_be_bytes(*b"bund");
    const TYPE_WILD_CARD: u32 = u32::from_be_bytes(*b"****");

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct AEDesc {
        descriptor_type: u32,
        data_handle: *mut c_void,
    }

    #[link(name = "AVFoundation", kind = "framework")]
    extern "C" {
        static AVMediaTypeAudio: &'static NSString;
    }

    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn AECreateDesc(
            type_code: u32,
            data_ptr: *const c_void,
            data_size: isize,
            result: *mut AEDesc,
        ) -> i16;
        fn AEDisposeDesc(desc: *mut AEDesc) -> i16;
        fn AEDeterminePermissionToAutomateTarget(
            target: *const AEDesc,
            ae_event_class: u32,
            ae_event_id: u32,
            ask_user_if_needed: u8,
        ) -> i32;
    }

    pub fn microphone_status() -> TccStatus {
        let Some(cls) = AnyClass::get(c"AVCaptureDevice") else {
            return TccStatus::NotDetermined;
        };
        let status: isize = unsafe {
            objc2::msg_send![cls, authorizationStatusForMediaType: AVMediaTypeAudio]
        };
        match status {
            3 => TccStatus::Granted,
            0 => TccStatus::NotDetermined,
            1 | 2 => TccStatus::Denied,
            _ => TccStatus::NotDetermined,
        }
    }

    fn run_bool_permission_request(
        timeout_msg: &str,
        trigger: impl FnOnce(AsyncResultSlot<bool>),
    ) {
        let slot: AsyncResultSlot<bool> = Arc::new((Mutex::new(None), Condvar::new()));
        trigger(slot.clone());
        let _ = wait_slot_timeout(&slot, Duration::from_secs(15), timeout_msg);
    }

    pub fn request_microphone() -> Result<(), String> {
        let Some(cls) = AnyClass::get(c"AVCaptureDevice") else {
            return Err("AVCaptureDevice unavailable on this host".to_string());
        };
        run_bool_permission_request("Microphone request timed out", |cb_slot| {
            let block = RcBlock::new(move |granted: Bool| {
                if let Ok(mut guard) = cb_slot.0.lock() {
                    *guard = Some(granted.as_bool());
                    cb_slot.1.notify_all();
                }
            });
            unsafe {
                let _: () = objc2::msg_send![
                    cls,
                    requestAccessForMediaType: AVMediaTypeAudio,
                    completionHandler: &*block
                ];
            }
        });
        Ok(())
    }

    pub fn accessibility_trusted() -> bool {
        unsafe { AXIsProcessTrusted() }
    }

    pub fn request_accessibility() {
        let key: &CFType = unsafe { kAXTrustedCheckOptionPrompt.as_ref() };
        let val: &CFType = CFBoolean::new(true).as_ref();
        let opts = CFDictionary::<CFType, CFType>::from_slices(&[key], &[val]);
        let _ = unsafe { AXIsProcessTrustedWithOptions(Some(opts.as_opaque())) };
    }

    pub fn screen_recording_preflight() -> bool {
        CGPreflightScreenCaptureAccess()
    }

    pub fn request_screen_recording() {
        let _ = CGRequestScreenCaptureAccess();
    }

    pub fn request_input_monitoring() {
        let _ = objc2_core_graphics::CGRequestListenEventAccess();
    }

    fn automation_status_for_bundle(bundle_id: &str) -> TccStatus {
        let mut desc = AEDesc {
            descriptor_type: 0,
            data_handle: std::ptr::null_mut(),
        };
        let bytes = bundle_id.as_bytes();
        let create_err = unsafe {
            AECreateDesc(
                TYPE_APPL_BUNDLE_ID,
                bytes.as_ptr().cast(),
                bytes.len() as isize,
                &mut desc,
            )
        };
        if create_err != 0 {
            return TccStatus::NotDetermined;
        }
        let os_status = unsafe {
            AEDeterminePermissionToAutomateTarget(&desc, TYPE_WILD_CARD, TYPE_WILD_CARD, 0)
        };
        unsafe {
            let _ = AEDisposeDesc(&mut desc);
        }
        match os_status {
            0 => TccStatus::Granted,
            -1743 => TccStatus::Denied,
            // -1744 (would require consent) or -600 (target app not running)
            _ => TccStatus::NotDetermined,
        }
    }

    const AUTOMATION_TARGETS: &[(&str, &str, &str)] = &[
        ("finder", "Finder", "com.apple.finder"),
        ("system_events", "System Events", "com.apple.systemevents"),
        ("mail", "Mail", "com.apple.mail"),
        ("messages", "Messages", "com.apple.MobileSMS"),
        ("notes", "Notes", "com.apple.Notes"),
        ("safari", "Safari", "com.apple.Safari"),
        ("music", "Music", "com.apple.Music"),
        ("spotify", "Spotify", "com.spotify.client"),
        ("photos", "Photos", "com.apple.Photos"),
        ("terminal", "Terminal", "com.apple.Terminal"),
    ];

    pub fn automation_targets() -> Vec<AutomationTargetStatus> {
        AUTOMATION_TARGETS
            .iter()
            .map(|(id, label, bundle_id)| AutomationTargetStatus {
                id: (*id).to_string(),
                label: (*label).to_string(),
                status: automation_status_for_bundle(bundle_id),
            })
            .collect()
    }

    fn map_ek(status: EKAuthorizationStatus) -> EventKitPermissionRaw {
        if status == EKAuthorizationStatus::FullAccess {
            EventKitPermissionRaw::FullAccess
        } else if status == EKAuthorizationStatus::WriteOnly {
            EventKitPermissionRaw::WriteOnly
        } else if status == EKAuthorizationStatus::NotDetermined {
            EventKitPermissionRaw::NotDetermined
        } else {
            EventKitPermissionRaw::Denied
        }
    }

    pub fn calendars_status() -> EventKitPermissionRaw {
        map_ek(unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) })
    }

    pub fn reminders_status() -> EventKitPermissionRaw {
        map_ek(unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Reminder) })
    }

    pub fn contacts_status() -> TccStatus {
        let status = unsafe { CNContactStore::authorizationStatusForEntityType(CNEntityType::Contacts) };
        if status == CNAuthorizationStatus::Authorized {
            TccStatus::Granted
        } else if status == CNAuthorizationStatus::NotDetermined {
            TccStatus::NotDetermined
        } else {
            TccStatus::Denied
        }
    }

    pub fn request_eventkit(entity: EKEntityType) -> Result<(), String> {
        let store = unsafe { EKEventStore::new() };
        run_bool_permission_request("EventKit request timed out", |cb_slot| {
            let block = RcBlock::new(move |granted: Bool, _err: *mut NSError| {
                if let Ok(mut guard) = cb_slot.0.lock() {
                    *guard = Some(granted.as_bool());
                    cb_slot.1.notify_all();
                }
            });
            unsafe {
                let raw_ptr = RcBlock::as_ptr(&block);
                if entity == EKEntityType::Event {
                    store.requestFullAccessToEventsWithCompletion(raw_ptr);
                } else {
                    store.requestFullAccessToRemindersWithCompletion(raw_ptr);
                }
            }
        });
        Ok(())
    }

    pub fn request_contacts() -> Result<(), String> {
        let store = unsafe { CNContactStore::init(CNContactStore::alloc()) };
        run_bool_permission_request("Contacts request timed out", |cb_slot| {
            let block = RcBlock::new(move |granted: Bool, _err: *mut NSError| {
                if let Ok(mut guard) = cb_slot.0.lock() {
                    *guard = Some(granted.as_bool());
                    cb_slot.1.notify_all();
                }
            });
            unsafe {
                store.requestAccessForEntityType_completionHandler(CNEntityType::Contacts, &block);
            }
        });
        Ok(())
    }

    pub fn open_settings_url(url: &str) -> Result<(), String> {
        if !url.starts_with("x-apple.systempreferences:com.apple.preference.security?Privacy_") {
            return Err("refused non-TCC System Settings URL".to_string());
        }
        run_checked_command("/usr/bin/open", &[url], "open System Settings TCC pane")
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

impl TccSystemProbe for RealMacOsTccProbe {
    fn microphone_status(&self) -> TccStatus {
        #[cfg(target_os = "macos")]
        {
            macos_probe::microphone_status()
        }
        #[cfg(not(target_os = "macos"))]
        {
            TccStatus::NotDetermined
        }
    }

    fn accessibility_trusted(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            macos_probe::accessibility_trusted()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    fn input_monitoring_status(&self) -> TccStatus {
        Self::query_input_monitoring_status()
    }

    fn input_monitoring_granted_at_launch(&self) -> bool {
        self.input_monitoring_granted_at_launch
    }

    fn screen_recording_preflight(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            macos_probe::screen_recording_preflight()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    fn screen_recording_reauth_recorded(&self) -> bool {
        is_screen_recording_reauth_required()
    }

    fn automation_targets(&self) -> Vec<AutomationTargetStatus> {
        #[cfg(target_os = "macos")]
        {
            macos_probe::automation_targets()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Vec::new()
        }
    }

    fn calendars_status(&self) -> EventKitPermissionRaw {
        #[cfg(target_os = "macos")]
        {
            macos_probe::calendars_status()
        }
        #[cfg(not(target_os = "macos"))]
        {
            EventKitPermissionRaw::NotDetermined
        }
    }

    fn reminders_status(&self) -> EventKitPermissionRaw {
        #[cfg(target_os = "macos")]
        {
            macos_probe::reminders_status()
        }
        #[cfg(not(target_os = "macos"))]
        {
            EventKitPermissionRaw::NotDetermined
        }
    }

    fn contacts_status(&self) -> TccStatus {
        #[cfg(target_os = "macos")]
        {
            macos_probe::contacts_status()
        }
        #[cfg(not(target_os = "macos"))]
        {
            TccStatus::NotDetermined
        }
    }

    fn request_permission(&self, pane: TccSettingsPane) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            match pane {
                TccSettingsPane::PrivacyMicrophone => macos_probe::request_microphone(),
                TccSettingsPane::PrivacyAccessibility => {
                    macos_probe::request_accessibility();
                    Ok(())
                }
                TccSettingsPane::PrivacyListenEvent => {
                    macos_probe::request_input_monitoring();
                    Ok(())
                }
                TccSettingsPane::PrivacyScreenCapture => {
                    macos_probe::request_screen_recording();
                    Ok(())
                }
                TccSettingsPane::PrivacyAutomation => {
                    macos_probe::open_settings_url(&pane.settings_url())
                }
                TccSettingsPane::PrivacyCalendars => {
                    macos_probe::request_eventkit(objc2_event_kit::EKEntityType::Event)
                }
                TccSettingsPane::PrivacyReminders => {
                    macos_probe::request_eventkit(objc2_event_kit::EKEntityType::Reminder)
                }
                TccSettingsPane::PrivacyContacts => macos_probe::request_contacts(),
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = pane;
            Err("TCC permission requests are macOS-only".to_string())
        }
    }

    fn open_settings_url(&self, url: &str) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            macos_probe::open_settings_url(url)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = url;
            Err("System Settings deep links are macOS-only".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeProbeState {
        mic: TccStatus,
        ax: bool,
        im_live: TccStatus,
        im_at_launch: bool,
        sr_preflight: bool,
        sr_reauth: bool,
        automation: Vec<AutomationTargetStatus>,
        calendars: EventKitPermissionRaw,
        reminders: EventKitPermissionRaw,
        contacts: TccStatus,
    }

    struct FakeTccProbe {
        state: Mutex<FakeProbeState>,
        opened_urls: Mutex<Vec<String>>,
        requested_panes: Mutex<Vec<TccSettingsPane>>,
    }

    impl FakeTccProbe {
        fn all_granted() -> Self {
            Self {
                state: Mutex::new(FakeProbeState {
                    mic: TccStatus::Granted,
                    ax: true,
                    im_live: TccStatus::Granted,
                    im_at_launch: true,
                    sr_preflight: true,
                    sr_reauth: false,
                    automation: vec![
                        AutomationTargetStatus {
                            id: "finder".into(),
                            label: "Finder".into(),
                            status: TccStatus::Granted,
                        },
                        AutomationTargetStatus {
                            id: "system_events".into(),
                            label: "System Events".into(),
                            status: TccStatus::Granted,
                        },
                    ],
                    calendars: EventKitPermissionRaw::FullAccess,
                    reminders: EventKitPermissionRaw::FullAccess,
                    contacts: TccStatus::Granted,
                }),
                opened_urls: Mutex::new(Vec::new()),
                requested_panes: Mutex::new(Vec::new()),
            }
        }
    }

    impl TccSystemProbe for FakeTccProbe {
        fn microphone_status(&self) -> TccStatus {
            self.state.lock().unwrap().mic
        }
        fn accessibility_trusted(&self) -> bool {
            self.state.lock().unwrap().ax
        }
        fn input_monitoring_status(&self) -> TccStatus {
            self.state.lock().unwrap().im_live
        }
        fn input_monitoring_granted_at_launch(&self) -> bool {
            self.state.lock().unwrap().im_at_launch
        }
        fn screen_recording_preflight(&self) -> bool {
            self.state.lock().unwrap().sr_preflight
        }
        fn screen_recording_reauth_recorded(&self) -> bool {
            self.state.lock().unwrap().sr_reauth
        }
        fn automation_targets(&self) -> Vec<AutomationTargetStatus> {
            self.state.lock().unwrap().automation.clone()
        }
        fn calendars_status(&self) -> EventKitPermissionRaw {
            self.state.lock().unwrap().calendars
        }
        fn reminders_status(&self) -> EventKitPermissionRaw {
            self.state.lock().unwrap().reminders
        }
        fn contacts_status(&self) -> TccStatus {
            self.state.lock().unwrap().contacts
        }
        fn request_permission(&self, pane: TccSettingsPane) -> Result<(), String> {
            self.requested_panes.lock().unwrap().push(pane);
            let mut s = self.state.lock().unwrap();
            match pane {
                TccSettingsPane::PrivacyMicrophone => s.mic = TccStatus::Granted,
                TccSettingsPane::PrivacyCalendars => {
                    s.calendars = EventKitPermissionRaw::FullAccess
                }
                TccSettingsPane::PrivacyContacts => s.contacts = TccStatus::Granted,
                TccSettingsPane::PrivacyScreenCapture => {
                    s.sr_preflight = true;
                    s.sr_reauth = false;
                }
                _ => {}
            }
            Ok(())
        }
        fn open_settings_url(&self, url: &str) -> Result<(), String> {
            self.opened_urls.lock().unwrap().push(url.to_string());
            Ok(())
        }
    }

    #[test]
    fn reports_all_six_macos15_permissions_and_deep_links() {
        let probe = Arc::new(FakeTccProbe::all_granted());
        let adapter = MacOsTccDiagnosticsAdapter::with_probe(probe.clone());

        let snap = adapter.snapshot();
        assert_eq!(snap.permissions.len(), 6);
        assert!(snap.all_granted);
        assert!(!snap.input_monitoring_restart_required);
        assert!(!snap.screen_recording_reauth_required);

        let ids: Vec<TccPermissionId> = snap.permissions.iter().map(|p| p.id).collect();
        assert_eq!(
            ids,
            vec![
                TccPermissionId::Microphone,
                TccPermissionId::Accessibility,
                TccPermissionId::InputMonitoring,
                TccPermissionId::ScreenRecording,
                TccPermissionId::Automation,
                TccPermissionId::CalendarRemindersContacts,
            ]
        );

        let im = &snap.permissions[2];
        assert!(im.requires_restart);
        assert!(im.guidance_en.to_lowercase().contains("restart"));
        assert!(im.guidance_ar.contains("إعادة تشغيل"));

        adapter
            .open_settings_pane(TccSettingsPane::PrivacyReminders)
            .expect("open Reminders pane");
        assert_eq!(
            *probe.opened_urls.lock().unwrap(),
            vec!["x-apple.systempreferences:com.apple.preference.security?Privacy_Reminders"]
        );

        let _ = adapter
            .request_permission(TccSettingsPane::PrivacyMicrophone)
            .expect("request microphone");
        assert_eq!(
            *probe.requested_panes.lock().unwrap(),
            vec![TccSettingsPane::PrivacyMicrophone]
        );
    }

    #[test]
    fn flags_input_monitoring_restart_screen_recording_3801_and_write_only_partial_then_recovers() {
        let probe = Arc::new(FakeTccProbe::all_granted());
        {
            let mut s = probe.state.lock().unwrap();
            s.im_at_launch = false; // Granted while running -> RestartRequired
            s.sr_preflight = true; // macOS 15 preflight can stay true even on -3801!
            s.sr_reauth = true;
            s.calendars = EventKitPermissionRaw::WriteOnly;
            s.reminders = EventKitPermissionRaw::FullAccess;
            s.contacts = TccStatus::Denied;
        }
        let adapter = MacOsTccDiagnosticsAdapter::with_probe(probe.clone());

        let snap = adapter.snapshot();
        assert!(!snap.all_granted);
        assert!(snap.input_monitoring_restart_required);
        assert!(snap.screen_recording_reauth_required);

        let im = snap
            .permissions
            .iter()
            .find(|p| p.id == TccPermissionId::InputMonitoring)
            .unwrap();
        assert_eq!(im.status, TccStatus::RestartRequired);

        let sr = snap
            .permissions
            .iter()
            .find(|p| p.id == TccPermissionId::ScreenRecording)
            .unwrap();
        assert_eq!(sr.status, TccStatus::NeedsReauth);
        assert_eq!(sr.error_code, Some(-3801));
        assert!(sr.guidance_en.contains("-3801"));
        assert!(sr.guidance_ar.contains("-3801"));

        let crc = snap
            .permissions
            .iter()
            .find(|p| p.id == TccPermissionId::CalendarRemindersContacts)
            .unwrap();
        assert_eq!(crc.status, TccStatus::Partial);
        assert_eq!(crc.sub_checks.len(), 3);
        assert_eq!(crc.sub_checks[0].status, TccStatus::Partial);
        assert!(crc.sub_checks[0].detail.contains("Write-Only"));
        assert_eq!(crc.sub_checks[1].status, TccStatus::Granted);
        assert_eq!(crc.sub_checks[2].status, TccStatus::Denied);

        // Recover partial Calendar/Contacts permissions and -3801 Screen Recording live
        let after_cal = adapter
            .request_permission(TccSettingsPane::PrivacyCalendars)
            .unwrap();
        assert_eq!(
            after_cal.permissions[5].sub_checks[0].status,
            TccStatus::Granted
        );
        assert_eq!(after_cal.permissions[5].status, TccStatus::Partial);
        let after_contacts = adapter
            .request_permission(TccSettingsPane::PrivacyContacts)
            .unwrap();
        assert_eq!(after_contacts.permissions[5].status, TccStatus::Granted);
        let after_sr = adapter
            .request_permission(TccSettingsPane::PrivacyScreenCapture)
            .unwrap();
        assert!(!after_sr.screen_recording_reauth_required);
        assert_eq!(after_sr.permissions[3].status, TccStatus::Granted);
    }
}
