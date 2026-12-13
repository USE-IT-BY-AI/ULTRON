use crate::safety::ptt::HidEventSource;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CategoryLock {
    FileDeletion,
    MessagingAndEmail,
    SystemAndSecurity,
    ComputerUseSensitive,
}

impl CategoryLock {
    pub const ALL: [Self; 4] = [
        Self::FileDeletion,
        Self::MessagingAndEmail,
        Self::SystemAndSecurity,
        Self::ComputerUseSensitive,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::FileDeletion => "File Deletion",
            Self::MessagingAndEmail => "Messaging & Email",
            Self::SystemAndSecurity => "System & Security",
            Self::ComputerUseSensitive => "Computer Use Sensitive Actions",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CategoryLocks {
    #[serde(default)]
    pub file_deletion: bool,
    #[serde(default)]
    pub messaging_and_email: bool,
    #[serde(default)]
    pub system_and_security: bool,
    #[serde(default)]
    pub computer_use_sensitive: bool,
}

impl CategoryLocks {
    pub fn is_locked(&self, category: CategoryLock) -> bool {
        match category {
            CategoryLock::FileDeletion => self.file_deletion,
            CategoryLock::MessagingAndEmail => self.messaging_and_email,
            CategoryLock::SystemAndSecurity => self.system_and_security,
            CategoryLock::ComputerUseSensitive => self.computer_use_sensitive,
        }
    }

    pub fn set_locked(&mut self, category: CategoryLock, locked: bool) {
        match category {
            CategoryLock::FileDeletion => self.file_deletion = locked,
            CategoryLock::MessagingAndEmail => self.messaging_and_email = locked,
            CategoryLock::SystemAndSecurity => self.system_and_security = locked,
            CategoryLock::ComputerUseSensitive => self.computer_use_sensitive = locked,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SensitiveActionTarget {
    Tool {
        name: String,
        operation: Option<String>,
        target_summary: String,
    },
    ComputerUseClick {
        element_label: String,
        element_role: String,
    },
    ComputerUseKeystroke {
        key: String,
        modifiers: Vec<String>,
        text_input_focused: bool,
    },
    ComputerUseTypeText {
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionRisk {
    Safe,
    Sensitive {
        category: CategoryLock,
        reason: String,
    },
}

const DELETION_KEYWORDS: &[&str] = &[
    "delete",
    "trash",
    "erase",
    "remove",
    "uninstall",
    "empty trash",
    "permanently",
    "axdelete",
    "حذف",
    "مسح",
    "سلة المهملات",
    "ازالة",
    "إزالة",
    "الغاء التثبيت",
    "إلغاء التثبيت",
];

const MESSAGING_KEYWORDS: &[&str] = &[
    "send",
    "submit",
    "post",
    "publish",
    "reply",
    "call",
    "dial",
    "ارسال",
    "إرسال",
    "نشر",
    "اتصال",
    "تاكيد الارسال",
    "تأكيد الإرسال",
];

const SYSTEM_SECURITY_KEYWORDS: &[&str] = &[
    "quit",
    "shutdown",
    "shut down",
    "restart",
    "reboot",
    "lock screen",
    "firewall",
    "filevault",
    "gatekeeper",
    "security",
    "reset",
    "format",
    "ايقاف التشغيل",
    "إيقاف التشغيل",
    "اعادة تشغيل",
    "إعادة تشغيل",
    "تعيين",
];

const COMPUTER_USE_SENSITIVE_KEYWORDS: &[&str] = &[
    "pay",
    "purchase",
    "buy",
    "checkout",
    "transfer",
    "authorize",
    "approve",
    "confirm",
    "grant",
    "دفع",
    "شراء",
    "تحويل",
    "تفويض",
    "تأكيد",
    "تاكيد",
];

fn active_system_language_code() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = std::process::Command::new("/usr/bin/defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output()
        {
            if output.status.success() {
                let raw = String::from_utf8_lossy(&output.stdout);
                for line in raw.lines() {
                    let trimmed = line.trim().trim_matches(|c| c == '"' || c == ',' || c == '(' || c == ')');
                    if !trimmed.is_empty() {
                        if let Some(code) = trimmed.split(['-', '_']).next() {
                            return Some(code.to_lowercase());
                        }
                    }
                }
            }
        }
    }
    std::env::var("LANG")
        .ok()
        .and_then(|v| v.split(['.', '_', '-']).next().map(str::to_lowercase))
}

fn active_locale_extra_keywords() -> &'static [(CategoryLock, &'static [&'static str], &'static str)] {
    match active_system_language_code().as_deref() {
        Some("fr") => &[
            (CategoryLock::FileDeletion, &["supprimer", "effacer", "corbeille"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["envoyer", "publier"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["payer", "acheter", "confirmer"], "sensitive GUI authorization or transaction action"),
        ],
        Some("de") => &[
            (CategoryLock::FileDeletion, &["löschen", "entfernen", "papierkorb"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["senden", "veröffentlichen"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["bezahlen", "kaufen", "bestätigen"], "sensitive GUI authorization or transaction action"),
        ],
        Some("es") => &[
            (CategoryLock::FileDeletion, &["eliminar", "borrar", "papelera"], "destructive deletion/removal action"),
            (CategoryLock::MessagingAndEmail, &["enviar", "publicar"], "externally visible message/submission action"),
            (CategoryLock::ComputerUseSensitive, &["pagar", "comprar", "confirmar"], "sensitive GUI authorization or transaction action"),
        ],
        _ => &[],
    }
}

fn contains_keyword(haystack: &str, keywords: &[&str]) -> bool {
    keywords.iter().any(|kw| haystack.contains(kw))
}

fn classify_keywords(lowered_label: &str) -> Option<(CategoryLock, &'static str)> {
    const RULES: &[(CategoryLock, &[&str], &str)] = &[
        (
            CategoryLock::FileDeletion,
            DELETION_KEYWORDS,
            "destructive deletion/removal action",
        ),
        (
            CategoryLock::MessagingAndEmail,
            MESSAGING_KEYWORDS,
            "externally visible message/submission action",
        ),
        (
            CategoryLock::SystemAndSecurity,
            SYSTEM_SECURITY_KEYWORDS,
            "system or security state-altering action",
        ),
        (
            CategoryLock::ComputerUseSensitive,
            COMPUTER_USE_SENSITIVE_KEYWORDS,
            "sensitive GUI authorization or transaction action",
        ),
    ];
    for (category, keywords, reason) in RULES
        .iter()
        .chain(active_locale_extra_keywords().iter())
    {
        if contains_keyword(lowered_label, keywords) {
            return Some((*category, *reason));
        }
    }
    None
}

fn is_read_only_message_op(op_lower: &str) -> bool {
    matches!(
        op_lower,
        "search" | "search_contacts" | "list" | "read" | "draft" | "lookup" | "check"
    )
}

fn is_return_key(key: &str) -> bool {
    matches!(
        key.trim().to_lowercase().as_str(),
        "return" | "enter" | "kp_enter" | "\r" | "\n"
    )
}

/// Single Rust source of truth for normalizing Tier 1 operation names and
/// escalating flag-driven Sensitive behavior (force quit, overwrite, in-place
/// conversions, synthetic keystrokes, Empty Trash) so Python/LLM hints can never downgrade risk.
pub fn normalize_tier1_operation(
    tool_name: &str,
    explicit_op: Option<&str>,
    arguments: Option<&serde_json::Value>,
    has_key_or_text: bool,
) -> Option<String> {
    let mut effective_op = explicit_op
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let args = arguments?;
            args.get("operation")
                .or_else(|| args.get("action"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });

    match tool_name.trim().to_lowercase().as_str() {
        "quit_application" => {
            if arguments
                .and_then(|v| v.get("force"))
                .and_then(|v| v.as_bool())
                == Some(true)
            {
                effective_op = Some("force_quit".to_string());
            }
        }
        "manage_window" => {
            let op_lower = effective_op
                .as_deref()
                .map(str::to_lowercase)
                .unwrap_or_default();
            let has_keystroke_payload = has_key_or_text
                || arguments.is_some_and(|v| {
                    v.get("key").is_some_and(|k| k.is_string())
                        || v.get("text").is_some_and(|t| t.is_string())
                });
            if (has_keystroke_payload
                || matches!(
                    op_lower.as_str(),
                    "send_keystroke" | "type_text" | "keystroke" | "shortcut"
                ))
                && op_lower != "type_text"
            {
                effective_op = Some("send_keystroke".to_string());
            }
        }
        "manage_files" => {
            let op_lower = effective_op
                .as_deref()
                .map(str::to_lowercase)
                .unwrap_or_default();
            let overwrite = arguments
                .and_then(|v| v.get("overwrite"))
                .and_then(|v| v.as_bool())
                == Some(true);
            if overwrite
                && matches!(
                    op_lower.as_str(),
                    "copy" | "compress" | "convert_image" | "convert_document"
                )
            {
                effective_op = Some("overwrite".to_string());
            } else if op_lower == "convert_image" || op_lower == "convert_document" {
                let in_path = arguments
                    .and_then(|v| {
                        v.get("input_path")
                            .or_else(|| v.get("source_path"))
                            .or_else(|| v.get("path"))
                    })
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                let out_path = arguments
                    .and_then(|v| v.get("output_path").or_else(|| v.get("dest_path")))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                let inplace_or_missing_image = op_lower == "convert_image"
                    && (out_path.is_empty() || (!in_path.is_empty() && out_path == in_path));
                let inplace_doc =
                    op_lower == "convert_document" && !in_path.is_empty() && out_path == in_path;
                if inplace_or_missing_image || inplace_doc {
                    effective_op = Some("overwrite".to_string());
                }
            }
        }
        "trash_file"
            if effective_op.is_none()
                && arguments
                    .and_then(|v| v.get("empty_trash"))
                    .and_then(|v| v.as_bool())
                    == Some(true) =>
        {
            effective_op = Some("empty_trash".to_string());
        }
        _ => {}
    }

    effective_op
}

/// Deterministic hard-coded pre-execution risk classification in Rust.
/// Python Sidecar / LLM hints never bypass or downgrade a Sensitive action.
pub fn classify_action_risk(target: &SensitiveActionTarget) -> ActionRisk {
    match target {
        SensitiveActionTarget::ComputerUseTypeText { .. } => ActionRisk::Safe,
        SensitiveActionTarget::ComputerUseKeystroke {
            key,
            text_input_focused,
            ..
        } => {
            if *text_input_focused && is_return_key(key) {
                return ActionRisk::Sensitive {
                    category: CategoryLock::MessagingAndEmail,
                    reason: "pressing Return inside a focused text input may send or submit content"
                        .to_string(),
                };
            }
            ActionRisk::Safe
        }
        SensitiveActionTarget::ComputerUseClick {
            element_label,
            element_role,
        } => {
            let lowered = element_label.trim().to_lowercase();
            // Do not gate benign dismissal controls like "Cancel" / "إلغاء"
            if matches!(lowered.as_str(), "cancel" | "back" | "close" | "إلغاء" | "الغاء" | "رجوع")
            {
                return ActionRisk::Safe;
            }
            let combined = format!("{lowered} {}", element_role.trim().to_lowercase());
            if let Some((category, reason)) = classify_keywords(&combined) {
                return ActionRisk::Sensitive {
                    category,
                    reason: format!("{reason} on {element_role} '{element_label}'"),
                };
            }
            ActionRisk::Safe
        }
        SensitiveActionTarget::Tool {
            name,
            operation,
            target_summary,
        } => {
            let tool = name.trim().to_lowercase();
            let op = operation
                .as_deref()
                .map(|s| s.trim().to_lowercase())
                .unwrap_or_default();

            match tool.as_str() {
                "open_application" | "search_files" => ActionRisk::Safe,
                "trash_file" => ActionRisk::Sensitive {
                    category: CategoryLock::FileDeletion,
                    reason: format!("deleting/trashing '{target_summary}'"),
                },
                "quit_application" => {
                    if op.contains("force") {
                        ActionRisk::Sensitive {
                            category: CategoryLock::SystemAndSecurity,
                            reason: format!("force-quitting application '{target_summary}'"),
                        }
                    } else {
                        ActionRisk::Safe
                    }
                }
                "manage_applications" => {
                    if matches!(
                        op.as_str(),
                        "list_running"
                            | "frontmost"
                            | "list_installed"
                            | "hide"
                            | "unhide"
                            | "hide_others"
                            | "list_login_items"
                    ) {
                        ActionRisk::Safe
                    } else {
                        ActionRisk::Sensitive {
                            category: CategoryLock::SystemAndSecurity,
                            reason: format!(
                                "modifying application or login item state ({op}: {target_summary})"
                            ),
                        }
                    }
                }
                "manage_window" => {
                    if matches!(
                        op.as_str(),
                        "send_keystroke" | "type_text" | "keystroke" | "shortcut"
                    ) {
                        ActionRisk::Sensitive {
                            category: CategoryLock::SystemAndSecurity,
                            reason: format!("sending synthetic keystroke/text ({target_summary})"),
                        }
                    } else if crate::os_tools::windows::SnapPreset::parse(&op).is_some()
                        || matches!(
                            op.as_str(),
                            "list"
                                | "focus"
                                | "raise"
                                | "move_resize"
                                | "tile_two_up"
                                | "minimize"
                                | "unminimize"
                                | "close"
                                | "toggle_fullscreen"
                                | "show_desktop"
                                | "mission_control"
                                | "app_expose"
                                | "stage_manager"
                        )
                    {
                        ActionRisk::Safe
                    } else {
                        let combined = format!("{op} {}", target_summary.to_lowercase());
                        if let Some((category, reason)) = classify_keywords(&combined) {
                            ActionRisk::Sensitive {
                                category,
                                reason: format!("{reason} in manage_window ({target_summary})"),
                            }
                        } else {
                            ActionRisk::Sensitive {
                                category: CategoryLock::SystemAndSecurity,
                                reason: format!(
                                    "unclassified window operation '{op}' ({target_summary})"
                                ),
                            }
                        }
                    }
                }
                "manage_files" => {
                    if matches!(
                        op.as_str(),
                        "metadata"
                            | "open"
                            | "reveal"
                            | "create_folder"
                            | "copy"
                            | "compress"
                            | "convert_image"
                            | "convert_document"
                    ) {
                        ActionRisk::Safe
                    } else {
                        ActionRisk::Sensitive {
                            category: CategoryLock::FileDeletion,
                            reason: format!("modifying/deleting files via '{op}' ({target_summary})"),
                        }
                    }
                }
                "clipboard_action" => {
                    if matches!(
                        op.as_str(),
                        "read"
                            | "get"
                            | "write"
                            | "set"
                            | "copy"
                            | "notify"
                            | "notification"
                            | "show_notification"
                    ) {
                        ActionRisk::Safe
                    } else {
                        ActionRisk::Sensitive {
                            category: CategoryLock::SystemAndSecurity,
                            reason: format!(
                                "executing utility/shortcut '{op}' ({target_summary})"
                            ),
                        }
                    }
                }
                "send_message" => {
                    if !op.is_empty() && is_read_only_message_op(&op) {
                        ActionRisk::Safe
                    } else {
                        ActionRisk::Sensitive {
                            category: CategoryLock::MessagingAndEmail,
                            reason: format!("sending communication ({target_summary})"),
                        }
                    }
                }
                "set_system_setting" => {
                    let combined = format!("{op} {}", target_summary.to_lowercase());
                    if contains_keyword(&combined, SYSTEM_SECURITY_KEYWORDS) {
                        ActionRisk::Sensitive {
                            category: CategoryLock::SystemAndSecurity,
                            reason: format!("changing security/power setting ({target_summary})"),
                        }
                    } else {
                        ActionRisk::Safe
                    }
                }
                "computer_use" => {
                    let combined = format!("{op} {}", target_summary.to_lowercase());
                    if let Some((category, reason)) = classify_keywords(&combined) {
                        ActionRisk::Sensitive {
                            category,
                            reason: format!("{reason} in Computer Use ({target_summary})"),
                        }
                    } else {
                        ActionRisk::Safe
                    }
                }
                _ => {
                    if let Some((category, reason)) = classify_keywords(&op) {
                        ActionRisk::Sensitive {
                            category,
                            reason: format!("{reason} via {tool}"),
                        }
                    } else {
                        ActionRisk::Safe
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpokenConfirmationIntent {
    Confirm,
    Reject,
    Ambiguous,
}

/// Classifies spoken EN/AR confirmation phrases so explicit rejections ("no", "cancel",
/// "لا", "إلغاء") cancel the Confirmation Gate even when voiceprint matches Strict Threshold.
pub fn classify_spoken_confirmation_intent(transcript: &str) -> SpokenConfirmationIntent {
    let norm = transcript.trim().to_lowercase();
    let reject_terms = [
        "no", "cancel", "stop", "abort", "reject", "deny", "don't", "dont", "never mind",
        "لا", "إلغاء", "الغاء", "الغي", "قف", "توقف", "رفض", "ارفض",
    ];
    if reject_terms
        .iter()
        .any(|t| norm == *t || norm.split_whitespace().any(|w| w == *t))
    {
        return SpokenConfirmationIntent::Reject;
    }
    let confirm_terms = [
        "yes", "confirm", "approve", "proceed", "go ahead", "ok", "okay", "do it",
        "نعم", "تأكيد", "تاكيد", "موافق", "نفذ", "أيوه", "ايوه", "اه",
    ];
    if confirm_terms
        .iter()
        .any(|t| norm == *t || norm.split_whitespace().any(|w| w == *t))
    {
        return SpokenConfirmationIntent::Confirm;
    }
    SpokenConfirmationIntent::Ambiguous
}

pub const DEFAULT_CONFIRMATION_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceAuthError {
    Unavailable(String),
    Cancelled,
    Failed(String),
}

impl fmt::Display for DeviceAuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(msg) => write!(f, "device authentication unavailable: {msg}"),
            Self::Cancelled => write!(f, "device authentication cancelled"),
            Self::Failed(msg) => write!(f, "device authentication failed: {msg}"),
        }
    }
}

impl std::error::Error for DeviceAuthError {}

pub trait DeviceAuthenticator: Send + Sync {
    fn authenticate_owner(&self, reason: &str) -> Result<(), DeviceAuthError>;
}

#[derive(Default)]
pub struct LocalAuthenticationAuthenticator;

impl LocalAuthenticationAuthenticator {
    #[cfg(target_os = "macos")]
    pub fn policy() -> objc2_local_authentication::LAPolicy {
        objc2_local_authentication::LAPolicy::DeviceOwnerAuthentication
    }
}

impl DeviceAuthenticator for LocalAuthenticationAuthenticator {
    #[cfg(target_os = "macos")]
    fn authenticate_owner(&self, reason: &str) -> Result<(), DeviceAuthError> {
        use block2::RcBlock;
        use objc2::runtime::Bool;
        use objc2_foundation::{NSError, NSString};
        use objc2_local_authentication::{LAContext, LAError};

        let context = unsafe { LAContext::new() };
        let policy = Self::policy();
        unsafe {
            context
                .canEvaluatePolicy_error(policy)
                .map_err(|err| DeviceAuthError::Unavailable(err.localizedDescription().to_string()))?;
        }

        let state = Arc::new((Mutex::new(None::<Result<(), DeviceAuthError>>), Condvar::new()));
        let cb_state = state.clone();
        let reply = RcBlock::new(move |success: Bool, error_ptr: *mut NSError| {
            let outcome = if success.as_bool() {
                Ok(())
            } else if !error_ptr.is_null() {
                let desc = unsafe { (&*error_ptr).localizedDescription().to_string() };
                let code = unsafe { (&*error_ptr).code() };
                if code == LAError::UserCancel.0
                    || code == LAError::SystemCancel.0
                    || code == LAError::AppCancel.0
                {
                    Err(DeviceAuthError::Cancelled)
                } else {
                    Err(DeviceAuthError::Failed(desc))
                }
            } else {
                Err(DeviceAuthError::Failed(
                    "LocalAuthentication failed without error details".to_string(),
                ))
            };
            if let Ok(mut guard) = cb_state.0.lock() {
                *guard = Some(outcome);
                cb_state.1.notify_all();
            }
        });

        let ns_reason = NSString::from_str(reason);
        unsafe {
            context.evaluatePolicy_localizedReason_reply(policy, &ns_reason, &reply);
        }

        let (lock, cv) = &*state;
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut guard = lock
            .lock()
            .map_err(|_| DeviceAuthError::Failed("auth mutex poisoned".to_string()))?;
        while guard.is_none() {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                unsafe { context.invalidate() };
                return Err(DeviceAuthError::Cancelled);
            };
            let (next_guard, wait_res) = cv
                .wait_timeout(guard, remaining)
                .map_err(|_| DeviceAuthError::Failed("auth condvar poisoned".to_string()))?;
            guard = next_guard;
            if guard.is_none() && wait_res.timed_out() {
                unsafe { context.invalidate() };
                return Err(DeviceAuthError::Cancelled);
            }
        }
        guard
            .take()
            .unwrap_or(Err(DeviceAuthError::Failed("missing auth outcome".to_string())))
    }

    #[cfg(not(target_os = "macos"))]
    fn authenticate_owner(&self, _reason: &str) -> Result<(), DeviceAuthError> {
        Err(DeviceAuthError::Unavailable(
            "Touch ID / LocalAuthentication is only available on macOS".to_string(),
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmationChannel {
    StrictVoice,
    HudButton,
    PhysicalConfirmHotkey,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingConfirmation {
    pub action_id: String,
    pub action_label: String,
    pub category: CategoryLock,
    pub reason: String,
    pub touch_id_required: bool,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateOutcome {
    SafeAllowed,
    CategoryLocked {
        category: CategoryLock,
        reason: String,
    },
    Confirmed {
        action_id: String,
        channel: ConfirmationChannel,
        touch_id_verified: bool,
    },
    Rejected {
        action_id: String,
        reason: String,
    },
    TimedOut {
        action_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingResolution {
    Approved(ConfirmationChannel),
    Rejected(String),
}

struct PendingWaitSlot {
    info: PendingConfirmation,
    resolution: Option<PendingResolution>,
}

pub struct ConfirmationGateEngine {
    timeout: Duration,
    authenticator: Arc<dyn DeviceAuthenticator>,
    pending: Mutex<Option<PendingWaitSlot>>,
    cv: Condvar,
    next_id: AtomicU64,
}

impl ConfirmationGateEngine {
    pub fn new(authenticator: Arc<dyn DeviceAuthenticator>) -> Self {
        Self::with_timeout(DEFAULT_CONFIRMATION_TIMEOUT, authenticator)
    }

    pub fn with_timeout(timeout: Duration, authenticator: Arc<dyn DeviceAuthenticator>) -> Self {
        Self {
            timeout,
            authenticator,
            pending: Mutex::new(None),
            cv: Condvar::new(),
            next_id: AtomicU64::new(1),
        }
    }

    pub fn active_pending(&self) -> Option<PendingConfirmation> {
        self.pending
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|slot| slot.info.clone()))
    }

    pub fn evaluate_and_wait(
        &self,
        target: &SensitiveActionTarget,
        action_label: &str,
        locks: &CategoryLocks,
        touch_id_enabled: bool,
        on_pending: impl FnOnce(&PendingConfirmation),
    ) -> GateOutcome {
        let (category, reason) = match classify_action_risk(target) {
            ActionRisk::Safe => return GateOutcome::SafeAllowed,
            ActionRisk::Sensitive { category, reason } => (category, reason),
        };

        if locks.is_locked(category) {
            return GateOutcome::CategoryLocked {
                category,
                reason: format!("{} is disabled by Category Lock", category.label()),
            };
        }

        let action_id = format!("confirm-{}", self.next_id.fetch_add(1, Ordering::SeqCst));
        let info = PendingConfirmation {
            action_id: action_id.clone(),
            action_label: action_label.to_string(),
            category,
            reason,
            touch_id_required: touch_id_enabled,
            timeout_ms: self.timeout.as_millis().min(u128::from(u64::MAX)) as u64,
        };

        {
            let Ok(mut guard) = self.pending.lock() else {
                return GateOutcome::Rejected {
                    action_id,
                    reason: "confirmation gate lock poisoned".to_string(),
                };
            };
            if guard.is_some() {
                return GateOutcome::Rejected {
                    action_id,
                    reason: "another confirmation is already in progress".to_string(),
                };
            }
            *guard = Some(PendingWaitSlot {
                info: info.clone(),
                resolution: None,
            });
        }

        on_pending(&info);

        let resolution = {
            let Ok(mut guard) = self.pending.lock() else {
                return GateOutcome::Rejected {
                    action_id,
                    reason: "confirmation gate lock poisoned".to_string(),
                };
            };
            let deadline = Instant::now() + self.timeout;
            loop {
                match guard.as_ref() {
                    Some(slot) if slot.info.action_id == action_id => {
                        if let Some(res) = slot.resolution.clone() {
                            *guard = None;
                            break Some(res);
                        }
                    }
                    _ => break Some(PendingResolution::Rejected("confirmation cancelled".to_string())),
                }
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    *guard = None;
                    break None;
                };
                let Ok((next_guard, wait_res)) = self.cv.wait_timeout(guard, remaining) else {
                    return GateOutcome::Rejected {
                        action_id,
                        reason: "confirmation gate lock poisoned".to_string(),
                    };
                };
                guard = next_guard;
                if wait_res.timed_out() {
                    let resolved = guard
                        .as_ref()
                        .filter(|s| s.info.action_id == action_id)
                        .and_then(|s| s.resolution.clone());
                    *guard = None;
                    break resolved;
                }
            }
        };

        match resolution {
            None => GateOutcome::TimedOut { action_id },
            Some(PendingResolution::Rejected(reason)) => {
                GateOutcome::Rejected { action_id, reason }
            }
            Some(PendingResolution::Approved(channel)) => {
                if touch_id_enabled {
                    let prompt = format!("confirm {}", info.action_label);
                    match self.authenticator.authenticate_owner(&prompt) {
                        Ok(()) => GateOutcome::Confirmed {
                            action_id,
                            channel,
                            touch_id_verified: true,
                        },
                        Err(err) => GateOutcome::Rejected {
                            action_id,
                            reason: err.to_string(),
                        },
                    }
                } else {
                    GateOutcome::Confirmed {
                        action_id,
                        channel,
                        touch_id_verified: false,
                    }
                }
            }
        }
    }

    fn resolve_pending(
        &self,
        action_id: Option<&str>,
        resolution: PendingResolution,
    ) -> Result<bool, String> {
        let mut guard = self
            .pending
            .lock()
            .map_err(|_| "confirmation gate lock poisoned".to_string())?;
        let Some(slot) = guard.as_mut() else {
            return Ok(false);
        };
        if let Some(expected_id) = action_id {
            if slot.info.action_id != expected_id {
                return Ok(false);
            }
        }
        if slot.resolution.is_some() {
            return Ok(false);
        }
        slot.resolution = Some(resolution);
        self.cv.notify_all();
        Ok(true)
    }

    pub fn submit_strict_voice(
        &self,
        action_id: Option<&str>,
        passed_strict: bool,
        explicit_rejection: bool,
    ) -> Result<bool, String> {
        if explicit_rejection {
            return self.resolve_pending(
                action_id,
                PendingResolution::Rejected("explicit voice rejection".to_string()),
            );
        }
        if !passed_strict {
            return Ok(false);
        }
        self.resolve_pending(
            action_id,
            PendingResolution::Approved(ConfirmationChannel::StrictVoice),
        )
    }

    pub fn submit_hud_decision(&self, action_id: &str, approved: bool) -> Result<bool, String> {
        let resolution = if approved {
            PendingResolution::Approved(ConfirmationChannel::HudButton)
        } else {
            PendingResolution::Rejected("cancelled via HUD".to_string())
        };
        self.resolve_pending(Some(action_id), resolution)
    }

    pub fn submit_confirm_hotkey(
        &self,
        action_id: Option<&str>,
        source: HidEventSource,
    ) -> Result<bool, String> {
        if source != HidEventSource::PhysicalHid {
            return Err("synthetic Confirm Hotkey event rejected".to_string());
        }
        self.resolve_pending(
            action_id,
            PendingResolution::Approved(ConfirmationChannel::PhysicalConfirmHotkey),
        )
    }

    pub fn cancel_active(&self, reason: &str) {
        let _ = self.resolve_pending(None, PendingResolution::Rejected(reason.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_tools_and_normal_typing_bypass_gate_while_sensitive_actions_and_locks_are_enforced() {
        let defaults = CategoryLocks::default();
        for cat in CategoryLock::ALL {
            assert!(!defaults.is_locked(cat), "all Category Locks must default to false");
        }

        // Safe deterministic tools & normal typing
        assert_eq!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "open_application".to_string(),
                operation: None,
                target_summary: "Safari".to_string(),
            }),
            ActionRisk::Safe
        );
        assert_eq!(
            classify_action_risk(&SensitiveActionTarget::ComputerUseTypeText {
                text: "Hello team".to_string(),
            }),
            ActionRisk::Safe
        );
        assert_eq!(
            classify_action_risk(&SensitiveActionTarget::ComputerUseClick {
                element_label: "Inbox".to_string(),
                element_role: "AXButton".to_string(),
            }),
            ActionRisk::Safe
        );

        // Sensitive Tier 1-2 Tools
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "trash_file".to_string(),
                operation: None,
                target_summary: "~/Downloads/old.zip".to_string(),
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::FileDeletion,
                ..
            }
        ));
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "send_message".to_string(),
                operation: Some("send".to_string()),
                target_summary: "Alice: On my way".to_string(),
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::MessagingAndEmail,
                ..
            }
        ));

        // Localized Computer Use click & Return inside focused text input
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::ComputerUseClick {
                element_label: "حذف نهائي".to_string(),
                element_role: "AXButton".to_string(),
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::FileDeletion,
                ..
            }
        ));
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::ComputerUseClick {
                element_label: "Confirm".to_string(),
                element_role: "AXDeleteButton".to_string(),
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::FileDeletion,
                ..
            }
        ));
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "computer_use".to_string(),
                operation: None,
                target_summary: "Buy subscription ($20)".to_string(),
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::ComputerUseSensitive,
                ..
            }
        ));
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::ComputerUseKeystroke {
                key: "Return".to_string(),
                modifiers: vec!["Cmd".to_string()],
                text_input_focused: true,
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::MessagingAndEmail,
                ..
            }
        ));

        // Opt-in Category Locks
        let mut locks = CategoryLocks::default();
        locks.set_locked(CategoryLock::FileDeletion, true);
        assert!(locks.is_locked(CategoryLock::FileDeletion));
        assert!(!locks.is_locked(CategoryLock::MessagingAndEmail));
    }

    struct MockAuthenticator {
        calls: Mutex<Vec<String>>,
        result: Mutex<Result<(), DeviceAuthError>>,
    }

    impl MockAuthenticator {
        fn ok() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                result: Mutex::new(Ok(())),
            }
        }

        fn failing(err: DeviceAuthError) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                result: Mutex::new(Err(err)),
            }
        }
    }

    impl DeviceAuthenticator for MockAuthenticator {
        fn authenticate_owner(&self, reason: &str) -> Result<(), DeviceAuthError> {
            self.calls.lock().unwrap().push(reason.to_string());
            self.result.lock().unwrap().clone()
        }
    }

    #[test]
    fn confirmation_gate_blocks_locked_categories_and_cancels_on_timeout_or_rejection() {
        let auth = Arc::new(MockAuthenticator::ok());
        let engine = ConfirmationGateEngine::with_timeout(Duration::from_millis(60), auth.clone());

        // Enabled Category Lock immediately blocks without entering confirming prompt
        let mut locks = CategoryLocks::default();
        locks.set_locked(CategoryLock::FileDeletion, true);
        let mut prompted = false;
        let locked_outcome = engine.evaluate_and_wait(
            &SensitiveActionTarget::Tool {
                name: "trash_file".to_string(),
                operation: None,
                target_summary: "~/Desktop/notes.txt".to_string(),
            },
            "Move ~/Desktop/notes.txt to Trash",
            &locks,
            false,
            |_| prompted = true,
        );
        assert!(!prompted, "Category Lock must block before entering confirming");
        assert!(matches!(
            locked_outcome,
            GateOutcome::CategoryLocked {
                category: CategoryLock::FileDeletion,
                ..
            }
        ));

        // Silence for timeout cancels execution (never treats silence as consent)
        let default_locks = CategoryLocks::default();
        let mut pending_seen = None;
        let timeout_outcome = engine.evaluate_and_wait(
            &SensitiveActionTarget::Tool {
                name: "trash_file".to_string(),
                operation: None,
                target_summary: "~/Desktop/notes.txt".to_string(),
            },
            "Move ~/Desktop/notes.txt to Trash",
            &default_locks,
            false,
            |info| pending_seen = Some(info.clone()),
        );
        let pending = pending_seen.expect("must emit confirming payload");
        assert_eq!(
            timeout_outcome,
            GateOutcome::TimedOut {
                action_id: pending.action_id
            }
        );
        assert!(auth.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn confirmation_gate_accepts_channels_rejects_synthetic_hotkey_and_enforces_optional_touch_id() {
        let auth = Arc::new(MockAuthenticator::ok());
        let engine = Arc::new(ConfirmationGateEngine::with_timeout(
            Duration::from_secs(2),
            auth.clone(),
        ));
        let locks = CategoryLocks::default();

        // 1. Physical Confirm Hotkey succeeds while SyntheticCgEvent is rejected
        let eng1 = engine.clone();
        let l1 = locks.clone();
        let (tx1, rx1) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            eng1.evaluate_and_wait(
                &SensitiveActionTarget::Tool {
                    name: "send_message".to_string(),
                    operation: Some("send".to_string()),
                    target_summary: "Send email to Bob".to_string(),
                },
                "Send email to Bob",
                &l1,
                true,
                move |info| {
                    let _ = tx1.send(info.clone());
                },
            )
        });

        let pending1 = rx1.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(pending1.touch_id_required);
        assert!(engine
            .submit_confirm_hotkey(Some(&pending1.action_id), HidEventSource::SyntheticCgEvent)
            .is_err());
        assert!(engine
            .submit_confirm_hotkey(Some(&pending1.action_id), HidEventSource::PhysicalHid)
            .unwrap());

        assert_eq!(
            handle.join().unwrap(),
            GateOutcome::Confirmed {
                action_id: pending1.action_id,
                channel: ConfirmationChannel::PhysicalConfirmHotkey,
                touch_id_verified: true,
            }
        );
        assert_eq!(auth.calls.lock().unwrap().len(), 1);

        // 2. When Touch ID / fallback fails, confirmation is denied cleanly
        let failing_auth = Arc::new(MockAuthenticator::failing(DeviceAuthError::Cancelled));
        let engine_fail = Arc::new(ConfirmationGateEngine::with_timeout(
            Duration::from_secs(2),
            failing_auth,
        ));
        let eng2 = engine_fail.clone();
        let l2 = locks.clone();
        let (tx2, rx2) = std::sync::mpsc::channel();
        let handle2 = std::thread::spawn(move || {
            eng2.evaluate_and_wait(
                &SensitiveActionTarget::Tool {
                    name: "quit_application".to_string(),
                    operation: Some("force_quit".to_string()),
                    target_summary: "Finder".to_string(),
                },
                "Force Quit Finder",
                &l2,
                true,
                move |info| {
                    let _ = tx2.send(info.clone());
                },
            )
        });
        let pending2 = rx2.recv_timeout(Duration::from_secs(1)).unwrap();
        engine_fail
            .submit_hud_decision(&pending2.action_id, true)
            .unwrap();
        assert!(matches!(
            handle2.join().unwrap(),
            GateOutcome::Rejected { .. }
        ));

        #[cfg(target_os = "macos")]
        assert_eq!(
            LocalAuthenticationAuthenticator::policy(),
            objc2_local_authentication::LAPolicy::DeviceOwnerAuthentication,
            "Touch ID must use LAPolicy.deviceOwnerAuthentication for automatic password/Apple Watch fallback"
        );

        assert_eq!(
            classify_spoken_confirmation_intent("no cancel"),
            SpokenConfirmationIntent::Reject
        );
        assert_eq!(
            classify_spoken_confirmation_intent("نعم تأكيد"),
            SpokenConfirmationIntent::Confirm
        );
    }

    #[test]
    fn tier1_domains_1_2_3_10a_safe_vs_sensitive_classification_is_deterministic() {
        let safe_cases = [
            ("open_application", None, "Safari"),
            ("quit_application", Some("quit"), "Music"),
            ("quit_application", None, "Music"),
            ("manage_applications", Some("list_running"), ""),
            ("manage_applications", Some("frontmost"), ""),
            ("manage_applications", Some("list_installed"), "Obsidian"),
            ("manage_applications", Some("hide"), "Mail"),
            ("manage_applications", Some("unhide"), "Mail"),
            ("manage_applications", Some("hide_others"), "Xcode"),
            ("manage_applications", Some("list_login_items"), ""),
            ("manage_window", Some("list"), "Safari"),
            ("manage_window", Some("focus"), "Safari"),
            ("manage_window", Some("left_half"), "Safari"),
            ("manage_window", Some("left"), "Safari"),
            ("manage_window", Some("right"), "Safari"),
            ("manage_window", Some("tile_left"), "Safari"),
            ("manage_window", Some("full"), "Safari"),
            ("manage_window", Some("fill"), "Safari"),
            ("manage_window", Some("zoom"), "Safari"),
            ("manage_window", Some("snap-left"), "Safari"),
            ("manage_window", Some("tile_two_up"), "Safari, Terminal"),
            ("manage_window", Some("minimize"), "Safari"),
            ("manage_window", Some("close"), "Safari"),
            ("manage_window", Some("toggle_fullscreen"), "Safari"),
            ("manage_window", Some("mission_control"), ""),
            ("manage_window", Some("stage_manager"), "true"),
            ("search_files", None, "ULTRON.md"),
            ("manage_files", Some("metadata"), "~/Desktop/a.txt"),
            ("manage_files", Some("open"), "~/Downloads"),
            ("manage_files", Some("reveal"), "~/Downloads/a.pdf"),
            ("manage_files", Some("create_folder"), "~/Desktop/Assets"),
            ("manage_files", Some("copy"), "~/Desktop/a.txt"),
            ("manage_files", Some("compress"), "~/Desktop/folder"),
            ("manage_files", Some("convert_image"), "~/Desktop/a.png -> ~/Desktop/a.jpg"),
            ("manage_files", Some("convert_document"), "~/Desktop/a.rtf -> txt"),
            ("clipboard_action", Some("read"), ""),
            ("clipboard_action", Some("write"), "hello"),
            ("clipboard_action", Some("notify"), "Build finished"),
        ];
        for (name, op, summary) in safe_cases {
            let risk = classify_action_risk(&SensitiveActionTarget::Tool {
                name: name.to_string(),
                operation: op.map(str::to_string),
                target_summary: summary.to_string(),
            });
            assert_eq!(risk, ActionRisk::Safe, "expected Safe for {name} ({op:?})");
        }

        let sensitive_cases = [
            ("quit_application", Some("force_quit"), "Chrome", CategoryLock::SystemAndSecurity),
            ("manage_applications", Some("add_login_item"), "/Applications/Spotify.app", CategoryLock::SystemAndSecurity),
            ("manage_applications", Some("remove_login_item"), "Spotify", CategoryLock::SystemAndSecurity),
            ("manage_applications", Some("unknown_op"), "Spotify", CategoryLock::SystemAndSecurity),
            ("manage_window", Some("send_keystroke"), "Cmd+S", CategoryLock::SystemAndSecurity),
            ("manage_window", Some("type_text"), "secret", CategoryLock::SystemAndSecurity),
            ("trash_file", None, "~/Desktop/old.txt", CategoryLock::FileDeletion),
            ("manage_files", Some("move"), "~/a -> ~/b", CategoryLock::FileDeletion),
            ("manage_files", Some("rename"), "~/a -> ~/b", CategoryLock::FileDeletion),
            ("manage_files", Some("trash"), "~/a", CategoryLock::FileDeletion),
            ("manage_files", Some("empty_trash"), "", CategoryLock::FileDeletion),
            ("manage_files", Some("overwrite"), "~/a -> ~/b", CategoryLock::FileDeletion),
            ("clipboard_action", Some("unknown_utility"), "other", CategoryLock::SystemAndSecurity),
        ];
        for (name, op, summary, expected_cat) in sensitive_cases {
            let risk = classify_action_risk(&SensitiveActionTarget::Tool {
                name: name.to_string(),
                operation: op.map(str::to_string),
                target_summary: summary.to_string(),
            });
            assert!(
                matches!(risk, ActionRisk::Sensitive { category, .. } if category == expected_cat),
                "expected Sensitive({expected_cat:?}) for {name} ({op:?}), got {risk:?}"
            );
        }

        // compress with overwrite=true must normalize to Sensitive FileDeletion
        let compress_overwrite_op = normalize_tier1_operation(
            "manage_files",
            Some("compress"),
            Some(&serde_json::json!({
                "operation": "compress",
                "source_path": "/tmp/a",
                "output_path": "/tmp/a.zip",
                "overwrite": true
            })),
            false,
        );
        assert_eq!(compress_overwrite_op.as_deref(), Some("overwrite"));
        assert!(matches!(
            classify_action_risk(&SensitiveActionTarget::Tool {
                name: "manage_files".to_string(),
                operation: compress_overwrite_op,
                target_summary: "/tmp/a.zip".to_string(),
            }),
            ActionRisk::Sensitive {
                category: CategoryLock::FileDeletion,
                ..
            }
        ));
    }
}
